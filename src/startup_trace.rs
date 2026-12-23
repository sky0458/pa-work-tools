//! Local, bounded Win32 Workbench evidence. Never records window titles,
//! key contents, any user files, network or settings/connection data.
//! Everything stays in memory unless the user explicitly exports a snapshot.
use std::{
    cell::RefCell,
    collections::VecDeque,
    fmt::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ScreenToClient,
    System::Threading::{GetCurrentProcessId, GetCurrentThreadId, GetStartupInfoW, STARTF_USESHOWWINDOW, STARTUPINFOW},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::{GetCurrentInputMessageSource, IMDT_MOUSE, IMO_HARDWARE, IMO_INJECTED, IMO_SYSTEM,
            INPUT_MESSAGE_SOURCE,
            KeyboardAndMouse::{GetAsyncKeyState, GetCapture, GetFocus, IsWindowEnabled, VK_LBUTTON, VK_MENU}},
        WindowsAndMessaging::*,
    },
};

const PINNED: usize = 28;
const RECENT: usize = 80;
const CAPTURE_WINDOW: Duration = Duration::from_secs(180);
pub const CI_EXPORT: u32 = WM_APP + 0x3d0;
pub const BUILD_REVISION: &str = match option_env!("PA_BUILD_REVISION") {
    Some(rev) => rev,
    None => "local-unidentified",
};

#[derive(Clone, Copy, Debug)]
pub enum Role {
    None,
    Workbench,
    WorkbenchChild,
    WorkbenchOwned,
    Launcher,
    LauncherEntry,
    RdpController,
    Tray,
    OwnDialog,
    OwnOther,
    OtherApp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitReason {
    System,
    NotVisible,
    ResizeFrame,
    NoLayout,
    OutsideHeader,
    ClientControl,
    MappingFailed,
    StaleClientSize,
    StaleDpi,
    Header,
}

/// An allowlisted decision, not a raw mouse stream or positional history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub raw: i16,
    pub selected: i16,
    pub reason: HitReason,
    pub layout_client: (i32, i32),
    pub layout_dpi: u32,
}

#[derive(Clone, Copy, Debug)]
enum Source {
    Hardware,
    Injected,
    System,
    Unavailable,
}

#[derive(Clone, Copy, Debug)]
enum Detail {
    Mark(&'static str),
    Window(&'static str, i32),
    Layout { drawable: (i32, i32), dpi: u32, ready: bool },
    Button {
        message: &'static str,
        area: u16,
        source: Source,
        mouse: bool,
        left_down: bool,
        alt_down: bool,
        client_point: Option<(i32, i32)>,
    },
    Hit(Hit),
}

#[derive(Clone, Copy, Debug)]
struct GuiInfo {
    ok: bool,
    flags: u32,
    active: Role,
    focus: Role,
    capture: Role,
    menu: Role,
    move_size: Role,
}

#[derive(Clone, Copy, Debug)]
struct Snapshot {
    visible: bool,
    enabled: bool,
    iconic: bool,
    maximized: bool,
    style: u32,
    ex_style: u32,
    client: (i32, i32),
    dpi: u32,
    size: (i32, i32),
    shift: (i32, i32),
    foreground: Role,
    owner: Role,
    last_active_popup: Role,
    focus: Role,
    capture: Role,
    gui: GuiInfo,
    foreground_gui: Option<GuiInfo>,
}
struct Event {
    elapsed_ms: u64,
    detail: Detail,
    window: Option<Snapshot>,
}
struct Trace {
    start: Instant,
    active_until: Instant,
    os_build: u32,
    login: bool,
    requested_show: Option<u16>,
    home: HWND,
    known: Vec<(HWND, Role)>,
    initial_pos: Option<(i32, i32)>,
    last_hit: Option<Hit>,
    moves: bool,
    first: Vec<Event>,
    recent: VecDeque<Event>,
    lost: u32,
    ci_target: Option<PathBuf>,
}

thread_local! {
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

pub fn start(os_build: u32, login: bool, isolated_root: &Path) {
    // Only the explicitly opted-in hosted qualification can write this
    // existing report via the internal HWND message. Normal builds can only
    // export through the user-controlled save dialog.
    let ci_target = (std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
        && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
        && std::env::var("PA_CI_STARTUP_TRACE").as_deref() == Ok("1"))
        .then(|| isolated_root.join("workbench-input-ci.txt"));
    let mut info = STARTUPINFOW::default();
    // SAFETY: writes our own process's startup metadata to a local struct.
    // Do not read or store its string pointers or handles.
    unsafe { GetStartupInfoW(&mut info); }
    let requested_show = (info.dwFlags & STARTF_USESHOWWINDOW != 0).then_some(info.wShowWindow);
    TRACE.with_borrow_mut(|slot| {
        *slot = Some(Trace {
            start: Instant::now(),
            active_until: Instant::now() + CAPTURE_WINDOW,
            os_build,
            login,
            requested_show,
            home: std::ptr::null_mut(),
            known: Vec::new(),
            initial_pos: None,
            last_hit: None,
            moves: false,
            first: Vec::new(),
            recent: VecDeque::new(),
            lost: 0,
            ci_target,
        });
    });
}

pub fn workbench(hwnd: HWND) {
    TRACE.with_borrow_mut(|slot| {
        if let Some(t) = slot {
            t.home = hwnd;
            t.record(Detail::Mark("subclass-installed"));
        }
    });
}

pub fn auxiliary(hwnd: HWND, role: Role) {
    TRACE.with_borrow_mut(|slot| {
        if let Some(t) = slot {
            if t.known.len() < 12 { t.known.push((hwnd, role)); }
        }
    });
}

pub fn show_requested(first: bool) {
    TRACE.with_borrow_mut(|slot| {
        if let Some(t) = slot {
            t.active_until = Instant::now() + CAPTURE_WINDOW;
            t.record(Detail::Mark(if first { "first-show-request" } else { "workbench-show-request" }));
        }
    });
}

pub fn mark(label: &'static str) {
    TRACE.with_borrow_mut(|slot| {
        if let Some(t) = slot.as_mut().filter(|t| t.observing()) {
            t.record(Detail::Mark(label));
        }
    });
}

pub fn layout(drawable: (i32, i32), dpi: u32, ready: bool) {
    TRACE.with_borrow_mut(|slot| {
        if let Some(t) = slot.as_mut().filter(|t| t.observing()) {
            t.record(Detail::Layout { drawable, dpi, ready });
        }
    });
}

pub fn hit(value: Hit) {
    TRACE.with_borrow_mut(|slot| {
        if let Some(t) = slot {
            if t.last_hit != Some(value) && t.observing() {
                t.last_hit = Some(value);
                t.record(Detail::Hit(value));
            }
        }
    });
}

pub fn note(hwnd: HWND, msg: u32, w: usize, l: isize) {
    TRACE.with_borrow_mut(|slot| {
        let Some(t) = slot.as_mut().filter(|t| t.home == hwnd && t.observing()) else { return };
        let detail = match msg {
            WM_LBUTTONDOWN | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                let mut source = INPUT_MESSAGE_SOURCE::default();
                // SAFETY: reads only the origin of the current button message.
                let valid = unsafe { GetCurrentInputMessageSource(&mut source) } != 0;
                let origin = match (valid, source.originId) {
                    (true, IMO_HARDWARE) => Source::Hardware,
                    (true, IMO_INJECTED) => Source::Injected,
                    (true, IMO_SYSTEM) => Source::System,
                    _ => Source::Unavailable,
                };
                let (message, area) = match msg {
                    WM_NCLBUTTONDOWN => ("nc-left-down", w as u16),
                    WM_NCLBUTTONDBLCLK => ("nc-left-double", w as u16),
                    _ => ("client-left-down", HTCLIENT as u16),
                };
                let mut p = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
                // SAFETY: only a private copy of the message point, only our HWND.
                let client_point = (msg == WM_LBUTTONDOWN || unsafe { ScreenToClient(hwnd, &mut p) } != 0)
                    .then_some((p.x, p.y));
                Detail::Button {
                    message,
                    area,
                    source: origin,
                    mouse: valid && source.deviceType == IMDT_MOUSE,
                    left_down: unsafe { GetAsyncKeyState(VK_LBUTTON as i32) } < 0,
                    alt_down: unsafe { GetAsyncKeyState(VK_MENU as i32) } < 0,
                    client_point,
                }
            }
            WM_LBUTTONUP => Detail::Window("client-left-up", 0),
            WM_NCLBUTTONUP => Detail::Window("nc-left-up", w as u16 as i32),
            WM_ACTIVATE => Detail::Window("activate", w as u16 as i32),
            WM_NCACTIVATE => Detail::Window("nc-activate", i32::from(w != 0)),
            WM_SETFOCUS => Detail::Window("focus-gained", 0),
            WM_KILLFOCUS => Detail::Window("focus-lost", 0),
            WM_ENABLE => Detail::Window("enable", i32::from(w != 0)),
            WM_SHOWWINDOW => Detail::Window("show", i32::from(w != 0)),
            WM_DPICHANGED => Detail::Window("dpi-changed", w as u16 as i32),
            WM_CANCELMODE => Detail::Window("cancel-mode", 0),
            WM_CAPTURECHANGED => Detail::Window("capture-changed", i32::from(l != 0)),
            WM_SYSCOMMAND if w & 0xfff0 == SC_MOVE as usize =>
                Detail::Window("system-move", (w & 0xf) as i32),
            WM_SYSCOMMAND if w & 0xfff0 == SC_KEYMENU as usize =>
                Detail::Window("system-key-menu", 0),
            WM_ENTERSIZEMOVE => {
                t.moves = false;
                Detail::Window("enter-size-move", 0)
            }
            WM_MOVING if !t.moves => {
                t.moves = true;
                Detail::Window("moving", 0)
            }
            WM_EXITSIZEMOVE => Detail::Window("exit-size-move", 0),
            _ => return,
        };
        t.record(detail);
    });
}

/// WM_MOUSEACTIVATE is routed normally. Its actual result is evidence,
/// not a decision made by the logger.
pub fn mouse_activate(hit: u16, result: isize) {
    TRACE.with_borrow_mut(|slot| {
        if let Some(t) = slot.as_mut().filter(|t| t.observing()) {
            t.record(Detail::Window("mouse-activate-hit", i32::from(hit)));
            t.record(Detail::Window("mouse-activate-result", result as i32));
        }
    });
}

impl Trace {
    fn observing(&self) -> bool { Instant::now() <= self.active_until }

    fn role(&self, hwnd: HWND) -> Role {
        if hwnd.is_null() { return Role::None; }
        if hwnd == self.home { return Role::Workbench; }
        if let Some((_, role)) = self.known.iter().find(|(h, _)| *h == hwnd) {
            return *role;
        }
        // SAFETY: just HWND identity comparisons and own-process class
        // categories. Do not query the content or title of any window.
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != GetCurrentProcessId() {
                return Role::OtherApp;
            }
            let mut class = [0u16; 20];
            let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0);
            let is_class = |name: &str| name.encode_utf16().eq(class[..len as usize].iter().copied());
            if is_class("RolanTrayWindow") { return Role::Tray; }
            if !self.home.is_null() && GetAncestor(hwnd, GA_ROOT) == self.home {
                return Role::WorkbenchChild;
            }
            if is_class("#32770") { return Role::OwnDialog; }
            if !self.home.is_null() && GetAncestor(hwnd, GA_ROOTOWNER) == self.home {
                return Role::WorkbenchOwned;
            }
        }
        Role::OwnOther
    }

    unsafe fn gui(&self, thread: u32) -> GuiInfo {
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        // SAFETY: queries snapshots of GUI state only, never attaches queues.
        let ok = unsafe { GetGUIThreadInfo(thread, &mut info) } != 0;
        GuiInfo {
            ok, flags: info.flags, active: self.role(info.hwndActive), focus: self.role(info.hwndFocus),
            capture: self.role(info.hwndCapture), menu: self.role(info.hwndMenuOwner),
            move_size: self.role(info.hwndMoveSize),
        }
    }

    fn snapshot(&mut self) -> Option<Snapshot> {
        let hwnd = self.home;
        if hwnd.is_null() { return None; }
        // SAFETY: live HWND from our Workbench subclass. No message sends or
        // window mutation in this code, so RefCell state is never re-entered.
        unsafe {
            let mut client = RECT::default();
            let mut frame = RECT::default();
            GetClientRect(hwnd, &mut client);
            if GetWindowRect(hwnd, &mut frame) == 0 { return None; }
            let (x, y) = *self.initial_pos.get_or_insert((frame.left, frame.top));
            let foreground = GetForegroundWindow();
            let own_thread = GetCurrentThreadId();
            let foreground_thread = GetWindowThreadProcessId(foreground, std::ptr::null_mut());
            Some(Snapshot {
                visible: IsWindowVisible(hwnd) != 0,
                enabled: IsWindowEnabled(hwnd) != 0,
                iconic: IsIconic(hwnd) != 0,
                maximized: IsZoomed(hwnd) != 0,
                style: GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
                ex_style: GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
                client: (client.right, client.bottom),
                dpi: GetDpiForWindow(hwnd),
                size: (frame.right - frame.left, frame.bottom - frame.top),
                shift: (frame.left - x, frame.top - y),
                foreground: self.role(foreground),
                owner: self.role(GetWindow(hwnd, GW_OWNER)),
                last_active_popup: self.role(GetLastActivePopup(hwnd)),
                focus: self.role(GetFocus()),
                capture: self.role(GetCapture()),
                gui: self.gui(own_thread),
                foreground_gui: (foreground_thread != 0 && foreground_thread != own_thread)
                    .then(|| self.gui(foreground_thread)),
            })
        }
    }

    fn record(&mut self, detail: Detail) {
        let elapsed_ms = self.start.elapsed().as_millis() as u64;
        let window = self.snapshot();
        let event = Event { elapsed_ms, detail, window };
        if self.first.len() < PINNED {
            self.first.push(event);
        } else {
            if self.recent.len() == RECENT {
                self.recent.pop_front();
                self.lost = self.lost.saturating_add(1);
            }
            self.recent.push_back(event);
        }
    }

    fn report(&self) -> String {
        let mut report = format!(
            "PA Work Tools Workbench input / schema=1\nbuild={} rev={} WindowsBuild={} login={} startup_show={:?}\n\
             Bounded transitions, first 3 min after show; no window titles or data. Positions are relative to Workbench's initial location.\n",
            env!("CARGO_PKG_VERSION"), BUILD_REVISION, self.os_build, self.login, self.requested_show,
        );
        for (i, event) in self.first.iter().chain(&self.recent).enumerate() {
            if i == PINNED && self.lost > 0 {
                let _ = writeln!(report, "omitted {} intermediate events", self.lost);
            }
            let _ = write!(report, "{}ms ", event.elapsed_ms);
            match event.detail {
                Detail::Mark(label) => { let _ = write!(report, "stage={label}"); }
                Detail::Window(name, value) => { let _ = write!(report, "event={name} value={value}"); }
                Detail::Layout { drawable, dpi, ready } => {
                    let _ = write!(report, "event=layout client={drawable:?}@{dpi} ready={ready}");
                }
                Detail::Button { message, area, source, mouse, left_down, alt_down, client_point } => {
                    let _ = write!(report, "event={message} hit={area} origin={source:?} mouse={mouse} left_down={left_down} alt_down={alt_down} client_point={client_point:?}");
                }
                Detail::Hit(h) => {
                    let _ = write!(report, "hit={}->{} why={:?} layout={:?}@{}",
                        h.raw, h.selected, h.reason, h.layout_client, h.layout_dpi);
                }
            }
            if let Some(s) = event.window {
                let _ = write!(report,
                    " visible={} enabled={} iconic={} maximized={} style={:08x}/{:08x} client={:?}@{} frame={:?} delta={:?} foreground={:?} owner={:?} last_popup={:?} focus={:?} capture={:?}",
                    s.visible, s.enabled, s.iconic, s.maximized, s.style, s.ex_style, s.client, s.dpi,
                    s.size, s.shift, s.foreground, s.owner, s.last_active_popup, s.focus, s.capture);
                print_gui(&mut report, "workbench_queue", s.gui);
                if let Some(f) = s.foreground_gui { print_gui(&mut report, "foreground_queue", f); }
            }
            report.push('\n');
        }
        report
    }
}

fn print_gui(report: &mut String, label: &str, g: GuiInfo) {
    let _ = write!(report, " {label}={}/{:#x}/{:?}/{:?}/{:?}/{:?}/{:?}",
        g.ok, g.flags, g.active, g.focus, g.capture, g.menu, g.move_size);
}

pub fn export_text() -> String {
    TRACE.with_borrow(|slot| slot.as_ref().map(Trace::report).unwrap_or_default())
}

pub fn ci_enabled() -> bool {
    TRACE.with_borrow(|slot| slot.as_ref().is_some_and(|trace| trace.ci_target.is_some()))
}

pub fn ci_write_report() -> bool {
    let data = TRACE.with_borrow(|slot| {
        let trace = slot.as_ref()?;
        Some((trace.ci_target.clone()?, trace.report()))
    });
    data.is_some_and(|(path, report)| crate::store::atomic(&path, report.as_bytes()).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_startup_records_survive_a_long_repeating_session_and_no_window_ids_are_exported() {
        start(17763, false, Path::new("."));
        mark("first-reveal");
        for _ in 0..(PINNED + RECENT + 27) { mark("later"); }
        let report = export_text();
        assert!(report.contains("WindowsBuild=17763"));
        assert!(report.contains("stage=first-reveal"));
        assert!(report.contains("omitted 28 intermediate events"));
        assert_eq!(report.matches("stage=").count(), PINNED + RECENT);
        assert!(!report.contains("test-device"));
    }
}
