//! Owned GPUI windows: USER32 movement, resizing, focus and z-order. No cross-process control.
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use anyhow::{ensure, Result};
use gpui::{px, size, Bounds, Pixels, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions};
use rolan_core::geometry::{MonitorInfo, MonitorSet, Rect};
use rolan_platform::{ShowMode, WindowControl};
use rolan_platform_windows::{monitors, window_control::{foreground_launcher, WindowsWindowControl}};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{Dwm::DwmIsCompositionEnabled, Gdi::ScreenToClient},
    System::Threading::GetCurrentThreadId,
    UI::{HiDpi::GetDpiForWindow, Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass}, WindowsAndMessaging::*},
};

use super::prefs::Frame;

const SUBCLASS: usize = 0x5041_4e54;
pub const BAR_HEIGHT: i32 = 44;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role { Bar, Note }

struct Surface {
    role: Role,
    painted: Option<(Rect, i32, i32, u32)>,
    changed: Rc<dyn Fn(Frame)>,
}
thread_local! {
    static SURFACES: RefCell<HashMap<u64, Surface>> = RefCell::new(HashMap::new());
}

fn screen_coords(l: isize) -> (i32, i32) { (l as i16 as i32, (l >> 16) as i16 as i32) }

pub fn high_contrast() -> bool {
    // Mirror the read-only HIGHCONTRASTW layout already used by the native host.
    #[repr(C)]
    struct Contrast { size: u32, flags: u32, scheme: *mut u16 }
    let mut mode = Contrast {size: std::mem::size_of::<Contrast>() as u32,
        flags: 0, scheme: std::ptr::null_mut()};
    unsafe {SystemParametersInfoW(SPI_GETHIGHCONTRAST,mode.size,std::ptr::from_mut(&mut mode).cast(),0)!=0
        && mode.flags & 1 != 0}
}
pub fn transparency() -> bool {
    let mut composed = 0;
    !high_contrast() && unsafe { DwmIsCompositionEnabled(&mut composed) >= 0 && composed != 0 }
}

pub fn options(initial: Bounds<Pixels>, role: Role) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(initial)),
        window_min_size: if role == Role::Note { Some(size(px(218.),px(142.))) } else { None },
        titlebar: Some(gpui::TitlebarOptions { appears_transparent: true, ..Default::default() }),
        kind: WindowKind::Normal, show: false, focus: false,
        is_resizable: role == Role::Note, is_movable: true, is_minimizable: false,
        window_background: if role == Role::Note && transparency() { WindowBackgroundAppearance::Transparent }
            else { WindowBackgroundAppearance::Opaque },
        ..Default::default()
    }
}

pub fn raw(win: &Window) -> Option<u64> { rolan_ui::window::native_handle(win) }

pub fn install(raw: u64, role: Role, moved: impl Fn(Frame) + 'static) -> Result<()> {
    let hwnd = raw as HWND;
    unsafe {
        ensure!(GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) == GetCurrentThreadId(),
            "便签窗口不属于当前界面线程");
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let frame = WS_CAPTION | WS_SYSMENU | if role == Role::Note { WS_THICKFRAME } else { 0 };
        let cleaned = style & !((WS_MAXIMIZEBOX | WS_MINIMIZEBOX | WS_POPUP | WS_THICKFRAME) as isize);
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SURFACES.with_borrow_mut(|surfaces| {
            surfaces.insert(raw, Surface { role, painted: None, changed: Rc::new(moved) });
        });
        if SetWindowSubclass(hwnd, Some(proc), SUBCLASS, 0) == 0 {
            SURFACES.with_borrow_mut(|surfaces| { surfaces.remove(&raw); });
            anyhow::bail!("无法安装便签窗口交互");
        }
        SetWindowLongPtrW(hwnd, GWL_STYLE, cleaned | frame as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex & !((WS_EX_APPWINDOW | WS_EX_NOACTIVATE) as isize)) | WS_EX_TOOLWINDOW as isize);
        ensure!(SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED) != 0,
            "系统未接受便签窗口边框");
    }
    Ok(())
}

pub fn paint_caption(window: &Window, bounds: Bounds<Pixels>) {
    let Some(raw) = raw(window) else { return; };
    let hwnd = raw as HWND;
    let mut client = RECT::default();
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 || unsafe { GetClientRect(hwnd, &mut client) } == 0 { return; }
    let scale = dpi as f32 / 96.0;
    let pixel = |x: Pixels| (f32::from(x) * scale).round() as i32;
    let region = Rect::new(pixel(bounds.left()), pixel(bounds.top()), pixel(bounds.right()), pixel(bounds.bottom()));
    SURFACES.with_borrow_mut(|surfaces| {
        if let Some(surface) = surfaces.get_mut(&raw) {
            surface.painted = Some((region, client.right, client.bottom, dpi));
        }
    });
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: usize, l: isize, id: usize, _: usize) -> isize {
    unsafe {
        match msg {
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(proc), id);
                SURFACES.with_borrow_mut(|s| { s.remove(&(hwnd as u64)); });
            }
            WM_NCCALCSIZE => return 0,
            WM_NCHITTEST => {
                let (x,y) = screen_coords(l);
                let dpi = GetDpiForWindow(hwnd);
                let info = SURFACES.with_borrow(|s| s.get(&(hwnd as u64)).map(|s| (s.role,s.painted)));
                if let Some((role, painted)) = info {
                    // A right/bottom drag edge can never eat a painted title button.
                    let mut r = RECT::default();
                    if role == Role::Note && GetWindowRect(hwnd, &mut r) != 0 {
                        let e = (dpi.max(96) * 5).div_ceil(96) as i32;
                        let right = x >= r.right-e && x < r.right;
                        let left = x >= r.left && x < r.left + e;
                        let bottom = y >= r.bottom-e && y < r.bottom;
                        let top = y >= r.top && y < r.top + e;
                        match (left,right,top,bottom) {
                            (true,_,true,_) => return HTTOPLEFT as isize,
                            (_,true,true,_) => return HTTOPRIGHT as isize,
                            (true,_,_,true) => return HTBOTTOMLEFT as isize,
                            (_,true,_,true) => return HTBOTTOMRIGHT as isize,
                            (_,_,_,true) => return HTBOTTOM as isize,
                            (_,_,true,_) => return HTTOP as isize,
                            (true,_,_,_) => return HTLEFT as isize,
                            (_,true,_,_) => return HTRIGHT as isize,
                            _ => {}
                        }
                    }
                    let mut point = POINT { x,y };
                    let mut client = RECT::default();
                    if ScreenToClient(hwnd, &mut point) != 0 && GetClientRect(hwnd, &mut client) != 0 {
                        if painted.is_some_and(|(region,w,h,d)| d == dpi && w == client.right && h == client.bottom && region.contains(point.x,point.y)) {
                            return HTCAPTION as isize;
                        }
                        if (0..client.right).contains(&point.x) && (0..client.bottom).contains(&point.y) {
                            return HTCLIENT as isize;
                        }
                    }
                }
            }
            WM_NCLBUTTONDOWN if w as u32 != HTCLIENT => return DefWindowProcW(hwnd,msg,w,l),
            // Double-clicking a paper title should not maximize a sticky note.
            WM_NCLBUTTONDBLCLK if w == HTCAPTION as usize => return 0,
            WM_EXITSIZEMOVE => {
                let callback = SURFACES.with_borrow(|s| s.get(&(hwnd as u64)).map(|x| x.changed.clone()));
                if let (Some(callback), Some(frame)) = (callback, remember(hwnd as u64)) { callback(frame); }
            }
            _ => {}
        }
        DefSubclassProc(hwnd,msg,w,l)
    }
}

pub fn actual(raw: u64) -> Option<Rect> {
    let mut rect = RECT::default();
    (unsafe { GetWindowRect(raw as HWND, &mut rect) } != 0)
        .then_some(Rect::new(rect.left, rect.top, rect.right, rect.bottom))
}

fn remember(raw: u64) -> Option<Frame> {
    let rect = actual(raw)?;
    let monitors = monitors::enumerate();
    let (x,y) = rect.center();
    let monitor = monitors.from_point(x,y)?;
    let logical = |value: i32| monitor.to_dip(value as f32).round() as i32;
    Some(Frame { monitor: monitor.key.clone(), x: logical(rect.left - monitor.work_rect.left),
        y: logical(rect.top - monitor.work_rect.top), width: logical(rect.width()), height: logical(rect.height()) })
}

fn clamp(monitor: &MonitorInfo, x: i32, y: i32, w: i32, h: i32) -> Rect {
    let area = monitor.work_rect;
    let physical = |value: i32| monitor.to_physical(value as f32).round() as i32;
    let width = physical(w).clamp(1, area.width().max(1));
    let height = physical(h).clamp(1, area.height().max(1));
    let left = area.left.saturating_add(physical(x)).clamp(area.left, (area.right-width).max(area.left));
    let top = area.top.saturating_add(physical(y)).clamp(area.top, (area.bottom-height).max(area.top));
    Rect::from_size(left, top, width, height)
}

pub fn place_note(screens: &MonitorSet, saved: Option<&Frame>, index: usize, preferred: Option<&str>) -> Option<Rect> {
    let monitor = saved.and_then(|f| screens.by_key(&f.monitor))
        .or_else(|| if saved.is_none() { preferred.and_then(|key| screens.by_key(key)) } else { None })
        .or_else(|| screens.primary())?;
    let step = (index % 8) as i32 * 28;
    Some(match saved {
        Some(f) => clamp(monitor, f.x, f.y, f.width.clamp(218,1600), f.height.clamp(142,1200)),
        None => clamp(monitor, 72+step, 92+step, 328, 254),
    })
}
pub fn place_bar(monitor: &MonitorInfo,saved: Option<&Frame>,height: i32) -> Rect {
    let width = 584;
    let x = ((monitor.work_size_dip().0 as i32 - width).max(0))/2;
    clamp(monitor,saved.map_or(x, |f| f.x), saved.map_or(5, |f| f.y), width,height)
}

pub fn set_bounds(raw: u64, rect: Rect) -> bool { WindowsWindowControl.set_bounds(raw, rect) }
pub fn hide(raw: u64) { WindowsWindowControl.hide(raw); }
pub fn top(raw: u64, enabled: bool) { WindowsWindowControl.set_topmost(raw, enabled); }
pub fn show(raw: u64, focus: bool) {
    WindowsWindowControl.show(raw, ShowMode::NoActivate);
    if focus { foreground_launcher(raw); }
}
pub fn visible(raw: u64) -> bool { WindowsWindowControl.is_visible(raw) }

#[cfg(test)]
mod tests {
    use super::*;
    fn screen(key: &str, rect: Rect, scale: f32, primary: bool) -> MonitorInfo {
        MonitorInfo { key: key.into(), monitor_rect: rect, work_rect: rect, scale, is_primary: primary }
    }
    #[test]
    fn unplug_and_negative_mixed_dpi_stay_in_work_rect() {
        let primary = screen("p",Rect::from_size(0,0,1920,1040),1.0,true);
        let secondary = screen("s",Rect::from_size(-2400,-480,2400,1440),1.5,false);
        let saved = Frame { monitor:"s".into(), x:80, y:20, width:328, height:254 };
        let mixed = place_note(&MonitorSet::new(vec![primary.clone(),secondary]),Some(&saved),0,None).unwrap();
        assert_eq!((mixed.left,mixed.top,mixed.width()),(-2280,-450,492));
        let unplug = place_note(&MonitorSet::new(vec![primary]),Some(&saved),0,None).unwrap();
        assert_eq!((unplug.left,unplug.top,unplug.width()),(80,20,328));
    }
}
