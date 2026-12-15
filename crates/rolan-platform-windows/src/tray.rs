// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 托盘常驻（PRD §5.3.3）：`Shell_NotifyIconW` + `TaskbarCreated` 重建。
//!
//! 与热键一样，托盘图标必须由**拥有消息循环的线程**创建，因此复用同一套
//! “专用线程 + 命令通道”模式。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use rolan_platform::{TrayCommand, TrayIcon};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, GetMessageW, IDI_APPLICATION, LoadIconW, MF_STRING, PostMessageW,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_RIGHTALIGN,
    TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};
use windows::core::PCWSTR;

use crate::util::WideString;

/// 托盘图标的回调消息。
const WM_ROLAN_TRAY: u32 = WM_APP + 10;
/// 请求重建（资源管理器重启后）。
const WM_ROLAN_TRAY_REBUILD: u32 = WM_APP + 11;
/// 退出托盘线程。
const WM_ROLAN_TRAY_QUIT: u32 = WM_APP + 12;
/// 气泡提示命令。
const WM_ROLAN_TRAY_NOTIFY: u32 = WM_APP + 13;

/// 托盘图标 id。
const TRAY_ICON_ID: u32 = 1;

/// 菜单项 id 基数。
const MENU_ID_BASE: usize = 100;

struct Shared {
    commands: Mutex<Vec<TrayCommand>>,
    notifications: Mutex<Vec<(String, String)>>,
    ready: AtomicBool,
    availability:Mutex<rolan_platform::tray::Availability>,
}

/// Windows 托盘。
pub struct WindowsTray {
    shared: Arc<Shared>,
    hwnd: Arc<Mutex<isize>>,
    control: Sender<ControlMessage>,
    worker: Option<std::thread::JoinHandle<()>>,
    installed: bool,
}

enum ControlMessage {
    Install,
    Remove,
}

impl Default for WindowsTray {
    fn default() -> Self {
        WindowsTray::new()
    }
}

impl WindowsTray {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            commands: Mutex::new(Vec::new()),
            notifications: Mutex::new(Vec::new()),
            ready: AtomicBool::new(false),
            availability:Mutex::default(),
        });
        let (tx, rx) = channel::<ControlMessage>();
        let hwnd_slot = Arc::new(Mutex::new(0isize));
        let worker_shared = Arc::clone(&shared);
        let worker_slot = Arc::clone(&hwnd_slot);
        let worker = std::thread::Builder::new()
            .name("rolan-tray".into())
            .spawn(move || tray_loop(worker_shared, worker_slot, rx))
            .ok();

        for _ in 0..200 {
            if shared.ready.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        WindowsTray {
            shared,
            hwnd: hwnd_slot,
            control: tx,
            worker,
            installed: false,
        }
    }

    fn post(&self, message: u32) {
        let hwnd = *self.hwnd.lock().expect("tray hwnd mutex poisoned");
        if hwnd == 0 {
            return;
        }
        // SAFETY: hwnd 由托盘线程创建并在其存活期内有效
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), message, WPARAM(0), LPARAM(0));
        }
    }
}

impl Drop for WindowsTray {
    fn drop(&mut self) {
        self.remove();
        self.post(WM_ROLAN_TRAY_QUIT);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl TrayIcon for WindowsTray {
    fn set_availability(&self,state:rolan_platform::tray::Availability){
        if let Ok(mut v)=self.shared.availability.lock(){*v=state;}
    }
    fn install(&mut self) -> anyhow::Result<()> {
        if !self.shared.ready.load(Ordering::Acquire) {
            anyhow::bail!("托盘消息窗口未就绪");
        }
        self.control
            .send(ControlMessage::Install)
            .map_err(|_| anyhow::anyhow!("托盘线程已退出"))?;
        self.post(WM_ROLAN_TRAY_REBUILD);
        self.installed = true;
        Ok(())
    }

    fn remove(&mut self) {
        let _ = self.control.send(ControlMessage::Remove);
        self.post(WM_ROLAN_TRAY_REBUILD);
        self.installed = false;
    }

    fn notify(&self, title: &str, body: &str) {
        if let Ok(mut queue) = self.shared.notifications.lock() {
            queue.push((title.to_string(), body.to_string()));
        }
        self.post(WM_ROLAN_TRAY_NOTIFY);
    }

    fn poll_commands(&mut self) -> Vec<TrayCommand> {
        let mut guard = self.shared.commands.lock().expect("tray commands poisoned");
        std::mem::take(&mut *guard)
    }
}

fn tray_loop(shared: Arc<Shared>, hwnd_slot: Arc<Mutex<isize>>, control: Receiver<ControlMessage>) {
    let Some(hwnd) = create_tray_window(Arc::clone(&shared)) else {
        tracing::error!("创建托盘消息窗口失败");
        return;
    };
    *hwnd_slot.lock().expect("tray hwnd mutex poisoned") = hwnd.0 as isize;
    shared.ready.store(true, Ordering::Release);

    // PRD §5.3.3：必须监听 TaskbarCreated，资源管理器重启后重建图标
    let taskbar_created = {
        let name = WideString::new("TaskbarCreated");
        // SAFETY: name 是合法宽字符串
        unsafe { RegisterWindowMessageW(name.as_pcwstr()) }
    };

    let wake = crate::single_instance::wake_message_id();
    let mut want_icon = false;
    let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
    loop {
        // SAFETY: msg 为合法输出缓冲
        let got = unsafe { GetMessageW(&mut msg, Some(hwnd), 0, 0) };
        if got.0 <= 0 {
            break;
        }
        if Some(msg.message) == wake {
            push_command(&shared, TrayCommand::Workbench);
            continue;
        }
        if msg.message == taskbar_created && taskbar_created != 0 {
            if want_icon {
                tracing::info!("检测到 TaskbarCreated，重建托盘图标");
                push_command(&shared,TrayCommand::Presence(add_icon(hwnd)));
            }
            continue;
        }
        match msg.message {
            WM_PA_DISPLAY=>push_command(&shared,TrayCommand::Refresh),
            WM_ROLAN_TRAY_REBUILD => {
                while let Ok(cmd) = control.try_recv() {
                    match cmd {
                        ControlMessage::Install => {
                            want_icon = true;
                            push_command(&shared,TrayCommand::Presence(add_icon(hwnd)));
                        }
                        ControlMessage::Remove => {
                            want_icon = false;
                            delete_icon(hwnd);
                        }
                    }
                }
            }
            WM_ROLAN_TRAY_NOTIFY => {
                let pending = shared
                    .notifications
                    .lock()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                for (title, body) in pending {
                    show_balloon(hwnd, &title, &body);
                }
            }
            WM_ROLAN_TRAY_QUIT => break,
            WM_ROLAN_TRAY => {
                let event = (msg.lParam.0 & 0xFFFF) as u32;
                match event {
                    WM_LBUTTONUP => push_command(&shared, TrayCommand::Toggle),
                    WM_RBUTTONUP => {
                        if let Some(command) = show_context_menu(hwnd,&shared) {
                            push_command(&shared, command);
                        }
                    }
                    _ => {}
                }
            }
            _ => {
                // SAFETY: 转交系统默认处理
                unsafe {
                    DefWindowProcW(hwnd, msg.message, msg.wParam, msg.lParam);
                }
            }
        }
    }

    delete_icon(hwnd);
    // SAFETY: hwnd 由本线程创建
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    *hwnd_slot.lock().expect("tray hwnd mutex poisoned") = 0;
    shared.ready.store(false, Ordering::Release);
}

fn push_command(shared: &Arc<Shared>, command: TrayCommand) {
    if let Ok(mut queue) = shared.commands.lock() {
        queue.push(command);
        crate::wake();
    }
}

fn base_icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    }
}

fn add_icon(hwnd: HWND)->bool {
    let mut data = base_icon_data(hwnd);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = WM_ROLAN_TRAY;
    // SAFETY: 使用系统内置图标，失败则留空句柄
    // Embed 16/20/24/32px variants; use a shared handle so shell recreation leaks nothing.
    data.hIcon = unsafe {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::{LoadImageW, IMAGE_ICON, LR_SHARED, HICON}};
        let n = rolan_platform::tray::tray_icon_size(GetDpiForSystem() as f32 / 96.0) as i32;
        GetModuleHandleW(None).ok().and_then(|m| LoadImageW(Some(m.into()), PCWSTR(1usize as *const u16),
            IMAGE_ICON, n, n, LR_SHARED).ok()).map(|h| HICON(h.0))
        .or_else(|| LoadIconW(None, IDI_APPLICATION).ok()).unwrap_or_default()
    };
    let tip = WideString::new("PA Work Tools");
    let len = tip.as_slice().len().min(data.szTip.len());
    data.szTip[..len].copy_from_slice(&tip.as_slice()[..len]);

    // SAFETY: data 已按文档填好 cbSize 与 uFlags
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    if !ok.as_bool() {
        // 已存在时 NIM_ADD 会失败，改为 NIM_MODIFY
        // SAFETY: 同上
        return unsafe { Shell_NotifyIconW(NIM_MODIFY,&data).as_bool() };
    }
    true
}

fn delete_icon(hwnd: HWND) {
    let data = base_icon_data(hwnd);
    // SAFETY: data 已填好 cbSize / hWnd / uID
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

fn show_balloon(hwnd: HWND, title: &str, body: &str) {
    let mut data = base_icon_data(hwnd);
    data.uFlags = NIF_INFO;
    let title_w = WideString::new(title);
    let body_w = WideString::new(body);
    let tl = title_w.as_slice().len().min(data.szInfoTitle.len());
    data.szInfoTitle[..tl].copy_from_slice(&title_w.as_slice()[..tl]);
    let bl = body_w.as_slice().len().min(data.szInfo.len());
    data.szInfo[..bl].copy_from_slice(&body_w.as_slice()[..bl]);
    // SAFETY: data 已按文档填好
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

fn show_context_menu(hwnd: HWND,shared:&Shared) -> Option<TrayCommand> {
    let state=*shared.availability.lock().ok()?;
    // SAFETY: 创建弹出菜单，用完销毁
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    for (index, command) in TrayCommand::MENU.iter().enumerate() {
        let (label,enabled)=state.menu(*command);
        let text = WideString::new(&label);
        let flags=if enabled{MF_STRING}else{MF_STRING|windows::Win32::UI::WindowsAndMessaging::MF_GRAYED};
        // SAFETY: menu 有效，text 在调用期间保持有效
        unsafe {
            let _ = AppendMenuW(menu, flags, MENU_ID_BASE + index, text.as_pcwstr());
        }
    }
    let mut point = windows::Win32::Foundation::POINT::default();
    // SAFETY: point 为合法输出
    unsafe {
        let _ = GetCursorPos(&mut point);
        // 托盘菜单必须先把窗口提到前台，否则点击外部不会关闭
        let _ = SetForegroundWindow(hwnd);
    }
    // SAFETY: menu 有效；TPM_RETURNCMD 让函数返回选中项 id
    let selected = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RIGHTALIGN | TPM_BOTTOMALIGN | windows::Win32::UI::WindowsAndMessaging::TPM_RETURNCMD,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
    };
    // SAFETY: menu 由本函数创建
    unsafe {
        let _ = DestroyMenu(menu);
    }
    let id = selected.0 as usize;
    if id < MENU_ID_BASE {
        return None;
    }
    TrayCommand::MENU.get(id - MENU_ID_BASE).copied()
}

fn create_tray_window(_shared: Arc<Shared>) -> Option<HWND> {
    let class_name = WideString::new("RolanTrayWindow");
    let class = WNDCLASSW {
        lpfnWndProc: Some(tray_wnd_proc),
        lpszClassName: class_name.as_pcwstr(),
        ..Default::default()
    };
    // SAFETY: class 内字符串在本函数期间有效；重复注册返回 0 可忽略
    unsafe {
        RegisterClassW(&class);
    }
    // SAFETY: 参数合法；创建普通隐藏窗口（托盘需要能接收广播消息，
    // 因此不能用 HWND_MESSAGE —— 仅消息窗口收不到 TaskbarCreated）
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
            None,
            None,
            None,
            None,
        )
    };
    hwnd.ok()
}

const WM_PA_DISPLAY:u32=WM_APP+14;
unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    // WM_DISPLAYCHANGE, WM_SETTINGCHANGE, WM_POWERBROADCAST may be sent
    // synchronously and therefore bypass the GetMessageW command dispatch.
    if matches!(msg,0x007e|0x001a|0x0218){
        unsafe{let _=PostMessageW(Some(hwnd),WM_PA_DISPLAY,WPARAM(0),LPARAM(0));}
    }
    // SAFETY: 由系统调用，参数由系统保证有效
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_installs_and_removes() {
        let mut tray = WindowsTray::new();
        tray.install().expect("托盘应能安装");
        std::thread::sleep(std::time::Duration::from_millis(80));
        tray.remove();
        std::thread::sleep(std::time::Duration::from_millis(80));
    }

    #[test]
    fn notify_does_not_block() {
        let mut tray = WindowsTray::new();
        tray.install().ok();
        tray.notify("Rolan", "测试气泡");
        std::thread::sleep(std::time::Duration::from_millis(50));
        tray.remove();
    }

    #[test]
    fn menu_ids_map_back_to_commands() {
        for (index, expected) in TrayCommand::MENU.iter().enumerate() {
            let id = MENU_ID_BASE + index;
            assert_eq!(TrayCommand::MENU.get(id - MENU_ID_BASE), Some(expected));
        }
    }
}
