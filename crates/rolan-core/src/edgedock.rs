// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 贴边吸附自动隐藏的状态机（PRD §5.3.2）。
//!
//! 行为：面板拖到屏幕左/右/上边缘吸附并收起，保留 3px 感应条；
//! 鼠标触边驻留 150ms（可调）滑出；离开面板 300ms（可调）收回；可整体关闭。
//! 下边缘不支持（留给任务栏）。
//!
//! **实现选择**：PRD §5.3.2 给了两种方案（A 自绘感应窗口 + `TrackMouseEvent`，
//! B `SHAppBarMessage`）。这里走 A 的变体：**不额外创建感应窗口**，
//! 而是在已有的 60ms 轮询里读鼠标坐标做命中判定。
//! 这样既不装全局钩子（PRD §5.1.5 / §7.3-5 明确禁止），
//! 也不会与任务栏抢 autohide bar 名额，跨屏时只要换一个 [`MonitorInfo`] 即可重建。
//!
//! 状态机是纯逻辑，所有延时与几何都能单测。

use std::time::{Duration, Instant};

use crate::geometry::{MonitorInfo, Rect, concealed_rect, revealed_rect, sensor_bar_rect};
use crate::model::{EdgeDockSettings, ScreenEdge};

/// 收起后仍留在屏内的厚度（DIP），即"3px 感应条"。
pub const PEEK_DIP: f32 = 3.0;

/// 当前处于哪个阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockPhase {
    /// 未吸附
    Undocked,
    /// 已收起，只露出感应条
    Concealed,
    /// 鼠标在感应条上，正在等驻留时间
    PendingReveal,
    /// 已滑出
    Revealed,
    /// 鼠标已离开面板，正在等收回时间
    PendingConceal,
}

/// 状态机要求外部执行的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockAction {
    /// 滑出到该矩形并显示（不抢焦点）
    Reveal(Rect),
    /// 收起到该矩形
    Conceal(Rect),
}

/// 贴边控制器。
#[derive(Debug, Clone)]
pub struct EdgeDockController {
    phase: DockPhase,
    edge: Option<ScreenEdge>,
    /// 吸附时记下的完整面板矩形（滑出时用它复位）
    anchored: Option<Rect>,
    /// 进入 Pending* 的时刻
    pending_since: Option<Instant>,
    require_edge_reentry: bool,
}

impl Default for EdgeDockController {
    fn default() -> Self {
        EdgeDockController {
            phase: DockPhase::Undocked,
            edge: None,
            anchored: None,
            pending_since: None,
            require_edge_reentry: false,
        }
    }
}

impl EdgeDockController {
    pub fn phase(&self) -> DockPhase {
        self.phase
    }

    pub fn edge(&self) -> Option<ScreenEdge> {
        self.edge
    }

    pub fn is_docked(&self) -> bool {
        self.phase != DockPhase::Undocked
    }

    /// 当前是否处于"只露出感应条"的状态（此时不应渲染内容）。
    pub fn is_concealed(&self) -> bool {
        matches!(self.phase, DockPhase::Concealed | DockPhase::PendingReveal)
    }

    /// 吸附到某条边。`panel` 是吸附前的完整面板矩形。
    pub fn dock(&mut self, edge: ScreenEdge, monitor: &MonitorInfo, panel: Rect) -> DockAction {
        let revealed = revealed_rect(edge, monitor, panel);
        self.edge = Some(edge);
        self.anchored = Some(revealed);
        self.phase = DockPhase::Concealed;
        self.pending_since = None;
        self.require_edge_reentry = false;
        DockAction::Conceal(concealed_rect(edge, monitor, revealed, PEEK_DIP))
    }

    /// Explicit keyboard or window commands change visibility, not the saved anchor.
    pub fn set_revealed(&mut self,visible:bool,monitor:&MonitorInfo)->Option<Rect>{
        let rect=if visible{self.revealed_rect(monitor)?}else{self.concealed_rect(monitor)?};
        self.phase=if visible{DockPhase::Revealed}else{DockPhase::Concealed};
        self.pending_since=None;
        self.require_edge_reentry=false;
        Some(rect)
    }

    /// An explicit close while hovering the sensor must not immediately
    /// auto-reveal on the same hover. A new hover, or an explicit show, wins.
    pub fn require_edge_reentry(&mut self) {
        if self.is_concealed() {
            self.phase=DockPhase::Concealed;
            self.pending_since=None;
            self.require_edge_reentry=true;
        }
    }

    /// 解除吸附，恢复完整显示。
    pub fn undock(&mut self, monitor: &MonitorInfo) -> Option<DockAction> {
        let (edge, anchored) = (self.edge.take()?, self.anchored.take()?);
        self.phase = DockPhase::Undocked;
        self.pending_since = None;
        self.require_edge_reentry = false;
        Some(DockAction::Reveal(revealed_rect(edge, monitor, anchored)))
    }

    /// 感应条矩形（用于调试与命中判定）。
    pub fn sensor_rect(&self, monitor: &MonitorInfo, settings: &EdgeDockSettings) -> Option<Rect> {
        let edge = self.edge?;
        let anchored = self.anchored?;
        Some(sensor_bar_rect(
            edge,
            monitor,
            settings.sensor_thickness,
            anchored,
        ))
    }

    /// 完整滑出后的面板矩形。
    pub fn revealed_rect(&self, monitor: &MonitorInfo) -> Option<Rect> {
        let edge = self.edge?;
        let anchored = self.anchored?;
        Some(revealed_rect(edge, monitor, anchored))
    }

    /// 收起后的面板矩形。
    pub fn concealed_rect(&self, monitor: &MonitorInfo) -> Option<Rect> {
        let edge = self.edge?;
        let anchored = self.anchored?;
        Some(concealed_rect(
            edge,
            monitor,
            revealed_rect(edge, monitor, anchored),
            PEEK_DIP,
        ))
    }

    /// 跨屏拖动后重建：感应条必须绑定到面板所在屏幕（PRD §5.3.2）。
    pub fn rebind(&mut self, monitor: &MonitorInfo, panel: Rect) -> Option<DockAction> {
        let edge = self.edge?;
        Some(self.dock(edge, monitor, panel))
    }

    /// 驱动一次状态机。
    ///
    /// - `cursor`：物理像素鼠标坐标，取不到时传 None（按"不在感应区"处理）
    /// - `frozen`：排序模式下冻结面板位置、暂停贴边收起（PRD §5.1.3b）
    pub fn tick(
        &mut self,
        now: Instant,
        cursor: Option<(i32, i32)>,
        monitor: &MonitorInfo,
        settings: &EdgeDockSettings,
        frozen: bool,
    ) -> Option<DockAction> {
        if !settings.enabled || self.phase == DockPhase::Undocked {
            return None;
        }
        if frozen {
            // 冻结时保持现状，并清掉待定计时，避免松开 Alt 后立刻跳变
            self.pending_since = None;
            if self.phase == DockPhase::PendingConceal {
                self.phase = DockPhase::Revealed;
            }
            if self.phase == DockPhase::PendingReveal {
                self.phase = DockPhase::Concealed;
            }
            return None;
        }

        let sensor = self.sensor_rect(monitor, settings)?;
        let panel = self.revealed_rect(monitor)?;
        let in_sensor = cursor.is_some_and(|(x, y)| sensor.contains(x, y));
        let in_panel = cursor.is_some_and(|(x, y)| panel.contains(x, y));
        if self.require_edge_reentry {
            if in_sensor { return None; }
            self.require_edge_reentry=false;
        }

        match self.phase {
            DockPhase::Concealed => {
                if in_sensor {
                    self.phase = DockPhase::PendingReveal;
                    self.pending_since = Some(now);
                }
                None
            }
            DockPhase::PendingReveal => {
                if !in_sensor {
                    self.phase = DockPhase::Concealed;
                    self.pending_since = None;
                    return None;
                }
                let waited = self
                    .pending_since
                    .map(|since| now.saturating_duration_since(since))
                    .unwrap_or_default();
                if waited >= Duration::from_millis(settings.reveal_delay_ms) {
                    self.phase = DockPhase::Revealed;
                    self.pending_since = None;
                    return Some(DockAction::Reveal(panel));
                }
                None
            }
            DockPhase::Revealed => {
                if !in_panel {
                    self.phase = DockPhase::PendingConceal;
                    self.pending_since = Some(now);
                }
                None
            }
            DockPhase::PendingConceal => {
                if in_panel {
                    self.phase = DockPhase::Revealed;
                    self.pending_since = None;
                    return None;
                }
                let waited = self
                    .pending_since
                    .map(|since| now.saturating_duration_since(since))
                    .unwrap_or_default();
                if waited >= Duration::from_millis(settings.conceal_delay_ms) {
                    self.phase = DockPhase::Concealed;
                    self.pending_since = None;
                    return self.concealed_rect(monitor).map(DockAction::Conceal);
                }
                None
            }
            DockPhase::Undocked => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor() -> MonitorInfo {
        MonitorInfo {
            key: r"\\.\DISPLAY1".into(),
            monitor_rect: Rect::new(0, 0, 1920, 1080),
            work_rect: Rect::new(0, 0, 1920, 1032),
            scale: 1.0,
            is_primary: true,
        }
    }

    fn hidpi() -> MonitorInfo {
        MonitorInfo {
            key: r"\\.\DISPLAY2".into(),
            monitor_rect: Rect::new(1920, 0, 1920 + 3840, 2160),
            work_rect: Rect::new(1920, 0, 1920 + 3840, 2160),
            scale: 2.0,
            is_primary: false,
        }
    }

    fn settings() -> EdgeDockSettings {
        EdgeDockSettings {
            enabled: true,
            ..EdgeDockSettings::default()
        }
    }

    fn panel() -> Rect {
        Rect::from_size(1200, 300, 720, 460)
    }

    #[test]
    fn starts_undocked_and_ticks_are_noops() {
        let mut c = EdgeDockController::default();
        assert_eq!(c.phase(), DockPhase::Undocked);
        assert!(!c.is_docked());
        assert!(
            c.tick(Instant::now(), Some((0, 500)), &monitor(), &settings(), false)
                .is_none()
        );
    }

    #[test]
    fn docking_right_conceals_leaving_only_the_sensor_strip() {
        let mut c = EdgeDockController::default();
        let m = monitor();
        let action = c.dock(ScreenEdge::Right, &m, panel());
        assert_eq!(c.phase(), DockPhase::Concealed);
        assert!(c.is_concealed());
        match action {
            DockAction::Conceal(rect) => {
                assert_eq!(rect.left, m.monitor_rect.right - 3);
                assert_eq!(rect.width(), 720);
            }
            other => panic!("unexpected: {other:?}"),
        }
        let sensor = c.sensor_rect(&m, &settings()).unwrap();
        assert_eq!(sensor.width(), 3);
        assert_eq!(sensor.right, m.monitor_rect.right);
    }

    #[test]
    fn hovering_sensor_reveals_only_after_the_delay() {
        // PRD §5.3.2：鼠标触边驻留 150ms 才滑出
        let mut c = EdgeDockController::default();
        let m = monitor();
        let s = settings();
        c.dock(ScreenEdge::Right, &m, panel());
        let sensor = c.sensor_rect(&m, &s).unwrap();
        let inside = (sensor.left + 1, sensor.top + 10);

        let t0 = Instant::now();
        assert!(c.tick(t0, Some(inside), &m, &s, false).is_none());
        assert_eq!(c.phase(), DockPhase::PendingReveal);
        // 149ms 还不够
        assert!(
            c.tick(t0 + Duration::from_millis(149), Some(inside), &m, &s, false)
                .is_none()
        );
        // 150ms 到点
        let action = c
            .tick(t0 + Duration::from_millis(150), Some(inside), &m, &s, false)
            .expect("应滑出");
        assert!(matches!(action, DockAction::Reveal(_)));
        assert_eq!(c.phase(), DockPhase::Revealed);
        assert!(!c.is_concealed());
    }

    #[test]
    fn explicit_hotkey_hide_needs_a_new_hover_or_an_explicit_show() {
        let mut c=EdgeDockController::default();
        let m=monitor();
        let s=settings();
        c.dock(ScreenEdge::Right,&m,panel());
        let sensor=c.sensor_rect(&m,&s).unwrap();
        let point=Some((sensor.left+1,sensor.top+10));
        c.set_revealed(true,&m).unwrap();
        c.set_revealed(false,&m).unwrap();
        c.require_edge_reentry();

        let now=Instant::now();
        for elapsed in [0,500,900]{
            assert!(c.tick(now+Duration::from_millis(elapsed),point,&m,&s,false).is_none());
            assert_eq!(c.phase(),DockPhase::Concealed);
        }
        c.tick(now+Duration::from_secs(1),None,&m,&s,false);
        c.tick(now+Duration::from_millis(1050),point,&m,&s,false);
        assert!(matches!(c.tick(now+Duration::from_millis(1500),point,&m,&s,false),Some(DockAction::Reveal(_))));
        c.set_revealed(false,&m).unwrap();
        c.require_edge_reentry();
        c.set_revealed(true,&m).unwrap();
        assert_eq!(c.phase(),DockPhase::Revealed);
    }

    #[test]
    fn leaving_the_sensor_early_cancels_the_reveal() {
        let mut c = EdgeDockController::default();
        let m = monitor();
        let s = settings();
        c.dock(ScreenEdge::Right, &m, panel());
        let sensor = c.sensor_rect(&m, &s).unwrap();
        let t0 = Instant::now();
        c.tick(t0, Some((sensor.left + 1, sensor.top + 5)), &m, &s, false);
        assert_eq!(c.phase(), DockPhase::PendingReveal);
        // 鼠标移走
        c.tick(t0 + Duration::from_millis(50), Some((100, 100)), &m, &s, false);
        assert_eq!(c.phase(), DockPhase::Concealed);
        // 之后即使超过 150ms 也不会滑出
        assert!(
            c.tick(t0 + Duration::from_millis(500), Some((100, 100)), &m, &s, false)
                .is_none()
        );
    }

    #[test]
    fn leaving_the_panel_conceals_after_the_delay() {
        // PRD §5.3.2：离开面板 300ms 收回
        let mut c = EdgeDockController::default();
        let m = monitor();
        let s = settings();
        c.dock(ScreenEdge::Right, &m, panel());
        let sensor = c.sensor_rect(&m, &s).unwrap();
        let inside_sensor = (sensor.left + 1, sensor.top + 5);
        let t0 = Instant::now();
        c.tick(t0, Some(inside_sensor), &m, &s, false);
        c.tick(t0 + Duration::from_millis(150), Some(inside_sensor), &m, &s, false);
        assert_eq!(c.phase(), DockPhase::Revealed);

        let t1 = t0 + Duration::from_millis(200);
        assert!(c.tick(t1, Some((10, 10)), &m, &s, false).is_none());
        assert_eq!(c.phase(), DockPhase::PendingConceal);
        assert!(
            c.tick(t1 + Duration::from_millis(299), Some((10, 10)), &m, &s, false)
                .is_none()
        );
        let action = c
            .tick(t1 + Duration::from_millis(300), Some((10, 10)), &m, &s, false)
            .expect("应收回");
        assert!(matches!(action, DockAction::Conceal(_)));
        assert_eq!(c.phase(), DockPhase::Concealed);
    }

    #[test]
    fn moving_back_into_the_panel_cancels_the_conceal() {
        let mut c = EdgeDockController::default();
        let m = monitor();
        let s = settings();
        c.dock(ScreenEdge::Right, &m, panel());
        let sensor = c.sensor_rect(&m, &s).unwrap();
        let inside_sensor = (sensor.left + 1, sensor.top + 5);
        let t0 = Instant::now();
        c.tick(t0, Some(inside_sensor), &m, &s, false);
        c.tick(t0 + Duration::from_millis(150), Some(inside_sensor), &m, &s, false);

        let revealed = c.revealed_rect(&m).unwrap();
        let t1 = t0 + Duration::from_millis(200);
        c.tick(t1, Some((10, 10)), &m, &s, false);
        assert_eq!(c.phase(), DockPhase::PendingConceal);
        c.tick(
            t1 + Duration::from_millis(100),
            Some((revealed.left + 10, revealed.top + 10)),
            &m,
            &s,
            false,
        );
        assert_eq!(c.phase(), DockPhase::Revealed);
    }

    #[test]
    fn reorder_mode_freezes_the_dock() {
        // PRD §5.1.3b：排序模式下冻结面板位置、暂停贴边收起
        let mut c = EdgeDockController::default();
        let m = monitor();
        let s = settings();
        c.dock(ScreenEdge::Right, &m, panel());
        let sensor = c.sensor_rect(&m, &s).unwrap();
        let inside = (sensor.left + 1, sensor.top + 5);
        let t0 = Instant::now();
        c.tick(t0, Some(inside), &m, &s, false);
        assert_eq!(c.phase(), DockPhase::PendingReveal);
        // 进入排序模式：待定被取消，且不再滑出
        assert!(
            c.tick(t0 + Duration::from_millis(200), Some(inside), &m, &s, true)
                .is_none()
        );
        assert_eq!(c.phase(), DockPhase::Concealed);
    }

    #[test]
    fn disabled_setting_stops_everything() {
        let mut c = EdgeDockController::default();
        let m = monitor();
        let mut s = settings();
        c.dock(ScreenEdge::Right, &m, panel());
        s.enabled = false;
        let t0 = Instant::now();
        let sensor_hit = (m.monitor_rect.right - 1, 400);
        assert!(c.tick(t0, Some(sensor_hit), &m, &s, false).is_none());
        assert_eq!(c.phase(), DockPhase::Concealed, "关掉开关后状态不再推进");
    }

    #[test]
    fn missing_cursor_is_treated_as_outside() {
        let mut c = EdgeDockController::default();
        let m = monitor();
        let s = settings();
        c.dock(ScreenEdge::Right, &m, panel());
        let t0 = Instant::now();
        assert!(c.tick(t0, None, &m, &s, false).is_none());
        assert_eq!(c.phase(), DockPhase::Concealed);
    }

    #[test]
    fn undock_restores_the_full_panel() {
        let mut c = EdgeDockController::default();
        let m = monitor();
        c.dock(ScreenEdge::Left, &m, panel());
        let action = c.undock(&m).expect("应给出恢复矩形");
        match action {
            DockAction::Reveal(rect) => {
                assert_eq!(rect.left, m.monitor_rect.left);
                assert_eq!(rect.width(), 720);
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(c.phase(), DockPhase::Undocked);
        assert!(c.undock(&m).is_none(), "重复解除吸附应无动作");
    }

    #[test]
    fn explicit_keyboard_summon_keeps_docked_edge(){
        let m=monitor();let mut c=EdgeDockController::default();
        c.dock(ScreenEdge::Right,&m,panel());
        assert_eq!(c.set_revealed(true,&m),c.revealed_rect(&m));
        assert_eq!(c.phase(),DockPhase::Revealed);
        assert_eq!(c.set_revealed(false,&m),c.concealed_rect(&m));
        assert_eq!(c.phase(),DockPhase::Concealed);
        assert_eq!(c.edge(),Some(ScreenEdge::Right));
    }
    #[test]
    fn rebind_after_cross_monitor_drag_uses_new_monitor_dpi() {
        // PRD §5.3.2：跨屏拖动时感应条必须重建
        let mut c = EdgeDockController::default();
        let m1 = monitor();
        let s = settings();
        c.dock(ScreenEdge::Right, &m1, panel());
        assert_eq!(c.sensor_rect(&m1, &s).unwrap().width(), 3);

        let m2 = hidpi();
        let panel_on_2 = Rect::from_size(1920 + 100, 200, 1440, 920);
        c.rebind(&m2, panel_on_2).expect("应重建");
        let sensor = c.sensor_rect(&m2, &s).unwrap();
        assert_eq!(sensor.width(), 6, "2× 屏上 3 DIP = 6 物理像素");
        assert_eq!(sensor.right, m2.monitor_rect.right);
    }

    #[test]
    fn top_edge_dock_works_and_bottom_is_not_representable() {
        let mut c = EdgeDockController::default();
        let m = monitor();
        let s = settings();
        c.dock(ScreenEdge::Top, &m, panel());
        let sensor = c.sensor_rect(&m, &s).unwrap();
        assert_eq!(sensor.top, m.monitor_rect.top);
        assert_eq!(sensor.height(), 3);
        // ScreenEdge 里就没有 Bottom，下边缘留给任务栏
        let all = [ScreenEdge::Left, ScreenEdge::Right, ScreenEdge::Top];
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn custom_delays_are_respected() {
        let mut c = EdgeDockController::default();
        let m = monitor();
        let s = EdgeDockSettings {
            enabled: true,
            reveal_delay_ms: 50,
            conceal_delay_ms: 80,
            ..EdgeDockSettings::default()
        };
        c.dock(ScreenEdge::Right, &m, panel());
        let sensor = c.sensor_rect(&m, &s).unwrap();
        let inside = (sensor.left + 1, sensor.top + 5);
        let t0 = Instant::now();
        c.tick(t0, Some(inside), &m, &s, false);
        assert!(
            c.tick(t0 + Duration::from_millis(49), Some(inside), &m, &s, false)
                .is_none()
        );
        assert!(
            c.tick(t0 + Duration::from_millis(50), Some(inside), &m, &s, false)
                .is_some()
        );
    }
}
