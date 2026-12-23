//! Workbench-only custom frame. Paint/content geometry is ours; activation,
//! resizing, system menus and caption drag remain USER32's.
use crate::startup_trace::{self, Hit, HitReason};
use anyhow::{ensure, Context as _, Result};
use gpui::{canvas, prelude::*, Bounds, Pixels, Window};
use rolan_core::geometry::Rect;
use std::cell::Cell;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, GetSysColor, MonitorFromRect, ScreenToClient, UpdateWindow,
        COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW,
        COLOR_WINDOWTEXT, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    },
    System::Threading::GetCurrentThreadId,
    UI::{
        Accessibility::{HIGHCONTRASTW, HCF_HIGHCONTRASTON},
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Input::KeyboardAndMouse::IsWindowEnabled,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const ID: usize = 0x5041_4843;
pub(crate) const HEIGHT: f32 = 40.0;

#[derive(Clone, Copy)]
pub(crate) enum Part { Title, Page, Menu, Minimize, Maximize, Close, Refresh }

impl Part {
    const fn slot(self) -> usize { self as usize }
    const fn passive(self) -> bool { matches!(self, Self::Title | Self::Page) }
}

#[derive(Clone, Copy)]
struct Regions {
    raw: u64,
    cells: [Option<Rect>; 7],
    size: (i32, i32),
    dpi: u32,
}
impl Regions {
    const fn empty(raw: u64) -> Self {
        Self { raw, cells: [None; 7], size: (0, 0), dpi: 0 }
    }

    fn rect(self, part: Part) -> Option<Rect> { self.cells[part.slot()] }
    fn contains(self, part: Part, p: POINT) -> bool {
        self.rect(part).is_some_and(|r| r.contains(p.x, p.y))
    }
    fn ready(self) -> bool {
        [Part::Title, Part::Menu, Part::Minimize, Part::Maximize, Part::Close, Part::Refresh]
            .into_iter().all(|p| self.rect(p).is_some())
    }
}

thread_local! {
    static REGIONS: Cell<Regions> = const { Cell::new(Regions::empty(0)) };
    static SYSTEM_STYLE: Cell<bool> = const { Cell::new(false) };
    static SHORTCUT_CAPTURE: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn install(raw: u64) -> Result<()> {
    let hwnd = raw as HWND;
    // SAFETY: newly created, hidden Workbench HWND owned by this UI thread.
    unsafe {
        ensure!(GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) == GetCurrentThreadId()
            && IsWindowVisible(hwnd) == 0, "工作台已显示或窗口线程不符");
        ensure!(SetWindowSubclass(hwnd, Some(window_proc), ID, 0) != 0, "无法注册工作台自绘标题栏");
    }
    REGIONS.set(Regions::empty(raw));
    startup_trace::workbench(hwnd);
    Ok(())
}

/// Same best-effort foreground request on first show and explicit restore.
pub(crate) fn present(raw: u64, first: bool) {
    startup_trace::show_requested(first);
    let hwnd = raw as HWND;
    // SAFETY: only the owned Workbench. USER32 decides whether it may activate.
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        } else if IsWindowVisible(hwnd) == 0 {
            ShowWindow(hwnd, SW_SHOW);
        }
        if IsWindowVisible(hwnd) != 0 && IsWindowEnabled(hwnd) != 0 && GetForegroundWindow() != hwnd {
            let allowed = SetForegroundWindow(hwnd) != 0;
            startup_trace::mark(if allowed { "foreground-request-accepted" } else { "foreground-request-denied" });
        }
    }
    startup_trace::mark(if first { "first-show-returned" } else { "workbench-show-returned" });
}

pub(crate) fn reveal(raw: u64) {
    present(raw, true);
    // Outside a mutable GPUI App update, so paint can reach the live root.
    unsafe { UpdateWindow(raw as HWND); }
}

pub(crate) fn maximized(win: &Window) -> bool {
    rolan_ui::window::native_handle(win).is_some_and(|raw| unsafe { IsZoomed(raw as HWND) != 0 })
}

pub(crate) fn command(win: &Window, part: Part) {
    let Some(raw) = rolan_ui::window::native_handle(win) else { return; };
    let (cmd, lparam) = match part {
        Part::Menu => (SC_KEYMENU, 0x20), // the USER32 window-menu mnemonic, Space
        Part::Minimize => (SC_MINIMIZE, 0),
        Part::Maximize if maximized(win) => (SC_RESTORE, 0),
        Part::Maximize => (SC_MAXIMIZE, 0),
        Part::Close => (SC_CLOSE, 0),
        _ => return,
    };
    // SAFETY: post to the live Workbench only; do not re-enter an active
    // GPUI handler via synchronous resize/close or a nested menu loop.
    unsafe { PostMessageW(raw as HWND, WM_SYSCOMMAND, cmd as usize, lparam); }
}

pub(crate) fn high_contrast() -> bool {
    let mut info = HIGHCONTRASTW { cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    // SAFETY: documented read of the system theme; string settings not used.
    unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, info.cbSize, std::ptr::from_mut(&mut info).cast(), 0) != 0
            && info.dwFlags & HCF_HIGHCONTRASTON != 0
    }
}
pub(crate) fn style_changed() -> bool { SYSTEM_STYLE.replace(false) }

pub(crate) fn shortcut_capture(capturing: bool) {
    SHORTCUT_CAPTURE.set(capturing);
}

fn suppress_capture_menu(msg:u32, cmd:usize, capturing:bool)->bool {
    capturing && (msg==WM_SYSCHAR || (msg==WM_SYSCOMMAND && cmd & 0xfff0==SC_KEYMENU as usize))
}

pub(crate) struct Colors {
    pub bar: u32,
    pub border: u32,
    pub label: u32,
    pub button: u32,
    pub button_text: u32,
    pub hover: u32,
    pub hover_text: u32,
    pub close_hover: u32,
}

pub(crate) fn colors(active: bool, high: bool) -> Colors {
    if high {
        let rgb = |id| {
            // System COLORREF is BGR, not GPUI's RGB.
            let c = unsafe { GetSysColor(id) };
            ((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff)
        };
        Colors {
            bar: rgb(COLOR_WINDOW), border: rgb(COLOR_WINDOWTEXT), label: rgb(COLOR_WINDOWTEXT),
            button: rgb(COLOR_BTNFACE), button_text: rgb(COLOR_BTNTEXT),
            hover: rgb(COLOR_HIGHLIGHT), hover_text: rgb(COLOR_HIGHLIGHTTEXT), close_hover: rgb(COLOR_HIGHLIGHT),
        }
    } else {
        Colors {
            bar: if active { 0xe0eafb } else { 0xeaf0f8 },
            border: if active { 0xb0c7e9 } else { 0xcbd8e9 },
            label: if active { 0x164277 } else { 0x4c6481 },
            button: if active { 0xe0eafb } else { 0xeaf0f8 },
            button_text: 0x294866, hover: 0xc9daf3, hover_text: 0x11335e, close_hover: 0xffd8d8,
        }
    }
}

fn physical_bounds(bounds: Bounds<Pixels>, scale: f32, part: Part) -> Option<Rect> {
    let convert = |p: Pixels| f32::from(p) * scale;
    let (l, t, r, b) = (convert(bounds.left()), convert(bounds.top()), convert(bounds.right()), convert(bounds.bottom()));
    let rect = if part.passive() {
        Rect::new(l.ceil() as i32, t.ceil() as i32, r.floor() as i32, b.floor() as i32)
    } else {
        Rect::new(l.floor() as i32, t.floor() as i32, r.ceil() as i32, b.ceil() as i32)
    };
    (rect.width() > 0 && rect.height() > 0).then_some(rect)
}

pub(crate) fn mark(part: Part) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, (), win: &mut Window, _| {
        let Some(raw) = rolan_ui::window::native_handle(win) else { return; };
        let scale = win.scale_factor();
        let viewport = win.viewport_size();
        let old = REGIONS.get();
        if old.raw != raw { return; }
        let size = ((f32::from(viewport.width) * scale).round() as i32,
            (f32::from(viewport.height) * scale).round() as i32);
        let dpi = (scale * 96.).round() as u32;
        let mut new = if old.size == size && old.dpi == dpi { old } else { Regions::empty(raw) };
        new.size = size;
        new.dpi = dpi;
        new.cells[part.slot()] = physical_bounds(bounds.intersect(&win.content_mask().bounds), scale, part);
        REGIONS.set(new);
        if (old.size, old.dpi, old.ready()) != (size, dpi, new.ready()) {
            startup_trace::layout(size, dpi, new.ready());
        }
    }).absolute().left_0().top_0().size_full()
}

fn top_resize(p: POINT, size: (i32, i32), frame: (i32, i32)) -> Option<u32> {
    if p.y < 0 || p.y >= frame.1 { return None; }
    Some(if p.x < frame.0 { HTTOPLEFT } else if p.x >= size.0 - frame.0 { HTTOPRIGHT } else { HTTOP })
}

/// GPUI extends the ordinary client area above the former caption during
/// creation. Its normal-size border/DPI bookkeeping remains untouched.
/// On maximize, keep the custom client strictly inside the current work area.
unsafe fn maximized_client(hwnd: HWND, w: usize, l: isize) -> bool {
    // SAFETY: these are the two WM_NCCALCSIZE layouts defined by USER32.
    unsafe {
        if l == 0 || IsZoomed(hwnd) == 0 { return false; }
        let proposed = if w == 0 { &mut *(l as *mut RECT) }
            else { &mut (*(l as *mut NCCALCSIZE_PARAMS)).rgrc[0] };
        let monitor = MonitorFromRect(proposed, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(monitor, &mut info) == 0 { return false; }
        let work = info.rcWork;
        let area = RECT { left: proposed.left.max(work.left), top: proposed.top.max(work.top),
            right: proposed.right.min(work.right), bottom: proposed.bottom.min(work.bottom) };
        if area.left >= area.right || area.top >= area.bottom { return false; }
        *proposed = area;
        true
    }
}

unsafe fn classify(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    // SAFETY: inputs are the current synchronous hit test and our own HWND.
    unsafe {
        let raw = DefWindowProcW(hwnd, msg, w, l);
        let layout = REGIONS.get();
        let mut p = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
        let mut client = RECT::default();
        let (reason, hit) = if IsWindowVisible(hwnd) == 0 {
            (HitReason::NotVisible, raw)
        } else if ScreenToClient(hwnd, &mut p) == 0 || GetClientRect(hwnd, &mut client) == 0 {
            (HitReason::MappingFailed, raw)
        } else if p.x < 0 || p.y < 0 || p.x >= client.right || p.y >= client.bottom {
            // Still let USER32 do ordinary side/bottom resize on the real frame.
            (HitReason::System, raw)
        } else {
            let clip = (client.right, client.bottom);
            let dpi = GetDpiForWindow(hwnd);
            let edge = if IsZoomed(hwnd) == 0 && p.y < 20 {
                let pad = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                top_resize(p, clip, (GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + pad,
                    GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + pad))
            } else { None };
            if let Some(edge) = edge {
                (HitReason::ResizeFrame, edge as isize)
            } else if layout.raw != hwnd as u64 || !layout.ready() {
                (HitReason::NoLayout, HTCLIENT as isize)
            } else if layout.size != clip {
                (HitReason::StaleClientSize, HTCLIENT as isize)
            } else if layout.dpi != dpi {
                (HitReason::StaleDpi, HTCLIENT as isize)
            } else if [Part::Menu, Part::Minimize, Part::Maximize, Part::Close, Part::Refresh]
                .into_iter().any(|control| layout.contains(control, p)) {
                (HitReason::ClientControl, HTCLIENT as isize)
            } else if layout.contains(Part::Title, p) || layout.contains(Part::Page, p) {
                (HitReason::Header, HTCAPTION as isize)
            } else {
                // This is within our client rectangle. Do not inherit a
                // stale/default native title hit or global transparent region.
                (HitReason::OutsideHeader, HTCLIENT as isize)
            }
        };
        startup_trace::hit(Hit { raw: raw as i16, selected: hit as i16, reason,
            layout_client: layout.size, layout_dpi: layout.dpi });
        hit
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: usize, l: isize, id: usize, _: usize) -> isize {
    // SAFETY: subclass is confined to the Workbench's UI thread. None of the
    // native drag/move decisions take a GPUI entity borrow.
    unsafe {
        match msg {
            // GPUI consumes the recorded keydown in its main message pump.
            // Also prevent a leftover Alt mnemonic from opening our own
            // native system menu; do not change outside/global Windows keys.
            WM_SYSCHAR | WM_SYSCOMMAND if suppress_capture_menu(msg,w,SHORTCUT_CAPTURE.get())=>return 0,
            WM_NCCALCSIZE if maximized_client(hwnd, w, l) => return 0,
            WM_NCHITTEST => return classify(hwnd, msg, w, l),
            WM_MOUSEACTIVATE => {
                let result = DefSubclassProc(hwnd, msg, w, l);
                startup_trace::mouse_activate(l as u16, result);
                return result;
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if matches!(w as u32,
                HTCAPTION | HTLEFT | HTRIGHT | HTTOP | HTBOTTOM | HTTOPLEFT | HTTOPRIGHT | HTBOTTOMLEFT | HTBOTTOMRIGHT) => {
                startup_trace::note(hwnd, msg, w, l);
                return DefWindowProcW(hwnd, msg, w, l);
            }
            WM_NCRBUTTONDOWN | WM_NCRBUTTONUP if w == HTCAPTION as usize => {
                return DefWindowProcW(hwnd, msg, w, l);
            }
            crate::qualify_wake::REQUEST if l == 0 => {
                if crate::qualify_wake::request(hwnd,w) { return 1; }
            }
            startup_trace::CI_EXPORT if w == 0 && l == 0 => {
                if startup_trace::ci_write_report() { return 1; }
            }
            WM_SYSCOLORCHANGE | WM_THEMECHANGED | WM_SETTINGCHANGE => {
                SYSTEM_STYLE.set(true);
                rolan_platform_windows::wake();
            }
            WM_NCDESTROY => {
                if REGIONS.get().raw == hwnd as u64 { REGIONS.set(Regions::empty(0)); SHORTCUT_CAPTURE.set(false); }
                RemoveWindowSubclass(hwnd, Some(window_proc), id);
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_NCLBUTTONUP | WM_ACTIVATE | WM_NCACTIVATE
            | WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE | WM_SHOWWINDOW | WM_DPICHANGED
            | WM_CANCELMODE | WM_CAPTURECHANGED | WM_SYSCOMMAND | WM_ENTERSIZEMOVE | WM_MOVING
            | WM_EXITSIZEMOVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => startup_trace::note(hwnd, msg, w, l),
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

pub(crate) fn qualification_points(raw: u64) -> Result<[(i32, i32); 7]> {
    let layout = REGIONS.get();
    let mut client = RECT::default();
    ensure!(layout.raw == raw && layout.ready()
        && unsafe { GetClientRect(raw as HWND, &mut client) != 0 && GetDpiForWindow(raw as HWND) == layout.dpi }
        && (client.right, client.bottom) == layout.size, "工作台已绘制区域与实际客户区或 DPI 不符");
    let [title, page, menu, min, max, close, refresh] = layout.cells;
    let title = title.context("未绘制自绘标题")?;
    let page = page.context("未绘制页头留白")?;
    let controls = [menu.unwrap(), min.unwrap(), max.unwrap(), close.unwrap(), refresh.unwrap()];
    ensure!(controls.iter().all(|b| !title.intersects(b) && !page.intersects(b)), "拖动区覆盖工作台按钮");
    Ok([title.center(), page.center(), controls[0].center(), controls[1].center(),
        controls[2].center(), controls[3].center(), controls[4].center()])
}

pub(crate) fn check_before_reveal(raw: u64) -> Result<()> {
    ensure!(unsafe { IsWindowVisible(raw as HWND) } == 0, "自绘标题栏未就绪就显示了工作台");
    qualification_points(raw)?;
    Ok(())
}

pub(crate) fn packed((x, y): (i32, i32)) -> isize {
    (x as u16 as u32 | ((y as u16 as u32) << 16)) as isize
}

pub(crate) fn client_to_screen(raw: u64, (x, y): (i32, i32)) -> Result<isize> {
    let mut p = POINT { x, y };
    ensure!(unsafe { ClientToScreen(raw as HWND, &mut p) } != 0, "无法换算工作台客户区命中坐标");
    Ok(packed((p.x, p.y)))
}

pub(crate) fn check_refresh_click(raw: u64) -> Result<()> {
    check_client_click(raw, qualification_points(raw)?[6])
}

pub(crate) fn check_client_click(raw: u64, pos: (i32, i32)) -> Result<()> {
    let hwnd = raw as HWND;
    ensure!(unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) == GetCurrentThreadId() }, "不是隔离工作台");
    let screen = client_to_screen(raw, pos)?;
    // SAFETY: one disposable, self-owned HWND. These are scoped regression
    // messages, not the separate Windows actual pointer qualification.
    unsafe {
        ensure!(SendMessageW(hwnd, WM_NCHITTEST, 0, screen) == HTCLIENT as isize, "控制区不应进入非客户区");
        let client = packed(pos);
        SendMessageW(hwnd, WM_MOUSEMOVE, 0, client);
        SendMessageW(hwnd, WM_LBUTTONDOWN, 1, client);
        SendMessageW(hwnd, WM_LBUTTONUP, 0, client);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn fractional_dpi_caption_rounds_inward_and_control_outward() {
        let drag = Bounds::new(point(px(1.), px(12.)), size(px(106.), px(29.)));
        let control = Bounds::new(point(px(107.), px(12.)), size(px(40.), px(29.)));
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            assert!(!physical_bounds(drag, scale, Part::Title).unwrap()
                .intersects(&physical_bounds(control, scale, Part::Refresh).unwrap()));
        }
    }

    #[test]
    fn top_resize_covers_both_corners_but_never_reaches_caption_controls() {
        let size = (1000, 701);
        assert_eq!(top_resize(POINT { x: 1, y: 11 }, size, (12, 12)), Some(HTTOPLEFT));
        assert_eq!(top_resize(POINT { x: 998, y: 0 }, size, (12, 12)), Some(HTTOPRIGHT));
        assert_eq!(top_resize(POINT { x: 662, y: 3 }, size, (12, 12)), Some(HTTOP));
        assert_eq!(top_resize(POINT { x: 662, y: 12 }, size, (12, 12)), None);
    }
}
