// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 焦点归还（PRD §5.3.1b，Windows 特有 P0）。
//!
//! Win32 下 `WS_EX_NOACTIVATE` 能不激活但拿不到键盘焦点，二者不可兼得，
//! 因此 macOS 版“呼出不抢激活但能打字”**无法实现**。降级方案：
//!
//! 1. 呼出前记录 `GetForegroundWindow()`；
//! 2. 仅请求系统允许的前台切换。
//! 3. 隐藏时若未启动任何项目，把焦点还给记录的窗口；启动了项目则不归还。
//!
//! 不做这个的后果是“在编辑器里打字 → 呼出 → ESC → 焦点丢了”，体验会非常难受。

/// 前台窗口追踪与恢复。
pub trait ForegroundTracker: Send {
    /// 当前前台窗口的原生句柄。
    fn current(&self) -> Option<u64>;

    /// 把焦点还给指定窗口。返回是否成功。
    fn restore(&self, window: u64) -> bool;
}

/// 空实现：不追踪、不恢复（回退平台）。
#[derive(Debug, Default)]
pub struct NoopForegroundTracker;

impl ForegroundTracker for NoopForegroundTracker {
    fn current(&self) -> Option<u64> {
        None
    }

    fn restore(&self, _window: u64) -> bool {
        false
    }
}

/// 记录调用的测试桩。
#[derive(Debug, Default)]
pub struct RecordingForegroundTracker {
    /// 模拟“当前前台窗口”
    pub foreground: Option<u64>,
    pub restored: std::sync::Mutex<Vec<u64>>,
}

impl RecordingForegroundTracker {
    pub fn restored_windows(&self) -> Vec<u64> {
        self.restored.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

impl ForegroundTracker for RecordingForegroundTracker {
    fn current(&self) -> Option<u64> {
        self.foreground
    }

    fn restore(&self, window: u64) -> bool {
        if let Ok(mut v) = self.restored.lock() {
            v.push(window);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_tracker_reports_nothing() {
        let t = NoopForegroundTracker;
        assert!(t.current().is_none());
        assert!(!t.restore(1));
    }

    #[test]
    fn recording_tracker_captures_restore_calls() {
        let t = RecordingForegroundTracker {
            foreground: Some(0xABCD),
            ..Default::default()
        };
        assert_eq!(t.current(), Some(0xABCD));
        assert!(t.restore(0xABCD));
        assert!(t.restore(0x1234));
        assert_eq!(t.restored_windows(), vec![0xABCD, 0x1234]);
    }
}
