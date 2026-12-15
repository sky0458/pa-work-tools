//! 显示器几何与 DPI 换算（PRD §7.3-1、§7.3-2、§5.1.1、§5.3.2、§5.3.4）。
//!
//! Windows 上最容易翻车的一项：Per-Monitor DPI V2 下每块屏幕的缩放不同，
//! 面板位置、贴边感应条、图标像素尺寸全都要引入 DPI 维度。
//! 本模块全部是纯函数，可在任意平台单测。
//!
//! 约定：
//! - **DIP**（逻辑像素）用于所有持久化与布局计算；
//! - **物理像素** 只在与系统 API 交互的边界出现；
//! - 贴边判定用 `monitor_rect`（整屏），位置钳制用 `work_rect`（避开任务栏）。

use serde::{Deserialize, Serialize};

use crate::model::{PanelGeometry, ScreenEdge, tokens};

/// 物理像素矩形（左、上、右、下，右下为开区间，与 Win32 `RECT` 一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn from_size(left: i32, top: i32, width: i32, height: i32) -> Self {
        Rect::new(left, top, left + width, top + height)
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn center(&self) -> (i32, i32) {
        (
            self.left + self.width() / 2,
            self.top + self.height() / 2,
        )
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

/// 一块显示器。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorInfo {
    /// 稳定标识（Windows 用 `szDevice`，如 `\\.\DISPLAY1`）
    pub key: String,
    /// 整屏区域（`rcMonitor`），贴边判定用
    pub monitor_rect: Rect,
    /// 工作区（`rcWork`，避开任务栏），位置钳制用
    pub work_rect: Rect,
    /// 该屏的 DPI 缩放（96 DPI = 1.0）
    pub scale: f32,
    pub is_primary: bool,
}

impl MonitorInfo {
    /// 物理像素 → DIP。
    pub fn to_dip(&self, physical: f32) -> f32 {
        physical / self.scale.max(0.1)
    }

    /// DIP → 物理像素。
    pub fn to_physical(&self, dip: f32) -> f32 {
        dip * self.scale.max(0.1)
    }

    /// 工作区尺寸（DIP）。
    pub fn work_size_dip(&self) -> (f32, f32) {
        (
            self.to_dip(self.work_rect.width() as f32),
            self.to_dip(self.work_rect.height() as f32),
        )
    }
}

/// 显示器集合。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MonitorSet {
    pub monitors: Vec<MonitorInfo>,
}

impl MonitorSet {
    pub fn new(monitors: Vec<MonitorInfo>) -> Self {
        MonitorSet { monitors }
    }

    pub fn primary(&self) -> Option<&MonitorInfo> {
        self.monitors
            .iter()
            .find(|m| m.is_primary)
            .or_else(|| self.monitors.first())
    }

    pub fn by_key(&self, key: &str) -> Option<&MonitorInfo> {
        self.monitors.iter().find(|m| m.key == key)
    }

    /// 点所在的显示器（`MonitorFromPoint` 的纯函数版），落在缝隙里就取最近的。
    pub fn from_point(&self, x: i32, y: i32) -> Option<&MonitorInfo> {
        if let Some(m) = self.monitors.iter().find(|m| m.monitor_rect.contains(x, y)) {
            return Some(m);
        }
        self.monitors.iter().min_by_key(|m| {
            let (cx, cy) = m.monitor_rect.center();
            let dx = (cx - x) as i64;
            let dy = (cy - y) as i64;
            dx * dx + dy * dy
        })
    }

    /// 按 PRD §5.3.4 的多屏策略选出目标屏。
    pub fn target_monitor(
        &self,
        strategy: crate::model::MonitorStrategy,
        cursor: Option<(i32, i32)>,
    ) -> Option<&MonitorInfo> {
        match strategy {
            crate::model::MonitorStrategy::PrimaryOnly => self.primary(),
            crate::model::MonitorStrategy::FollowMouse => match cursor {
                Some((x, y)) => self.from_point(x, y),
                None => self.primary(),
            },
        }
    }
}

/// 把持久化的 [`PanelGeometry`] 解析成目标屏上的物理矩形。
///
/// PRD §5.1.1：位置以“所在显示器 + 相对工作区比例”存储，
/// 拔掉显示器后自动回落到主屏有效区域。
pub fn resolve_panel_rect(geometry: &PanelGeometry, monitors: &MonitorSet) -> Option<(String, Rect)> {
    let monitor = geometry
        .monitor_key
        .as_deref()
        .and_then(|k| monitors.by_key(k))
        .or_else(|| monitors.primary())?;

    let (min_w, min_h) = tokens::PANEL_MIN;
    let (work_w_dip, work_h_dip) = monitor.work_size_dip();
    let width_dip = geometry.width.clamp(min_w, work_w_dip.max(min_w));
    let height_dip = geometry.height.clamp(min_h, work_h_dip.max(min_h));

    let width = monitor.to_physical(width_dip).round() as i32;
    let height = monitor.to_physical(height_dip).round() as i32;

    // 比例是“左上角在工作区可用范围内的位置”，1.0 表示贴右/下边
    let free_w = (monitor.work_rect.width() - width).max(0);
    let free_h = (monitor.work_rect.height() - height).max(0);
    let left = monitor.work_rect.left + (geometry.x_ratio.clamp(0.0, 1.0) * free_w as f32).round() as i32;
    let top = monitor.work_rect.top + (geometry.y_ratio.clamp(0.0, 1.0) * free_h as f32).round() as i32;

    Some((
        monitor.key.clone(),
        Rect::from_size(left, top, width, height),
    ))
}

/// 把当前物理矩形回写成可持久化的比例形式。
pub fn capture_panel_geometry(rect: Rect, monitor: &MonitorInfo) -> PanelGeometry {
    let free_w = (monitor.work_rect.width() - rect.width()).max(0);
    let free_h = (monitor.work_rect.height() - rect.height()).max(0);
    let x_ratio = if free_w == 0 {
        0.0
    } else {
        ((rect.left - monitor.work_rect.left) as f32 / free_w as f32).clamp(0.0, 1.0)
    };
    let y_ratio = if free_h == 0 {
        0.0
    } else {
        ((rect.top - monitor.work_rect.top) as f32 / free_h as f32).clamp(0.0, 1.0)
    };
    PanelGeometry {
        monitor_key: Some(monitor.key.clone()),
        x_ratio,
        y_ratio,
        width: monitor.to_dip(rect.width() as f32),
        height: monitor.to_dip(rect.height() as f32),
    }
}

/// 两份面板几何是否足够接近。
///
/// 窗口拖动时每帧都会有 ±1px 抖动，直接比较会让防抖写入永远处于脏状态，
/// 因此记忆位置（PRD §5.1.1）时用这个阈值判定"真的动了"。
pub fn geometry_is_close(a: &PanelGeometry, b: &PanelGeometry) -> bool {
    a.monitor_key == b.monitor_key
        && (a.x_ratio - b.x_ratio).abs() < 0.002
        && (a.y_ratio - b.y_ratio).abs() < 0.002
        && (a.width - b.width).abs() < 1.0
        && (a.height - b.height).abs() < 1.0
}

/// 把矩形钳制回工作区内（拔显示器 / 改分辨率后的补救）。
pub fn clamp_to_work_area(rect: Rect, monitor: &MonitorInfo) -> Rect {
    let work = monitor.work_rect;
    let mut width = rect.width().min(work.width());
    let mut height = rect.height().min(work.height());
    width = width.max(1);
    height = height.max(1);
    let left = rect.left.clamp(work.left, (work.right - width).max(work.left));
    let top = rect.top.clamp(work.top, (work.bottom - height).max(work.top));
    Rect::from_size(left, top, width, height)
}

/// 面板拖到哪条边足够近，可以吸附（PRD §5.3.2，用整屏区域判定）。
pub fn dock_edge_for(rect: Rect, monitor: &MonitorInfo, threshold_dip: f32) -> Option<ScreenEdge> {
    let threshold = monitor.to_physical(threshold_dip).round() as i32;
    let m = monitor.monitor_rect;
    let left_gap = (rect.left - m.left).abs();
    let right_gap = (m.right - rect.right).abs();
    let top_gap = (rect.top - m.top).abs();

    let mut best: Option<(ScreenEdge, i32)> = None;
    for (edge, gap) in [
        (ScreenEdge::Left, left_gap),
        (ScreenEdge::Right, right_gap),
        (ScreenEdge::Top, top_gap),
    ] {
        if gap <= threshold && best.map(|(_, g)| gap < g).unwrap_or(true) {
            best = Some((edge, gap));
        }
    }
    best.map(|(e, _)| e)
}

/// 贴边收起后 3px 感应条的物理矩形（PRD §5.3.2）。
///
/// 感应条必须绑定到面板所在屏幕，跨屏拖动时需重建。
pub fn sensor_bar_rect(
    edge: ScreenEdge,
    monitor: &MonitorInfo,
    thickness_dip: f32,
    panel: Rect,
) -> Rect {
    let t = monitor.to_physical(thickness_dip).round().max(1.0) as i32;
    let m = monitor.monitor_rect;
    match edge {
        ScreenEdge::Left => Rect::new(m.left, panel.top, m.left + t, panel.bottom),
        ScreenEdge::Right => Rect::new(m.right - t, panel.top, m.right, panel.bottom),
        ScreenEdge::Top => Rect::new(panel.left, m.top, panel.right, m.top + t),
    }
}

/// 贴边收起时面板应该移动到的位置（只露出感应条）。
pub fn concealed_rect(edge: ScreenEdge, monitor: &MonitorInfo, panel: Rect, peek_dip: f32) -> Rect {
    let peek = monitor.to_physical(peek_dip).round().max(1.0) as i32;
    let m = monitor.monitor_rect;
    match edge {
        ScreenEdge::Left => Rect::from_size(
            m.left - panel.width() + peek,
            panel.top,
            panel.width(),
            panel.height(),
        ),
        ScreenEdge::Right => {
            Rect::from_size(m.right - peek, panel.top, panel.width(), panel.height())
        }
        ScreenEdge::Top => Rect::from_size(
            panel.left,
            m.top - panel.height() + peek,
            panel.width(),
            panel.height(),
        ),
    }
}

/// 贴边滑出时面板应该移动到的位置（完全露出，紧贴该边）。
pub fn revealed_rect(edge: ScreenEdge, monitor: &MonitorInfo, panel: Rect) -> Rect {
    let m = monitor.monitor_rect;
    match edge {
        ScreenEdge::Left => Rect::from_size(m.left, panel.top, panel.width(), panel.height()),
        ScreenEdge::Right => Rect::from_size(
            m.right - panel.width(),
            panel.top,
            panel.width(),
            panel.height(),
        ),
        ScreenEdge::Top => Rect::from_size(panel.left, m.top, panel.width(), panel.height()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MonitorStrategy;

    fn primary_1x() -> MonitorInfo {
        MonitorInfo {
            key: r"\\.\DISPLAY1".into(),
            monitor_rect: Rect::new(0, 0, 1920, 1080),
            // 底部 48px 任务栏
            work_rect: Rect::new(0, 0, 1920, 1032),
            scale: 1.0,
            is_primary: true,
        }
    }

    /// 右侧外接 4K@200%，逻辑宽 1920
    fn secondary_2x() -> MonitorInfo {
        MonitorInfo {
            key: r"\\.\DISPLAY2".into(),
            monitor_rect: Rect::new(1920, 0, 1920 + 3840, 2160),
            work_rect: Rect::new(1920, 0, 1920 + 3840, 2160),
            scale: 2.0,
            is_primary: false,
        }
    }

    /// 1.5× 屏，用于混合缩放测试
    fn third_1_5x() -> MonitorInfo {
        MonitorInfo {
            key: r"\\.\DISPLAY3".into(),
            monitor_rect: Rect::new(-2560, 0, 0, 1440),
            work_rect: Rect::new(-2560, 40, 0, 1440),
            scale: 1.5,
            is_primary: false,
        }
    }

    fn set() -> MonitorSet {
        MonitorSet::new(vec![primary_1x(), secondary_2x(), third_1_5x()])
    }

    #[test]
    fn rect_basics() {
        let r = Rect::from_size(10, 20, 100, 50);
        assert_eq!((r.left, r.top, r.right, r.bottom), (10, 20, 110, 70));
        assert_eq!(r.width(), 100);
        assert_eq!(r.height(), 50);
        assert!(r.contains(10, 20));
        assert!(!r.contains(110, 20));
        assert_eq!(r.center(), (60, 45));
        assert!(r.intersects(&Rect::new(100, 60, 200, 200)));
        assert!(!r.intersects(&Rect::new(110, 70, 200, 200)));
    }

    #[test]
    fn dpi_conversion_is_per_monitor() {
        let hi = secondary_2x();
        assert_eq!(hi.to_physical(48.0), 96.0);
        assert_eq!(hi.to_dip(96.0), 48.0);
        assert_eq!(hi.work_size_dip(), (1920.0, 1080.0));

        let mid = third_1_5x();
        assert_eq!(mid.to_physical(48.0), 72.0);
        let (w, h) = mid.work_size_dip();
        assert!((w - 1706.6667).abs() < 0.01, "{w}");
        assert!((h - 933.3333).abs() < 0.01, "{h}");
    }

    #[test]
    fn monitor_from_point_and_strategy() {
        let s = set();
        assert_eq!(s.from_point(100, 100).unwrap().key, r"\\.\DISPLAY1");
        assert_eq!(s.from_point(3000, 100).unwrap().key, r"\\.\DISPLAY2");
        assert_eq!(s.from_point(-1000, 100).unwrap().key, r"\\.\DISPLAY3");
        // 落在虚拟桌面空隙 → 取最近
        assert!(s.from_point(99999, 99999).is_some());

        assert_eq!(
            s.target_monitor(MonitorStrategy::PrimaryOnly, Some((3000, 100)))
                .unwrap()
                .key,
            r"\\.\DISPLAY1"
        );
        assert_eq!(
            s.target_monitor(MonitorStrategy::FollowMouse, Some((3000, 100)))
                .unwrap()
                .key,
            r"\\.\DISPLAY2"
        );
        assert_eq!(
            s.target_monitor(MonitorStrategy::FollowMouse, None)
                .unwrap()
                .key,
            r"\\.\DISPLAY1"
        );
    }

    #[test]
    fn panel_rect_uses_dip_size_scaled_per_monitor() {
        // 同一份 720x460 DIP 的配置，在 1x 与 2x 屏上物理尺寸不同但逻辑一致
        let mut g = PanelGeometry::default();
        g.monitor_key = Some(r"\\.\DISPLAY1".into());
        let (_, r1) = resolve_panel_rect(&g, &set()).unwrap();
        assert_eq!((r1.width(), r1.height()), (720, 460));

        g.monitor_key = Some(r"\\.\DISPLAY2".into());
        let (_, r2) = resolve_panel_rect(&g, &set()).unwrap();
        assert_eq!((r2.width(), r2.height()), (1440, 920));
        // 位置在第二屏范围内
        assert!(r2.left >= 1920);
    }

    #[test]
    fn missing_monitor_falls_back_to_primary() {
        // PRD §5.1.1：拔掉显示器后自动回落到主屏有效区域
        let mut g = PanelGeometry::default();
        g.monitor_key = Some(r"\\.\DISPLAY_GONE".into());
        let (key, rect) = resolve_panel_rect(&g, &set()).unwrap();
        assert_eq!(key, r"\\.\DISPLAY1");
        let primary = primary_1x();
        assert!(rect.left >= primary.work_rect.left);
        assert!(rect.right <= primary.work_rect.right);
        assert!(rect.bottom <= primary.work_rect.bottom, "不能压到任务栏");
    }

    #[test]
    fn geometry_round_trips_through_ratio() {
        let m = primary_1x();
        let rect = Rect::from_size(300, 200, 720, 460);
        let g = capture_panel_geometry(rect, &m);
        assert_eq!(g.monitor_key.as_deref(), Some(r"\\.\DISPLAY1"));
        assert_eq!((g.width, g.height), (720.0, 460.0));
        let (_, back) = resolve_panel_rect(&g, &MonitorSet::new(vec![m])).unwrap();
        assert_eq!(back, rect);
    }

    #[test]
    fn geometry_round_trips_on_hidpi_monitor() {
        let m = secondary_2x();
        let rect = Rect::from_size(1920 + 400, 300, 1440, 920);
        let g = capture_panel_geometry(rect, &m);
        assert_eq!((g.width, g.height), (720.0, 460.0));
        let (_, back) = resolve_panel_rect(&g, &MonitorSet::new(vec![m])).unwrap();
        assert_eq!(back, rect);
    }

    #[test]
    fn oversized_panel_is_clamped_to_min_and_work_area() {
        let mut g = PanelGeometry::default();
        g.width = 99999.0;
        g.height = 99999.0;
        g.monitor_key = Some(r"\\.\DISPLAY1".into());
        let (_, r) = resolve_panel_rect(&g, &set()).unwrap();
        assert_eq!(r.width(), 1920);
        assert_eq!(r.height(), 1032);

        g.width = 10.0;
        g.height = 10.0;
        let (_, r) = resolve_panel_rect(&g, &set()).unwrap();
        assert_eq!((r.width(), r.height()), (420, 300));
    }

    #[test]
    fn geometry_comparison_ignores_sub_pixel_jitter() {
        let base = PanelGeometry {
            monitor_key: Some(r"\\.\DISPLAY1".into()),
            x_ratio: 0.5,
            y_ratio: 0.4,
            width: 720.0,
            height: 460.0,
        };
        let jittered = PanelGeometry {
            x_ratio: 0.5008,
            width: 720.4,
            ..base.clone()
        };
        assert!(geometry_is_close(&base, &jittered), "1px 级抖动不应算变化");

        let moved = PanelGeometry {
            x_ratio: 0.6,
            ..base.clone()
        };
        assert!(!geometry_is_close(&base, &moved));

        let resized = PanelGeometry {
            width: 800.0,
            ..base.clone()
        };
        assert!(!geometry_is_close(&base, &resized));

        let other_screen = PanelGeometry {
            monitor_key: Some(r"\\.\DISPLAY2".into()),
            ..base.clone()
        };
        assert!(!geometry_is_close(&base, &other_screen), "换屏必须算变化");
    }

    #[test]
    fn remembered_geometry_survives_a_restart_round_trip() {
        // PRD §5.1.1 验收：重启后窗口位置大小 100% 恢复
        let m = secondary_2x();
        let set = MonitorSet::new(vec![primary_1x(), m.clone()]);
        let placed = Rect::from_size(1920 + 640, 320, 1440, 920);
        let remembered = capture_panel_geometry(placed, &m);

        // 模拟"写进 data.json 再读回来"
        let json = serde_json::to_string(&remembered).unwrap();
        let restored: PanelGeometry = serde_json::from_str(&json).unwrap();
        assert!(geometry_is_close(&remembered, &restored));

        let (key, rect) = resolve_panel_rect(&restored, &set).unwrap();
        assert_eq!(key, m.key);
        assert_eq!(rect, placed);
    }

    #[test]
    fn clamp_pulls_offscreen_rect_back() {
        let m = primary_1x();
        let off = Rect::from_size(5000, 5000, 720, 460);
        let c = clamp_to_work_area(off, &m);
        assert_eq!(c, Rect::from_size(1200, 572, 720, 460));
        assert!(c.right <= m.work_rect.right);
        assert!(c.bottom <= m.work_rect.bottom);
    }

    #[test]
    fn dock_edge_detection_uses_monitor_not_work_area() {
        let m = primary_1x();
        // 贴左
        assert_eq!(
            dock_edge_for(Rect::from_size(2, 300, 720, 460), &m, 12.0),
            Some(ScreenEdge::Left)
        );
        // 贴右
        assert_eq!(
            dock_edge_for(Rect::from_size(1920 - 722, 300, 720, 460), &m, 12.0),
            Some(ScreenEdge::Right)
        );
        // 贴上
        assert_eq!(
            dock_edge_for(Rect::from_size(500, 3, 720, 460), &m, 12.0),
            Some(ScreenEdge::Top)
        );
        // 居中不吸附
        assert_eq!(dock_edge_for(Rect::from_size(500, 300, 720, 460), &m, 12.0), None);
        // 下边缘不支持（留给任务栏）
        assert_eq!(
            dock_edge_for(Rect::from_size(500, 1080 - 460, 720, 460), &m, 12.0),
            None
        );
    }

    #[test]
    fn dock_threshold_scales_with_dpi() {
        let hi = secondary_2x();
        // 2x 屏上 12 DIP = 24 物理像素
        assert_eq!(
            dock_edge_for(Rect::from_size(1920 + 20, 300, 1440, 920), &hi, 12.0),
            Some(ScreenEdge::Left)
        );
        assert_eq!(
            dock_edge_for(Rect::from_size(1920 + 30, 300, 1440, 920), &hi, 12.0),
            None
        );
    }

    #[test]
    fn sensor_bar_thickness_is_dpi_aware() {
        // PRD Spike 4：1.5×/2× 双屏，感应条位置与厚度正确
        let panel = Rect::from_size(0, 300, 720, 460);
        let bar = sensor_bar_rect(ScreenEdge::Left, &primary_1x(), 3.0, panel);
        assert_eq!(bar, Rect::new(0, 300, 3, 760));

        let hi = secondary_2x();
        let panel_hi = Rect::from_size(1920, 300, 1440, 920);
        let bar = sensor_bar_rect(ScreenEdge::Right, &hi, 3.0, panel_hi);
        assert_eq!(bar.width(), 6, "2× 屏上 3 DIP = 6 物理像素");
        assert_eq!(bar.right, hi.monitor_rect.right);

        let mid = third_1_5x();
        let panel_mid = Rect::from_size(-2560, 100, 1080, 690);
        let bar = sensor_bar_rect(ScreenEdge::Left, &mid, 3.0, panel_mid);
        assert_eq!(bar.width(), 5, "1.5× 屏上 3 DIP ≈ 5 物理像素");
        assert_eq!(bar.left, mid.monitor_rect.left);
    }

    #[test]
    fn top_sensor_bar_spans_panel_width() {
        let panel = Rect::from_size(400, 0, 720, 460);
        let bar = sensor_bar_rect(ScreenEdge::Top, &primary_1x(), 3.0, panel);
        assert_eq!(bar, Rect::new(400, 0, 1120, 3));
    }

    #[test]
    fn conceal_and_reveal_are_inverse() {
        let m = primary_1x();
        let panel = Rect::from_size(0, 300, 720, 460);
        for edge in [ScreenEdge::Left, ScreenEdge::Right, ScreenEdge::Top] {
            let revealed = revealed_rect(edge, &m, panel);
            let concealed = concealed_rect(edge, &m, revealed, 3.0);
            // 收起后仍保留 3px 在屏内
            match edge {
                ScreenEdge::Left => assert_eq!(concealed.right, m.monitor_rect.left + 3),
                ScreenEdge::Right => assert_eq!(concealed.left, m.monitor_rect.right - 3),
                ScreenEdge::Top => assert_eq!(concealed.bottom, m.monitor_rect.top + 3),
            }
            assert_eq!(concealed.width(), panel.width());
            assert_eq!(concealed.height(), panel.height());
            // 滑出后完全在屏内
            assert!(revealed.left >= m.monitor_rect.left);
            assert!(revealed.right <= m.monitor_rect.right);
        }
    }

    #[test]
    fn cross_monitor_drag_rebinds_sensor_bar() {
        // 跨屏拖动后必须按新屏重建感应条
        let s = set();
        let panel_on_2 = Rect::from_size(1920 + 100, 200, 1440, 920);
        let m = s.from_point(panel_on_2.center().0, panel_on_2.center().1).unwrap();
        assert_eq!(m.key, r"\\.\DISPLAY2");
        let bar = sensor_bar_rect(ScreenEdge::Left, m, 3.0, panel_on_2);
        assert_eq!(bar.left, 1920);
        assert_eq!(bar.width(), 6);
    }
}
