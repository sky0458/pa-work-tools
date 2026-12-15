// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! Return focus through the OS policy; never join another process input queue.
use rolan_platform::ForegroundTracker;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsIconic, IsWindow, IsWindowVisible,
    SW_RESTORE, SetForegroundWindow, ShowWindow,
};

/// Windows 前台窗口追踪。
#[derive(Debug, Default)]
pub struct WindowsForegroundTracker;

impl ForegroundTracker for WindowsForegroundTracker {
    fn current(&self) -> Option<u64> {
        // SAFETY: 无参数只读调用
        let hwnd = unsafe { GetForegroundWindow() };
        (!hwnd.is_invalid()).then(|| hwnd.0 as u64)
    }

    fn restore(&self, window: u64) -> bool {
        let target = HWND(window as *mut std::ffi::c_void);
        // SAFETY: 只读校验句柄有效性
        if unsafe { !IsWindow(Some(target)).as_bool() } {
            tracing::debug!("焦点归还目标窗口已不存在，跳过");
            return false;
        }
        // SAFETY: 只读校验可见性
        if unsafe { !IsWindowVisible(target).as_bool() } {
            tracing::debug!("焦点归还目标窗口不可见，跳过");
            return false;
        }

        // SAFETY: window was validated above. Do not undo a maximised state.
        unsafe {
            if IsIconic(target).as_bool() { let _ = ShowWindow(target, SW_RESTORE); }
            SetForegroundWindow(target).as_bool() && GetForegroundWindow() == target
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_foreground_is_queryable() {
        // 结果依赖运行环境（无窗口会话可能为 None），只要求不 panic
        let _ = WindowsForegroundTracker.current();
    }

    #[test]
    fn restoring_an_invalid_handle_fails_gracefully() {
        let t = WindowsForegroundTracker;
        assert!(!t.restore(0), "空句柄必须直接失败");
        assert!(!t.restore(0xDEAD_BEEF), "无效句柄必须直接失败而不是崩溃");
    }

    #[test]
    fn restoring_current_foreground_is_idempotent() {
        let t = WindowsForegroundTracker;
        if let Some(hwnd) = t.current() {
            // 把焦点还给当前已在前台的窗口应当成功或至少不崩
            let _ = t.restore(hwnd);
        }
    }
}
