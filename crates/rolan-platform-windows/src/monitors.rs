//! 显示器枚举与 Per-Monitor DPI（PRD §7.3-1、§7.3-2、§5.3.4）。
//!
//! `EnumDisplayMonitors` + `GetMonitorInfoW`（区分 `rcMonitor` / `rcWork`）
//! + `GetDpiForMonitor`，产出平台无关的 [`MonitorSet`] 供核心几何计算使用。

use rolan_core::geometry::{MonitorInfo, MonitorSet, Rect};
use windows::Win32::Foundation::{LPARAM, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::BOOL;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`
const PER_MONITOR_AWARE_V2: isize = -4;

/// 声明 Per-Monitor DPI V2（PRD §7.3-1，P0 正确性底线）。
///
/// 正常情况下应由应用清单声明；这里作为兜底在进程启动最早期调用一次。
pub fn enable_per_monitor_dpi_v2() -> bool {
    // SAFETY: 只在进程启动早期调用一次；已由清单声明时会返回错误，忽略即可
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT(PER_MONITOR_AWARE_V2 as *mut _)).is_ok()
    }
}

/// 枚举全部显示器。
pub fn enumerate() -> MonitorSet {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    // SAFETY: 回调只往 monitors 里 push，lparam 指向本地 Vec 且在调用期间有效
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(std::ptr::from_mut(&mut monitors) as isize),
        );
    }
    if monitors.is_empty() {
        tracing::warn!("未枚举到任何显示器，使用 1920x1080 兜底");
        monitors.push(MonitorInfo {
            key: r"\\.\DISPLAY1".into(),
            monitor_rect: Rect::new(0, 0, 1920, 1080),
            work_rect: Rect::new(0, 0, 1920, 1032),
            scale: 1.0,
            is_primary: true,
        });
    }
    MonitorSet::new(monitors)
}

unsafe extern "system" fn enum_proc(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: lparam 由 enumerate 传入，指向存活的 Vec<MonitorInfo>
    let monitors = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };
    if let Some(info) = describe(monitor) {
        monitors.push(info);
    }
    BOOL::from(true)
}

/// 读取一块显示器的几何与 DPI。
pub fn describe(monitor: HMONITOR) -> Option<MonitorInfo> {
    let mut info = MONITORINFOEXW {
        monitorInfo: MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFOEXW>() as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: cbSize 已按 MONITORINFOEXW 填好
    let ok = unsafe { GetMonitorInfoW(monitor, std::ptr::from_mut(&mut info).cast()) };
    if !ok.as_bool() {
        return None;
    }
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: 两个输出参数均为合法指针
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };

    Some(MonitorInfo {
        key: crate::util::wide_to_string(&info.szDevice),
        monitor_rect: to_rect(info.monitorInfo.rcMonitor),
        work_rect: to_rect(info.monitorInfo.rcWork),
        scale: dpi_x as f32 / 96.0,
        is_primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

/// 鼠标当前所在显示器（PRD §5.3.4 跟随鼠标策略）。
pub fn monitor_at_cursor() -> Option<MonitorInfo> {
    let point = cursor_position()?;
    // SAFETY: point 为值传递
    let monitor = unsafe {
        MonitorFromPoint(
            POINT {
                x: point.0,
                y: point.1,
            },
            MONITOR_DEFAULTTONEAREST,
        )
    };
    describe(monitor)
}

/// 当前鼠标物理坐标。
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    // SAFETY: point 为合法输出指针
    let ok = unsafe { GetCursorPos(&mut point) };
    ok.ok().map(|()| (point.x, point.y))
}

fn to_rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumeration_returns_at_least_one_monitor_with_primary() {
        let set = enumerate();
        assert!(!set.monitors.is_empty());
        assert!(set.primary().is_some());
        for m in &set.monitors {
            assert!(m.monitor_rect.width() > 0, "{m:?}");
            assert!(m.monitor_rect.height() > 0, "{m:?}");
            // 工作区必须落在整屏范围内（PRD §7.3-2）
            assert!(m.work_rect.width() <= m.monitor_rect.width(), "{m:?}");
            assert!(m.work_rect.height() <= m.monitor_rect.height(), "{m:?}");
            assert!(m.scale >= 1.0, "{m:?}");
            assert!(!m.key.is_empty(), "{m:?}");
        }
    }

    #[test]
    fn cursor_monitor_is_part_of_the_enumerated_set() {
        let set = enumerate();
        if let Some(at_cursor) = monitor_at_cursor() {
            assert!(
                set.by_key(&at_cursor.key).is_some(),
                "鼠标所在屏应在枚举结果中：{at_cursor:?}"
            );
        }
    }

    #[test]
    fn dpi_awareness_call_is_safe_to_repeat() {
        // 第一次可能成功也可能因清单已声明而失败，但不应崩
        let _ = enable_per_monitor_dpi_v2();
        let _ = enable_per_monitor_dpi_v2();
    }
}
