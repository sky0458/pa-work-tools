// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 全局热键（PRD §5.3.1、§5.5）：`RegisterHotKey` + 消息专用窗口。
//!
//! 关键点：
//! - `RegisterHotKey` 与 `WM_HOTKEY` 必须在**同一个线程**，因此起一条专用线程跑
//!   消息循环，注册/注销通过命令通道投递并用 `PostMessageW` 唤醒；
//! - 注册失败直接把 `ERROR_HOTKEY_ALREADY_REGISTERED` 当作“已被占用”的事实上报，
//!   不做 macOS 版那种占用名单猜测（PRD §5.3.1、§5.5.2）；
//! - 统一附加 `MOD_NOREPEAT`，按住不重复触发。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use rolan_core::model::Hotkey;
use rolan_platform::{HotkeyBinding, HotkeyError, HotkeyEvent, HotkeyManager};
use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetMessageW, HWND_MESSAGE, MSG, PostMessageW,
    RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_HOTKEY, WNDCLASSW,
};
use windows::core::PCWSTR;

use crate::util::WideString;

/// 唤醒消息：让消息循环去处理命令队列。
const WM_ROLAN_HOTKEY_CMD: u32 = WM_APP + 1;
/// 退出消息。
const WM_ROLAN_HOTKEY_QUIT: u32 = WM_APP + 2;

/// 热键 id 空间 0x0000–0xBFFF（PRD §5.5.1），从 1 起分配。
const FIRST_ID: i32 = 1;
const LAST_ID: i32 = 0xBFFF;

enum Command {
    Register {
        binding: HotkeyBinding,
        hotkey: Hotkey,
        reply: Sender<Result<(), HotkeyError>>,
    },
    Unregister {
        binding: HotkeyBinding,
    },
    UnregisterAll,
    ReleaseForCapture(Sender<()>),
}

/// 线程间共享状态。
struct Shared {
    events: Mutex<Vec<HotkeyEvent>>,
    active: Mutex<HashMap<HotkeyBinding, (i32, Hotkey)>>,
    ready: AtomicBool,
}

/// Windows 热键管理器。
pub struct WindowsHotkeyManager {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    /// 消息窗口句柄（作为整数在线程间传递，避免 HWND 的 Send 限制）
    hwnd: Arc<Mutex<isize>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Default for WindowsHotkeyManager {
    fn default() -> Self {
        WindowsHotkeyManager::new()
    }
}

impl WindowsHotkeyManager {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            events: Mutex::new(Vec::new()),
            active: Mutex::new(HashMap::new()),
            ready: AtomicBool::new(false),
        });
        let (tx, rx) = channel::<Command>();
        let hwnd_slot = Arc::new(Mutex::new(0isize));

        let worker_shared = Arc::clone(&shared);
        let worker_slot = Arc::clone(&hwnd_slot);
        let worker = std::thread::Builder::new()
            .name("rolan-hotkeys".into())
            .spawn(move || message_loop(worker_shared, worker_slot, rx))
            .ok();

        // 等消息窗口就绪，避免第一次注册丢命令
        for _ in 0..200 {
            if shared.ready.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if !shared.ready.load(Ordering::Acquire) {
            tracing::error!("热键消息窗口创建超时，全局热键将不可用");
        }

        WindowsHotkeyManager {
            shared,
            commands: tx,
            hwnd: hwnd_slot,
            worker,
        }
    }

    /// A read-only observation in the hosted reentrancy fixture. The
    /// production consumer, registration and event queue are unchanged.
    #[doc(hidden)]
    pub fn received_for_fixture(&self) -> bool {
        self.shared.events.lock().is_ok_and(|events| !events.is_empty())
    }

    /// CI only: one notification to this manager's owned HWND for a chord
    /// USER32 has actually registered. Never synthesize system-wide input.
    #[doc(hidden)]
    pub fn post_registered_for_check(&self, binding: &HotkeyBinding) -> anyhow::Result<()> {
        anyhow::ensure!(std::env::var("GITHUB_ACTIONS").as_deref()==Ok("true")
            && std::env::args().any(|arg|arg=="--check-package"),
            "requires an isolated Windows package check");
        let (id, key) = *self.shared.active.lock().unwrap().get(binding)
            .ok_or_else(||anyhow::anyhow!("test chord was not registered"))?;
        let raw = *self.hwnd.lock().unwrap();
        anyhow::ensure!(raw != 0, "test registration has no owner");
        let chord = ((key.vk_code << 16) | (key.modifiers & 0x000f)) as isize;
        // SAFETY: only sends to this sandboxed router's live message window.
        unsafe { PostMessageW(Some(HWND(raw as *mut _)), WM_HOTKEY, WPARAM(id as usize), LPARAM(chord))?; }
        Ok(())
    }

    fn wake(&self, message: u32) {
        let hwnd = *self.hwnd.lock().expect("hotkey hwnd mutex poisoned");
        if hwnd == 0 {
            return;
        }
        // SAFETY: hwnd 由工作线程创建且在其存活期内有效；只投递自定义消息
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), message, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for WindowsHotkeyManager {
    fn drop(&mut self) {
        self.unregister_all();
        self.wake(WM_ROLAN_HOTKEY_QUIT);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl WindowsHotkeyManager {
    /// Notes may claim Shift+function keys; everything else uses the normal policy.
    pub fn register_notes(&mut self, binding: HotkeyBinding, hotkey: Hotkey) -> Result<(), HotkeyError> {
        self.register_using(binding, hotkey, hotkey.notes_registration_error())
    }

    fn register_using(&mut self, binding: HotkeyBinding, hotkey: Hotkey,
        invalid: Option<&'static str>) -> Result<(), HotkeyError> {
        if let Some(reason) = invalid {
            return Err(HotkeyError::Invalid(format!("{hotkey}：{reason}")));
        }
        if !self.shared.ready.load(Ordering::Acquire) {
            return Err(HotkeyError::Unsupported);
        }
        let (reply_tx, reply_rx) = channel();
        self.commands
            .send(Command::Register {
                binding,
                hotkey,
                reply: reply_tx,
            })
            .map_err(|_| HotkeyError::Other("热键线程已退出".into()))?;
        self.wake(WM_ROLAN_HOTKEY_CMD);
        reply_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap_or(Err(HotkeyError::Other("热键注册超时".into())))
    }
}

impl HotkeyManager for WindowsHotkeyManager {
    fn register(&mut self, binding: HotkeyBinding, hotkey: Hotkey) -> Result<(), HotkeyError> {
        self.register_using(binding, hotkey, hotkey.registration_error())
    }

    fn unregister(&mut self, binding: &HotkeyBinding) {
        let _ = self.commands.send(Command::Unregister {
            binding: binding.clone(),
        });
        self.wake(WM_ROLAN_HOTKEY_CMD);
    }

    fn unregister_all(&mut self) {
        let _ = self.commands.send(Command::UnregisterAll);
        self.wake(WM_ROLAN_HOTKEY_CMD);
    }

    fn release_for_capture(&mut self) -> Result<(), HotkeyError> {
        if !self.shared.ready.load(Ordering::Acquire) {
            return Err(HotkeyError::Unsupported);
        }
        let (reply, ack) = channel();
        self.commands.send(Command::ReleaseForCapture(reply))
            .map_err(|_| HotkeyError::Other("热键线程已退出".into()))?;
        self.wake(WM_ROLAN_HOTKEY_CMD);
        ack.recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|_| HotkeyError::Other("暂停热键未获系统确认".into()))
    }

    fn poll_events(&mut self) -> Vec<HotkeyEvent> {
        let mut guard = self.shared.events.lock().expect("hotkey events poisoned");
        std::mem::take(&mut *guard)
    }

    fn active_bindings(&self) -> Vec<(HotkeyBinding, Hotkey)> {
        self.shared
            .active
            .lock()
            .map(|m| m.iter().map(|(b, (_, hk))| (b.clone(), *hk)).collect())
            .unwrap_or_default()
    }
}

/// 工作线程主体。
fn message_loop(shared: Arc<Shared>, hwnd_slot: Arc<Mutex<isize>>, commands: Receiver<Command>) {
    let Some(hwnd) = create_message_window() else {
        tracing::error!("创建热键消息窗口失败");
        return;
    };
    *hwnd_slot.lock().expect("hotkey hwnd mutex poisoned") = hwnd.0 as isize;
    shared.ready.store(true, Ordering::Release);

    // id → binding，用于把 WM_HOTKEY 的 id 反查回绑定
    let mut ids: HashMap<i32, (HotkeyBinding, Hotkey)> = HashMap::new();
    let mut next_id: i32 = FIRST_ID;

    let mut msg = MSG::default();
    loop {
        // SAFETY: msg 为合法输出缓冲；hwnd 由本线程创建
        let got = unsafe { GetMessageW(&mut msg, Some(hwnd), 0, 0) };
        if got.0 <= 0 {
            break;
        }
        match msg.message {
            WM_HOTKEY => {
                let id = msg.wParam.0 as i32;
                if let Some((binding, hotkey)) = ids.get(&id) {
                    if let Ok(mut events) = shared.events.lock() {
                        events.push(HotkeyEvent {
                            binding: binding.clone(),
                            hotkey: *hotkey,
                        });
                        crate::wake();
                    }
                }
            }
            WM_ROLAN_HOTKEY_CMD => {
                while let Ok(cmd) = commands.try_recv() {
                    handle_command(cmd, hwnd, &shared, &mut ids, &mut next_id);
                }
            }
            WM_ROLAN_HOTKEY_QUIT => break,
            _ => {
                // SAFETY: 转交系统默认处理
                unsafe {
                    DefWindowProcW(hwnd, msg.message, msg.wParam, msg.lParam);
                }
            }
        }
    }

    for id in ids.keys() {
        // SAFETY: id 是本线程注册过的热键 id
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), *id);
        }
    }
    // SAFETY: hwnd 由本线程创建，此时不再使用
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    *hwnd_slot.lock().expect("hotkey hwnd mutex poisoned") = 0;
    shared.ready.store(false, Ordering::Release);
}

fn handle_command(
    cmd: Command,
    hwnd: HWND,
    shared: &Arc<Shared>,
    ids: &mut HashMap<i32, (HotkeyBinding, Hotkey)>,
    next_id: &mut i32,
) {
    match cmd {
        Command::Register {
            binding,
            hotkey,
            reply,
        } => {
            // Acquire before releasing the old chord; a failed update cannot strand the user.
            if ids.values().any(|(b,h)| *b == binding && *h == hotkey) {
                let _ = reply.send(Ok(())); return;
            }

            let id = allocate_id(ids, next_id);
            let Some(id) = id else {
                let _ = reply.send(Err(HotkeyError::Other("热键 id 空间已耗尽".into())));
                return;
            };
            // SAFETY: hwnd 属于本线程，id 未被占用
            let result = unsafe {
                RegisterHotKey(
                    Some(hwnd),
                    id,
                    HOT_KEY_MODIFIERS(hotkey.register_modifiers()),
                    hotkey.vk_code,
                )
            };
            match result {
                Ok(()) => {
                    remove_binding(hwnd, shared, ids, &binding);
                    ids.insert(id, (binding.clone(), hotkey));
                    if let Ok(mut active) = shared.active.lock() {
                        active.insert(binding, (id, hotkey));
                    }
                    let _ = reply.send(Ok(()));
                }
                Err(err) => {
                    let code = err.code().0 as u32 & 0xFFFF;
                    let error = if code == ERROR_HOTKEY_ALREADY_REGISTERED.0 {
                        HotkeyError::AlreadyRegistered(hotkey.display())
                    } else {
                        HotkeyError::Other(format!("{} ({err})", hotkey.display()))
                    };
                    tracing::warn!(hotkey = %hotkey.display(), error = %err, "注册全局热键失败");
                    let _ = reply.send(Err(error));
                }
            }
        }
        Command::Unregister { binding } => {
            remove_binding(hwnd, shared, ids, &binding);
        }
        cmd @ (Command::UnregisterAll | Command::ReleaseForCapture(_)) => {
            let all: Vec<HotkeyBinding> = ids.values().map(|(b, _)| b.clone()).collect();
            for binding in all {
                remove_binding(hwnd, shared, ids, &binding);
            }
            if let Command::ReleaseForCapture(reply) = cmd {
                if let Ok(mut events) = shared.events.lock() { events.clear(); }
                let _ = reply.send(());
            }
        }
    }
}

fn remove_binding(
    hwnd: HWND,
    shared: &Arc<Shared>,
    ids: &mut HashMap<i32, (HotkeyBinding, Hotkey)>,
    binding: &HotkeyBinding,
) {
    let existing: Vec<i32> = ids
        .iter()
        .filter(|(_, (b, _))| b == binding)
        .map(|(id, _)| *id)
        .collect();
    for id in existing {
        // SAFETY: id 是本线程注册过的热键 id
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
        ids.remove(&id);
    }
    if let Ok(mut active) = shared.active.lock() {
        active.remove(binding);
    }
}

fn allocate_id(ids: &HashMap<i32, (HotkeyBinding, Hotkey)>, next_id: &mut i32) -> Option<i32> {
    for _ in FIRST_ID..=LAST_ID {
        let candidate = *next_id;
        *next_id = if candidate >= LAST_ID {
            FIRST_ID
        } else {
            candidate + 1
        };
        if !ids.contains_key(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn create_message_window() -> Option<HWND> {
    let class_name = WideString::new("RolanHotkeyWindow");
    let class = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        lpszClassName: class_name.as_pcwstr(),
        ..Default::default()
    };
    // SAFETY: class 内的字符串在本函数结束前保持有效；重复注册返回 0 可忽略
    unsafe {
        RegisterClassW(&class);
    }
    // SAFETY: 参数均合法；HWND_MESSAGE 创建仅消息窗口
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name.as_pcwstr(),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    };
    hwnd.ok()
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    // SAFETY: 由系统调用，参数由系统保证有效
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_allocation_skips_used_ids_and_wraps() {
        let mut ids: HashMap<i32, (HotkeyBinding, Hotkey)> = HashMap::new();
        let hk = Hotkey::default_summon();
        ids.insert(1, (HotkeyBinding::Summon, hk));
        ids.insert(2, (HotkeyBinding::Search, hk));
        let mut next = FIRST_ID;
        assert_eq!(allocate_id(&ids, &mut next), Some(3));
        assert_eq!(allocate_id(&ids, &mut next), Some(4));
    }

    #[test]
    fn invalid_combo_is_rejected_before_touching_the_os() {
        let mut m = WindowsHotkeyManager::new();
        for raw in ["A", "Shift+A", "F12", "Alt+F12", "Win+E", "Ctrl+Space", "Alt+F4"] {
            let bad = Hotkey::parse(raw).unwrap();
            assert!(matches!(
                m.register(HotkeyBinding::Summon, bad),
                Err(HotkeyError::Invalid(_))
            ), "{raw}");
        }
        assert!(m.active_bindings().is_empty());
    }

    #[test]
    fn register_unregister_round_trip() {
        let mut m = WindowsHotkeyManager::new();
        // 选一个不太可能被占用的组合
        let hk = Hotkey::parse("Ctrl+Alt+Shift+F19").unwrap();
        match m.register(HotkeyBinding::Summon, hk) {
            Ok(()) => {
                assert_eq!(m.active_bindings().len(), 1);
                m.unregister(&HotkeyBinding::Summon);
                std::thread::sleep(std::time::Duration::from_millis(50));
                assert!(m.active_bindings().is_empty());
            }
            Err(HotkeyError::AlreadyRegistered(_)) => {
                // 环境里恰好被占用，这本身也是合法结果
            }
            Err(other) => panic!("unexpected: {other:?}"),
        }
    }
}
