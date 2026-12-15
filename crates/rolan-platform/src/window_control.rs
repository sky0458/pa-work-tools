//! 面板窗口的显隐与几何控制（PRD §5.1.7、§5.1.5、§5.3.4、§5.3.5）。
//!
//! GPUI 只暴露 `activate_window` / `minimize_window`，没有"隐藏但不销毁"的能力，
//! 而 PRD §5.1.7 明确要求 **离屏预热 + `Visibility`/`SW_SHOWNA` 切换、不重建窗口**。
//! 因此这里补一层窗口控制抽象，Windows 侧用 `ShowWindow` / `SetWindowPos` 实现。

use rolan_core::geometry::{MonitorSet, Rect};

/// 显示方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowMode {
    /// 显示并抢焦点（PRD §5.3.1b：拿不到键盘焦点就没法打字）
    Activate,
    /// 显示但不激活（`SW_SHOWNA`，用于贴边滑出这类不该抢焦点的场景）
    NoActivate,
}

/// 面板窗口控制。
pub trait WindowControl: Send {
    /// 显示窗口。
    fn show(&self, window: u64, mode: ShowMode) -> bool;

    /// 隐藏窗口（不销毁）。
    fn hide(&self, window: u64) -> bool;

    /// 当前是否可见。
    fn is_visible(&self, window: u64) -> bool;

    /// 置顶开关（PRD §5.1.5 可选置顶 / §5.3.5 全屏覆盖）。
    fn set_topmost(&self, window: u64, topmost: bool) -> bool;

    /// 直接设置物理像素矩形（贴边滑出/收起需要绕过 GPUI 的逻辑像素坐标）。
    fn set_bounds(&self, window: u64, rect: Rect) -> bool;

    /// 当前鼠标物理坐标（贴边感应判定用，PRD §5.3.2）。
    ///
    /// 默认 None：回退平台没有实现，贴边功能自然不生效。
    fn cursor_position(&self) -> Option<(i32, i32)> {
        None
    }

    /// 枚举显示器（插拔屏幕后需要重新读取，PRD §5.3.4）。
    fn monitors(&self) -> MonitorSet {
        MonitorSet::default()
    }

    /// 前台窗口是否占满整块屏幕（PRD §5.3.5 "不打扰"策略需要）。
    ///
    /// 默认 false：探测不到就按"可以呼出"处理，宁可多弹也不要失灵。
    fn foreground_is_fullscreen(&self) -> bool {
        false
    }
}

/// 空实现：报告一律失败，调用方回落到 GPUI 自带的窗口行为。
#[derive(Debug, Default)]
pub struct NoopWindowControl;

impl WindowControl for NoopWindowControl {
    fn show(&self, _window: u64, _mode: ShowMode) -> bool {
        false
    }

    fn hide(&self, _window: u64) -> bool {
        false
    }

    fn is_visible(&self, _window: u64) -> bool {
        true
    }

    fn set_topmost(&self, _window: u64, _topmost: bool) -> bool {
        false
    }

    fn set_bounds(&self, _window: u64, _rect: Rect) -> bool {
        false
    }
}

/// 记录调用的测试桩。
#[derive(Debug, Default)]
pub struct RecordingWindowControl {
    pub calls: std::sync::Mutex<Vec<String>>,
    pub visible: std::sync::atomic::AtomicBool,
}

impl RecordingWindowControl {
    pub fn recorded(&self) -> Vec<String> {
        self.calls.lock().map(|v| v.clone()).unwrap_or_default()
    }

    fn record(&self, what: impl Into<String>) {
        if let Ok(mut v) = self.calls.lock() {
            v.push(what.into());
        }
    }
}

impl WindowControl for RecordingWindowControl {
    fn show(&self, window: u64, mode: ShowMode) -> bool {
        self.record(format!("show({window},{mode:?})"));
        self.visible
            .store(true, std::sync::atomic::Ordering::Relaxed);
        true
    }

    fn hide(&self, window: u64) -> bool {
        self.record(format!("hide({window})"));
        self.visible
            .store(false, std::sync::atomic::Ordering::Relaxed);
        true
    }

    fn is_visible(&self, _window: u64) -> bool {
        self.visible.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn set_topmost(&self, window: u64, topmost: bool) -> bool {
        self.record(format!("topmost({window},{topmost})"));
        true
    }

    fn set_bounds(&self, window: u64, rect: Rect) -> bool {
        self.record(format!(
            "bounds({window},{},{},{}x{})",
            rect.left,
            rect.top,
            rect.width(),
            rect.height()
        ));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_reports_failure_so_caller_can_fall_back() {
        let c = NoopWindowControl;
        assert!(!c.show(1, ShowMode::Activate));
        assert!(!c.hide(1));
        assert!(!c.set_topmost(1, true));
        assert!(!c.set_bounds(1, Rect::new(0, 0, 10, 10)));
        assert!(c.is_visible(1), "无法探测时按可见处理");
    }

    #[test]
    fn recording_control_tracks_visibility_and_calls() {
        let c = RecordingWindowControl::default();
        assert!(!c.is_visible(1));
        assert!(c.show(1, ShowMode::Activate));
        assert!(c.is_visible(1));
        assert!(c.hide(1));
        assert!(!c.is_visible(1));
        c.set_topmost(1, true);
        c.set_bounds(1, Rect::from_size(10, 20, 720, 460));
        assert_eq!(
            c.recorded(),
            vec![
                "show(1,Activate)".to_string(),
                "hide(1)".to_string(),
                "topmost(1,true)".to_string(),
                "bounds(1,10,20,720x460)".to_string(),
            ]
        );
    }

    #[test]
    fn fullscreen_detection_defaults_to_false() {
        // 探测不到时必须允许呼出，否则"不打扰"会把面板彻底锁死
        assert!(!NoopWindowControl.foreground_is_fullscreen());
        assert!(!RecordingWindowControl::default().foreground_is_fullscreen());
    }

    #[test]
    fn no_activate_mode_is_distinct() {
        let c = RecordingWindowControl::default();
        c.show(2, ShowMode::NoActivate);
        assert_eq!(c.recorded(), vec!["show(2,NoActivate)".to_string()]);
    }
}
