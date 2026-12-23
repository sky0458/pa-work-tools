// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 窗口创建与窗口级效果（PRD §5.1.1、§5.1.7、§5.7.2、§5.7.5）。
//!
//! - 无边框浮层：`WindowKind::PopUp` + 透明背景 + 无标题栏；
//! - 离屏预热：启动时即创建窗口并渲染一次后隐藏（`show: false`），
//!   避免首次呼出明显慢于后续（PRD §5.1.7 是 P0 硬要求）；
//! - 材质 / 圆角 / 防截屏 / 工具窗口样式：拿到原生句柄后交给
//!   [`rolan_platform::BackdropApplier`]，失败自动降级并写日志。

use gpui::{
    App, Bounds, Pixels, Size, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, point, px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rolan_core::geometry::{MonitorSet, Rect, resolve_panel_rect};
use rolan_core::model::{BackdropMaterial, PanelGeometry, Settings};
use rolan_platform::BackdropApplier;

/// 面板窗口的创建参数。
///
/// `geometry` 来自持久化设置（显示器 + 相对工作区比例 + DIP 尺寸）；
/// `monitors` 为当前枚举到的显示器集合，缺失时回落到主屏（PRD §5.1.1）。
pub fn panel_window_options(
    settings: &Settings,
    monitors: &MonitorSet,
    cx: &mut App,
) -> WindowOptions {
    let bounds = panel_bounds(&settings.panel, monitors, cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // 无系统标题栏 / 无 traffic lights（红黄绿）。
        // GPUI 在 titlebar=None 时用 FullSizeContentView + 隐藏标题，
        // 且不带 Closable/Miniaturizable mask，按钮不会出现。
        // 窗口仍可拖：面板顶栏是自绘拖动区。
        titlebar: None,
        // 离屏预热：先不激活、不显示，渲染一次后由组合根决定何时显示
        focus: false,
        show: false,
        // 浮层窗口，位于普通窗口之上（PRD §5.3.5 全屏覆盖策略）
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: true,
        is_minimizable: false,
        display_id: None,
        // 半透明背景，真正的材质由 DWM 或自绘兜底提供
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("io.github.sky0458.pa-work-tools".into()),
        window_min_size: Some(min_size()),
        window_decorations: None,
        ..Default::default()
    }
}

/// 面板最小尺寸（DIP）。
pub fn min_size() -> Size<Pixels> {
    let (w, h) = rolan_core::model::tokens::PANEL_MIN;
    size(px(w), px(h))
}

/// One rendered launcher per GPUI UI thread. Keep the actual drawn
/// rectangles in client pixels so WM_NCHITTEST can stay synchronous, without
/// re-entering GPUI, reading the mouse globally, or allocating on pointer moves.
#[derive(Default)]
struct CaptionLayout {
    hwnd: u64,
    header: Option<Rect>,
    controls: Vec<Rect>,
}
thread_local! {
    static CAPTION: std::cell::RefCell<CaptionLayout> = const {
        std::cell::RefCell::new(CaptionLayout { hwnd: 0, header: None, controls: Vec::new() })
    };
}
impl CaptionLayout {
    fn hits(&self, hwnd: u64, x: i32, y: i32) -> bool {
        self.hwnd == hwnd && self.header.is_some_and(|header| header.contains(x, y)) &&
            !self.controls.iter().any(|control| control.contains(x, y))
    }
}
fn caption_pixels(bounds: Bounds<Pixels>, scale: f32) -> Rect {
    let to_px = |v: Pixels| f32::from(v) * scale;
    // Round exclusion edges outwards so a fractional DPI never steals the
    // outermost usable pixel from a button or the search field.
    Rect::new(
        to_px(bounds.origin.x).floor() as i32,
        to_px(bounds.origin.y).floor() as i32,
        to_px(bounds.origin.x + bounds.size.width).ceil() as i32,
        to_px(bounds.origin.y + bounds.size.height).ceil() as i32,
    )
}
pub(crate) fn paint_caption(hwnd: u64, bounds: Bounds<Pixels>, scale: f32, header: bool) {
    CAPTION.with_borrow_mut(|layout| {
        let valid = bounds.size.width > px(0.) && bounds.size.height > px(0.);
        if header {
            layout.hwnd = hwnd;
            layout.header = valid.then(|| caption_pixels(bounds, scale));
            layout.controls.clear();
        } else if layout.hwnd == hwnd && valid {
            let control = caption_pixels(bounds, scale);
            if layout.header.is_some_and(|header| header.intersects(&control)) {
                layout.controls.push(control);
            }
        }
    });
}

#[doc(hidden)]
pub fn caption_hit(hwnd: u64, x: i32, y: i32) -> bool {
    CAPTION.try_with(|layout| layout.borrow().hits(hwnd, x, y)).unwrap_or(false)
}

#[doc(hidden)]
pub fn clear_caption(hwnd: u64) {
    let _ = CAPTION.try_with(|layout| {
        let mut layout = layout.borrow_mut();
        if layout.hwnd == hwnd { layout.header = None; layout.controls.clear(); }
    });
}

// Win32 capture and GPUI dispatch are synchronous on the owner thread.
// A tile down owns one epoch; neither a Move nor a late Up can create one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReorderPress {
    hwnd: u64,
    epoch: u64,
}

#[derive(Clone, Copy, Default)]
struct ReorderInput {
    watch: Option<u64>,
    next_epoch: u64,
    press: Option<ReorderPress>,
    dropping: Option<ReorderPress>,
    capture_is_ours: bool,
    interrupted: bool,
}

impl ReorderInput {
    fn begin(&mut self, hwnd: u64) -> Option<ReorderPress> {
        if self.watch != Some(hwnd) || self.interrupted || self.press.is_some() {
            return None;
        }
        self.next_epoch = self.next_epoch.wrapping_add(1);
        let press = ReorderPress { hwnd, epoch: self.next_epoch };
        self.press = Some(press);
        self.capture_is_ours = true;
        Some(press)
    }

    fn valid(&self, press: ReorderPress) -> bool {
        self.watch == Some(press.hwnd) && self.press == Some(press) && !self.interrupted
    }

    fn interrupt(&mut self, hwnd: u64) -> bool {
        if self.watch != Some(hwnd) || self.interrupted {
            return false;
        }
        self.interrupted = true;
        true
    }

    fn new_left_down(&mut self, hwnd: u64) -> bool {
        if !self.press.is_some_and(|press| press.hwnd == hwnd) { return false; }
        // If an unexpected subsequent Down arrives, GPUI will SetCapture
        // again for it. Do not release that new capture while retiring the old one.
        self.capture_is_ours = false;
        self.interrupt(hwnd)
    }

    fn start_drop(&mut self, hwnd: u64, owns_capture: bool) -> Option<ReorderPress> {
        let press = self.press.filter(|p| p.hwnd == hwnd && self.valid(*p))?;
        if !owns_capture || !self.capture_is_ours || self.dropping.is_some() { return None; }
        self.dropping = Some(press);
        Some(press)
    }

    fn capture_changed(&mut self, hwnd: u64, new_owner: u64) -> bool {
        if self.watch != Some(hwnd) || self.press.is_none() {
            return false;
        }
        self.capture_is_ours = false;
        // Current GPUI releases capture *before* forwarding the client Up.
        // Only the null-target notification inside that exact owner's Up
        // scope is expected. Transfer to any HWND is always interruption.
        if new_owner == 0 && self.dropping == self.press && !self.interrupted {
            return false;
        }
        self.interrupt(hwnd)
    }

    fn finish_drop(&mut self, press: ReorderPress) -> bool {
        if self.dropping != Some(press) { return false; }
        self.dropping = None;
        // A mouse-up outside the rendered grid (or consumed by a different
        // view) never reaches the commit path. Retire it on the UI wake.
        self.press == Some(press) && self.interrupt(press.hwnd)
    }

    fn retire(&mut self, hwnd: u64, press: Option<ReorderPress>) -> bool {
        if self.watch != Some(hwnd) { return false; }
        let release = press.is_some() && self.press == press && self.capture_is_ours;
        *self = Self { next_epoch: self.next_epoch, ..Self::default() };
        release
    }
}

thread_local! {
    static REORDER: std::cell::Cell<ReorderInput> = const {
        std::cell::Cell::new(ReorderInput {
            watch: None, next_epoch: 0, press: None, dropping: None,
            capture_is_ours: false, interrupted: false,
        })
    };
}

fn edit_reorder<R>(edit: impl FnOnce(&mut ReorderInput) -> R) -> R {
    REORDER.with(|slot| {
        let mut state = slot.get();
        let result = edit(&mut state);
        slot.set(state);
        result
    })
}

pub(crate) fn watch_reorder(hwnd: u64) {
    edit_reorder(|state| {
        if state.watch != Some(hwnd) {
            *state = ReorderInput { watch: Some(hwnd), next_epoch: state.next_epoch, ..Default::default() };
        }
    });
}

pub(crate) fn begin_reorder_press(hwnd: u64) -> Option<ReorderPress> {
    if !rolan_platform_windows::window_control::launcher_owns_capture(hwnd) { return None; }
    edit_reorder(|state| state.begin(hwnd))
}

pub(crate) fn reorder_press_live(press: ReorderPress) -> bool {
    REORDER.get().valid(press)
}

pub(crate) fn may_drop(press: ReorderPress) -> bool {
    let state = REORDER.get();
    state.valid(press) && state.dropping == Some(press)
}

pub(crate) fn retire_reorder(hwnd: u64, press: Option<ReorderPress>) -> bool {
    edit_reorder(|state| state.retire(hwnd, press))
}

#[doc(hidden)]
pub fn interrupt_reorder(raw: u64) -> bool {
    let changed = REORDER.try_with(|_| edit_reorder(|state| state.interrupt(raw))).unwrap_or(false);
    if changed { rolan_platform_windows::wake(); }
    changed
}

#[doc(hidden)]
pub fn launcher_left_down(raw: u64) {
    if edit_reorder(|state| state.new_left_down(raw)) { rolan_platform_windows::wake(); }
}

#[doc(hidden)]
pub fn reorder_capture_changed(raw: u64, new_owner: u64) -> bool {
    let changed = REORDER.try_with(|_| edit_reorder(|state| state.capture_changed(raw, new_owner))).unwrap_or(false);
    if changed { rolan_platform_windows::wake(); }
    changed
}

#[doc(hidden)]
pub fn dispatch_launcher_left_up<T>(raw: u64, route: impl FnOnce() -> T) -> T {
    let owns_capture = rolan_platform_windows::window_control::launcher_owns_capture(raw);
    let dropping = edit_reorder(|state| state.start_drop(raw, owns_capture));
    if !owns_capture && REORDER.get().press.is_some_and(|press| press.hwnd == raw) {
        reorder_capture_changed(raw, 0);
    }
    let result = route();
    if dropping.is_some_and(|press| edit_reorder(|state| state.finish_drop(press))) {
        rolan_platform_windows::wake();
    }
    result
}

pub(crate) fn interrupted(hwnd: Option<u64>) -> bool {
    let state = REORDER.get();
    hwnd.is_some() && state.watch == hwnd && state.interrupted
}

/// 由持久化几何推导窗口 bounds。
///
/// 有显示器信息时用 `rolan_core::geometry` 的比例换算（DPI 正确），
/// 没有时退回 GPUI 的居中逻辑。
pub fn panel_bounds(
    geometry: &PanelGeometry,
    monitors: &MonitorSet,
    cx: &mut App,
) -> Bounds<Pixels> {
    if let Some((_, rect)) = resolve_panel_rect(geometry, monitors) {
        let monitor = geometry
            .monitor_key
            .as_deref()
            .and_then(|k| monitors.by_key(k))
            .or_else(|| monitors.primary());
        let scale = monitor.map(|m| m.scale).unwrap_or(1.0).max(0.1);
        return Bounds {
            origin: point(px(rect.left as f32 / scale), px(rect.top as f32 / scale)),
            size: size(
                px(rect.width() as f32 / scale),
                px(rect.height() as f32 / scale),
            ),
        };
    }
    Bounds::centered(None, size(px(geometry.width), px(geometry.height)), cx)
}

/// 取窗口的原生句柄（Windows 为 HWND 的整数形式）。
///
/// 注意 `Window` 自身也有一个 `window_handle()`（返回 GPUI 的 `AnyWindowHandle`），
/// 因此这里必须显式走 `raw_window_handle` 的 trait 方法。
pub fn native_handle(window: &Window) -> Option<u64> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(isize::from(win32.hwnd) as u64),
        RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view.as_ptr() as u64),
        RawWindowHandle::Xlib(xlib) => Some(u64::from(xlib.window)),
        RawWindowHandle::Wayland(wayland) => Some(wayland.surface.as_ptr() as u64),
        _ => None,
    }
}

/// 应用窗口级效果的结果，便于设置页与日志展示实际生效档位。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowEffects {
    pub material: BackdropMaterial,
    pub material_degraded: bool,
    pub rounded_corners: bool,
    pub excluded_from_capture: bool,
    pub tool_window: bool,
}

/// 给窗口套上材质、圆角、防截屏与工具窗口样式。
///
/// 任何一项失败都只降级 + 写日志，不影响面板可用（PRD §5.7.2、§5.6.2）。
pub fn prepare_window(
    window: &Window,
    settings: &Settings,
    backdrop: &dyn BackdropApplier,
) -> WindowEffects {
    let Some(handle) = native_handle(window) else {
        tracing::warn!("拿不到原生窗口句柄，窗口效果全部跳过，使用纯色兜底");
        return WindowEffects {
            material: BackdropMaterial::SolidTranslucent,
            material_degraded: settings.appearance.material != BackdropMaterial::SolidTranslucent,
            rounded_corners: false,
            excluded_from_capture: false,
            tool_window: false,
        };
    };

    let outcome = backdrop.apply_material(handle, settings.appearance.material);
    if let Some(reason) = outcome.degraded_reason.as_deref() {
        tracing::info!(
            requested = ?outcome.requested,
            applied = ?outcome.applied,
            reason,
            "窗口材质降级"
        );
    }

    let rounded = backdrop.apply_rounded_corners(handle, true);
    let excluded = backdrop
        .set_exclude_from_capture(handle, settings.general.exclude_from_capture);
    // 不出现在 Alt+Tab / 任务栏
    let tool_window = backdrop.set_tool_window(handle, true);

    WindowEffects {
        material: outcome.applied,
        material_degraded: outcome.is_degraded(),
        rounded_corners: rounded,
        excluded_from_capture: excluded,
        tool_window,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_core::geometry::{MonitorInfo, Rect};
    use rolan_platform::{Capabilities, NoopBackdropApplier};

    fn monitors() -> MonitorSet {
        MonitorSet::new(vec![MonitorInfo {
            key: r"\\.\DISPLAY1".into(),
            monitor_rect: Rect::new(0, 0, 3840, 2160),
            work_rect: Rect::new(0, 0, 3840, 2064),
            scale: 2.0,
            is_primary: true,
        }])
    }

    #[test]
    fn bounds_are_converted_back_to_logical_pixels() {
        // 2× 屏：720×460 DIP 的面板在物理像素上是 1440×920，
        // 但 GPUI 的 Bounds 用逻辑像素，所以必须换算回 720×460。
        let mut geometry = PanelGeometry::default();
        geometry.monitor_key = Some(r"\\.\DISPLAY1".into());
        let set = monitors();
        let (_, rect) = resolve_panel_rect(&geometry, &set).unwrap();
        assert_eq!((rect.width(), rect.height()), (1440, 920));

        let scale = set.primary().unwrap().scale;
        assert_eq!(rect.width() as f32 / scale, 720.0);
        assert_eq!(rect.height() as f32 / scale, 460.0);
    }

    #[test]
    fn caption_keeps_interactive_pixels_at_fractional_dpi() {
        let header = Bounds { origin: point(px(1.), px(1.)), size: size(px(420.), px(44.)) };
        let search = Bounds { origin: point(px(221.), px(8.)), size: size(px(112.), px(28.)) };
        let b = header;
        for scale in [1.0, 1.25, 1.5, 2.0] {
            paint_caption(10, b, scale, true);
            paint_caption(10, search, scale, false);
            let client = caption_pixels(search, scale);
            assert!(!caption_hit(10, client.left, client.top));
            assert!(!caption_hit(10, client.right-1, client.bottom-1));
            assert!(caption_hit(10, client.left-1, client.top));
            assert!(!caption_hit(11, client.left-1, client.top));
            assert!(!caption_hit(10, client.left-1, caption_pixels(b, scale).bottom));
            clear_caption(10);
            assert!(!caption_hit(10, client.left-1, client.top));
        }
    }

    fn watch(hwnd: u64) -> ReorderInput {
        ReorderInput { watch: Some(hwnd), ..Default::default() }
    }

    #[test]
    fn alt_up_and_capture_loss_permanently_fence_the_current_press() {
        for signal in [ReorderInput::interrupt as fn(&mut ReorderInput, u64) -> bool, |s, h| s.capture_changed(h, 0)] {
            let mut state = watch(11);
            let old = state.begin(11).unwrap();
            assert!(!signal(&mut state, 12));
            assert!(state.valid(old));
            assert!(signal(&mut state, 11));
            assert!(!state.valid(old));
            assert!(state.start_drop(11, true).is_none());
            assert!(state.begin(11).is_none());
            state.retire(11, Some(old));
            state.watch = Some(11);
            let fresh = state.begin(11).unwrap();
            assert_ne!(old, fresh);
            assert!(state.valid(fresh));
            assert!(!state.finish_drop(old));
        }
    }

    #[test]
    fn normal_up_releases_first_without_cancel_but_foreign_transfer_is_not_normal() {
        let mut state = watch(11);
        let press = state.begin(11).unwrap();
        assert!(state.start_drop(11, false).is_none());
        assert_eq!(state.start_drop(11, true), Some(press));
        assert!(!state.capture_changed(11, 0));
        assert!(state.valid(press));
        assert_eq!(state.dropping, Some(press));
        assert!(!state.retire(11, Some(press)), "normal Up already released capture");
        assert!(!state.finish_drop(press), "completed Up cannot cancel a later state");

        state.watch = Some(11);
        let press = state.begin(11).unwrap();
        assert_eq!(state.start_drop(11, true), Some(press));
        assert!(state.capture_changed(11, 12));
        assert!(!state.valid(press));
        assert!(!state.retire(11, Some(press)), "must not release replacement capture");
    }

    #[test]
    fn unhandled_mouse_up_cannot_leave_a_reorder_frozen() {
        let mut state = watch(11);
        let press = state.begin(11).unwrap();
        assert_eq!(state.start_drop(11, true), Some(press));
        assert!(!state.capture_changed(11, 0));
        assert!(state.finish_drop(press));
        assert!(!state.valid(press));
    }

    #[test]
    fn min_size_matches_design_tokens() {
        let s = min_size();
        assert_eq!(s.width, px(420.0));
        assert_eq!(s.height, px(300.0));
    }

    #[test]
    fn noop_backdrop_reports_full_degradation() {
        // 回退平台上材质、圆角、防截屏都不可用，但不能崩
        let mut settings = Settings::default();
        settings.appearance.material = BackdropMaterial::Mica;
        let applier = NoopBackdropApplier;
        let outcome = applier.apply_material(1, settings.appearance.material);
        assert!(outcome.is_degraded());
        assert_eq!(outcome.applied, BackdropMaterial::SolidTranslucent);
        assert!(!applier.apply_rounded_corners(1, true));
        assert!(!applier.set_exclude_from_capture(1, true));
    }

    #[test]
    fn capabilities_drive_material_resolution() {
        // UI and actual platform policy must agree: no undocumented legacy
        // material even when an old profile explicitly requested that style.
        for build in [17763,19045,22000,22620,22621,22631] {
            let caps=Capabilities::from_windows_version(rolan_platform::OsVersion::new(10,0,build));
            assert!(caps.meets_minimum_os());
            assert!(!caps.supports_legacy_acrylic && !caps.supports_legacy_mica);
            for requested in [BackdropMaterial::Acrylic,BackdropMaterial::Mica]{
                let actual=if build>=22621{requested}else{BackdropMaterial::SolidTranslucent};
                assert_eq!(caps.resolve_material(requested),actual,"build={build} {requested:?}");
            }
            assert_eq!(caps.resolve_material(BackdropMaterial::SolidTranslucent),BackdropMaterial::SolidTranslucent);
            assert_eq!(caps.resolve_material(BackdropMaterial::LegacyAcrylic),BackdropMaterial::SolidTranslucent);
        }
    }
}
