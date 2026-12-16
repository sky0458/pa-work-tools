//! Give the ordinary workbench HWND one native move route before its first
//! reveal. The parallel Rolan popup has its own layout and subclass.
use anyhow::{ensure, Context as _, Result};
use gpui::{canvas, prelude::*, Bounds, Pixels, Window};
use rolan_core::geometry::Rect;
use std::cell::Cell;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{ClientToScreen, ScreenToClient, UpdateWindow},
    System::Threading::GetCurrentThreadId,
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const ID: usize = 0x5041_4843;

#[derive(Clone, Copy)]
pub(crate) enum Part {
    Drag,
    Refresh,
}

// One main window per GPUI UI thread. Store only painted client coordinates,
// not a borrowed GPUI entity or the last pointer event.
#[derive(Clone, Copy)]
struct HitRegions {
    raw: u64,
    drag: Option<Rect>,
    refresh: Option<Rect>,
    size: (i32, i32),
    dpi: u32,
}
impl HitRegions {
    const fn empty(raw: u64) -> Self {
        Self { raw, drag: None, refresh: None, size: (0, 0), dpi: 0 }
    }
}
thread_local! {
    static REGIONS: Cell<HitRegions> = const { Cell::new(HitRegions::empty(0)) };
}

pub(crate) fn install(raw: u64) -> Result<()> {
    let hwnd = raw as HWND;
    // SAFETY: this is the freshly created GPUI HWND on the current UI thread.
    unsafe {
        ensure!(GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) == GetCurrentThreadId()
            && IsWindowVisible(hwnd) == 0, "工作台已显示或窗口线程不符");
        ensure!(SetWindowSubclass(hwnd, Some(window_proc), ID, 0) != 0,
            "无法安装工作台标题栏交互");
    }
    REGIONS.set(HitRegions::empty(raw));
    Ok(())
}

pub(crate) fn reveal(raw: u64) {
    // SAFETY: a fully initialized owned HWND. Call outside a mutable GPUI App
    // update, so the first WM_PAINT and activation can reach the live root.
    unsafe {
        ShowWindow(raw as HWND, SW_SHOW);
        UpdateWindow(raw as HWND);
    }
}

fn physical_bounds(bounds: Bounds<Pixels>, scale: f32, part: Part) -> Option<Rect> {
    let scaled = |p: Pixels| f32::from(p) * scale;
    let (left, top, right, bottom) = (
        scaled(bounds.origin.x), scaled(bounds.origin.y),
        scaled(bounds.origin.x + bounds.size.width),
        scaled(bounds.origin.y + bounds.size.height),
    );
    // Never take a partial pixel away from a neighboring client control at
    // fractional scale. The measured control rectangle rounds outward.
    let rect = match part {
        Part::Drag => Rect::new(left.ceil() as i32, top.ceil() as i32, right.floor() as i32, bottom.floor() as i32),
        Part::Refresh => Rect::new(left.floor() as i32, top.floor() as i32, right.ceil() as i32, bottom.ceil() as i32),
    };
    (rect.width() > 0 && rect.height() > 0).then_some(rect)
}

pub(crate) fn mark(part: Part) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, (), win: &mut Window, _| {
        let Some(raw) = rolan_ui::window::native_handle(win) else { return };
        let scale = win.scale_factor();
        let size = win.viewport_size();
        let rect = physical_bounds(bounds.intersect(&win.content_mask().bounds), scale, part);
        let mut geometry = REGIONS.get();
        if geometry.raw != raw { return }
        geometry.size = ((f32::from(size.width) * scale).round() as i32,
            (f32::from(size.height) * scale).round() as i32);
        geometry.dpi = (scale * 96.0).round() as u32;
        match part {
            Part::Drag => geometry.drag = rect,
            Part::Refresh => geometry.refresh = rect,
        }
        REGIONS.set(geometry);
    }).absolute().left_0().top_0().size_full()
}

fn same_client(hwnd: HWND, geometry: HitRegions) -> bool {
    let mut client = RECT::default();
    // SAFETY: pure queries on the owned HWND, with a live output rectangle.
    unsafe {
        GetClientRect(hwnd, &mut client) != 0
            && (client.right, client.bottom) == geometry.size
            && GetDpiForWindow(hwnd) == geometry.dpi
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: usize, l: isize, id: usize, _: usize) -> isize {
    // SAFETY: comctl32 calls on the owning UI thread. There is no application
    // pointer in the subclass and no GPUI call needed to find caption pixels.
    unsafe {
        match msg {
            WM_NCHITTEST => {
                // USER32 owns the real title bar, frame, and caption buttons.
                // The published client geometry cannot replace any of them.
                let hit = DefWindowProcW(hwnd, msg, w, l);
                if hit != HTCLIENT as isize || IsWindowVisible(hwnd) == 0
                    || GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_CAPTION as isize != WS_CAPTION as isize {
                    return hit;
                }
                let layout = REGIONS.get();
                if layout.raw != hwnd as u64 || layout.drag.is_none() { return hit; }
                let mut p = POINT { x: l as i16 as i32, y: (l >> 16) as i16 as i32 };
                if ScreenToClient(hwnd, &mut p) != 0
                    && layout.drag.is_some_and(|r| r.contains(p.x, p.y))
                    && !layout.refresh.is_some_and(|r| r.contains(p.x, p.y))
                    && same_client(hwnd, layout) {
                    return HTCAPTION as isize;
                }
                return hit;
            }
            WM_NCLBUTTONDOWN if w == HTCAPTION as usize => {
                // Don't pass a caption press through GPUI's input dispatch.
                // Keep the real USER32 move loop, original mouse anchor / drag
                // threshold, and its capture, snap and move/size messages.
                SendMessageW(hwnd, WM_SYSCOMMAND, (SC_MOVE | HTCAPTION) as usize, l);
                return 0;
            }
            WM_NCLBUTTONDBLCLK if w == HTCAPTION as usize => {
                return DefWindowProcW(hwnd, msg, w, l);
            }
            WM_NCDESTROY => {
                if REGIONS.get().raw == hwnd as u64 {
                    REGIONS.set(HitRegions::empty(0));
                }
                RemoveWindowSubclass(hwnd, Some(window_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

pub(crate) fn qualification_points(raw: u64) -> Result<[(i32, i32); 2]> {
    let layout = REGIONS.get();
    ensure!(layout.raw == raw && same_client(raw as HWND, layout),
        "没有与工作台实际客户区 / DPI 匹配的首帧布局");
    let drag = layout.drag.context("首帧没有绘制可拖动区域")?;
    let refresh = layout.refresh.context("首帧没有绘制刷新按钮")?;
    ensure!(!drag.intersects(&refresh), "页头拖动区域覆盖了工作台按钮");
    Ok([drag.center(), refresh.center()])
}

pub(crate) fn check_before_reveal(raw: u64) -> Result<()> {
    ensure!(unsafe { IsWindowVisible(raw as HWND) } == 0,
        "工作台在原生交互和首帧布局就绪前已被显示");
    qualification_points(raw)?;
    Ok(())
}

pub(crate) fn packed((x, y): (i32, i32)) -> isize {
    (x as u16 as u32 | ((y as u16 as u32) << 16)) as isize
}

pub(crate) fn client_to_screen(raw: u64, (x, y): (i32, i32)) -> Result<isize> {
    let mut p = POINT { x, y };
    ensure!(unsafe { ClientToScreen(raw as HWND, &mut p) } != 0,
        "无法换算工作台客户区命中坐标");
    Ok(packed((p.x, p.y)))
}

pub(crate) fn check_refresh_click(raw: u64) -> Result<()> {
    let hwnd = raw as HWND;
    let [_, refresh] = qualification_points(raw)?;
    ensure!(unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) == GetCurrentThreadId() },
        "按钮检查只适用于同线程隔离工作台");
    let screen = client_to_screen(raw, refresh)?;
    // SAFETY: only the actual refresh button on the private --check-package
    // HWND. These messages do not inject system input or hit another process.
    unsafe {
        ensure!(SendMessageW(hwnd, WM_NCHITTEST, 0, screen) == HTCLIENT as isize,
            "刷新按钮被标题栏命中覆盖");
        let client = packed(refresh);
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
        let adjacent = Bounds {
            origin: point(px(1.), px(5.)),
            size: size(px(106.), px(29.)),
        };
        let refresh = Bounds {
            origin: point(px(107.), px(5.)),
            size: size(px(40.), px(29.)),
        };
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let drag = physical_bounds(adjacent, scale, Part::Drag).unwrap();
            let control = physical_bounds(refresh, scale, Part::Refresh).unwrap();
            assert!(drag.contains(drag.center().0, drag.center().1));
            assert!(!drag.intersects(&control));
            assert!(control.contains(control.left, control.top));
        }
    }
}
