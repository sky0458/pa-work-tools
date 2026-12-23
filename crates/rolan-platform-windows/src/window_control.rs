// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 面板窗口的显隐与几何控制（PRD §5.1.7、§5.1.5、§5.3.4）。
//!
//! `SW_SHOWNA` / `SW_HIDE` 是 PRD 指定的呼出路径：**不重建窗口**，
//! 因此首次呼出不会为布局与字体加载付代价。

use rolan_core::geometry::{MonitorSet, Rect};
use rolan_platform::window_control::{ShowMode, WindowControl};
use windows::Win32::Foundation::HWND;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, HWND_NOTOPMOST, HWND_TOPMOST, IsWindowVisible,
    SW_HIDE, SW_SHOW, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SetForegroundWindow, SetWindowPos, ShowWindow,
};

/// Compare the actual capture of the calling UI thread; never take capture here.
pub fn launcher_owns_capture(raw: u64) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetCapture;
    // SAFETY: a read-only USER32 query confined to the calling thread's input queue.
    raw != 0 && unsafe { GetCapture() == WindowsWindowControl::hwnd(raw) }
}

/// Release only a gesture still captured by our exact launcher, never a
/// foreign HWND (including a modal dialog or another one of our surfaces).
pub fn release_launcher_capture(raw: u64) {
    use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    // SAFETY: GetCapture is specific to the calling UI thread.
    unsafe {
        if launcher_owns_capture(raw) {
            let _ = ReleaseCapture();
        }
    }
}

/// Query only Ctrl's instantaneous state. Callers restrict this read to a
/// visible panel's blur/edge gesture; no hook, events, or input history.
pub fn physical_ctrl_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
    // SAFETY: a read-only USER32 query. Its high bit is the current state.
    unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0 }
}

/// Activate only the independently shown launcher HWND after an explicit
/// desktop entry click or shortcut. Respect Windows foreground arbitration:
/// no Alt injection, thread attachment or activation of another window.
pub fn foreground_launcher(window: u64) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};

    let hwnd = WindowsWindowControl::hwnd(window);
    // SAFETY: caller passes the launcher HWND obtained from its own GPUI Window.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {return;}
        if GetForegroundWindow() != hwnd {
            let _ = SetForegroundWindow(hwnd);
        }
        // Foreground permission and keyboard focus are separate. SetFocus
        // only within the accepted foreground, never against another app.
        if GetForegroundWindow() == hwnd && GetFocus() != hwnd {
            let _ = SetFocus(Some(hwnd));
        }
    }
}

/// Windows 窗口控制。
#[derive(Debug, Default)]
pub struct WindowsWindowControl;

impl WindowsWindowControl {
    fn hwnd(window: u64) -> HWND {
        HWND(window as *mut std::ffi::c_void)
    }
}

impl WindowControl for WindowsWindowControl {
    fn show(&self, window: u64, mode: ShowMode) -> bool {
        let command = match mode {
            ShowMode::Activate => SW_SHOW,
            ShowMode::NoActivate => SW_SHOWNA,
        };
        // SAFETY: window 由调用方保证是有效 HWND；ShowWindow 无副作用输出
        unsafe {
            let _ = ShowWindow(Self::hwnd(window), command);
            IsWindowVisible(Self::hwnd(window)).as_bool()
        }
    }

    fn hide(&self, window: u64) -> bool {
        // SAFETY: 同上
        unsafe {
            let _ = ShowWindow(Self::hwnd(window), SW_HIDE);
            !IsWindowVisible(Self::hwnd(window)).as_bool()
        }
    }

    fn is_visible(&self, window: u64) -> bool {
        // SAFETY: 只读查询
        unsafe { IsWindowVisible(Self::hwnd(window)).as_bool() }
    }

    fn set_topmost(&self, window: u64, topmost: bool) -> bool {
        let insert_after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: 只改 Z 序，不动位置与尺寸
        unsafe {
            SetWindowPos(
                Self::hwnd(window),
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
            .is_ok()
        }
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        crate::monitors::cursor_position()
    }

    fn monitors(&self) -> MonitorSet {
        crate::monitors::enumerate()
    }

    /// 前台窗口是否覆盖整块屏幕。
    ///
    /// 判定方式是"窗口矩形 ⊇ 所在屏幕的 `rcMonitor`"。这条判据对全屏视频、
    /// 全屏浏览器与无边框全屏游戏都成立；**独占全屏 DirectX 游戏本来就盖不住**
    /// （PRD §5.3.5 已接受该限制），此时呼出等同无效，不影响判定的有用性。
    fn foreground_is_fullscreen(&self) -> bool {
        // SAFETY: 无参数只读调用
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.is_invalid() {
            return false;
        }
        let mut rect = RECT::default();
        // SAFETY: foreground 有效，rect 为合法输出
        if unsafe { GetWindowRect(foreground, &mut rect) }.is_err() {
            return false;
        }
        // SAFETY: foreground 有效
        let monitor = unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) };
        let Some(info) = crate::monitors::describe(monitor) else {
            return false;
        };
        let screen = info.monitor_rect;
        rect.left <= screen.left
            && rect.top <= screen.top
            && rect.right >= screen.right
            && rect.bottom >= screen.bottom
    }

    fn set_bounds(&self, window: u64, rect: Rect) -> bool {
        // SAFETY: 只改位置与尺寸，不改 Z 序、不激活
        unsafe {
            SetWindowPos(
                Self::hwnd(window),
                None,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
            )
            .is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_handle_operations_fail_without_panicking() {
        let c = WindowsWindowControl;
        assert!(!c.is_visible(0));
        assert!(!c.show(0, ShowMode::Activate));
        assert!(!c.set_topmost(0, true));
        assert!(!c.set_bounds(0, Rect::new(0, 0, 10, 10)));
    }

    #[test]
    fn cursor_and_monitors_are_available() {
        let c = WindowsWindowControl;
        // 无窗口会话下鼠标坐标可能取不到，但显示器至少一块
        let _ = c.cursor_position();
        assert!(!c.monitors().monitors.is_empty());
    }

    #[test]
    fn fullscreen_detection_does_not_panic() {
        // 结果依赖当前前台窗口，只要求可调用且不崩
        let _ = WindowsWindowControl.foreground_is_fullscreen();
    }

    #[test]
    fn hide_on_invalid_handle_reports_not_visible() {
        // 无效句柄本来就不可见，hide 视为"已达目标状态"
        assert!(WindowsWindowControl.hide(0));
    }
}
