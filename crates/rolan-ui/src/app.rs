// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 面板根视图：持有全部状态，并把核心逻辑接到 GPUI 的事件上。
//!
//! 设计原则：**逻辑在 `rolan-core`，平台在 `rolan-platform`，这里只做编排与绘制**。
//! 因此本文件里几乎所有分支都能在 `rolan-core` / `rolan-platform` 的单测里被覆盖到。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Window, div, prelude::*, px,
};
use rolan_core::edgedock::{DockAction, EdgeDockController};
use rolan_core::geometry::{MonitorSet, Rect};
use rolan_core::model::{
    Id, ItemKind, NamePosition, Settings, SettingsTab, SystemAction, TerminalKind,
    tokens,
};
use rolan_core::reorder::{
    self, GridMetrics, multi_select_held, reorder_modifier_held,
};
use rolan_core::search::{HitSource, QueryMode, SearchHit};
use rolan_core::session::{PanelMode, PanelSession};
use rolan_core::store::{AppStore, StoreEvent};
use rolan_platform::icon::IconRequest;
use rolan_platform::{
    HotkeyBinding, InstalledApp, LaunchRequest, PlatformServices,
};

use crate::editor::{AppImportState, EditorField, ItemEditorState, hotkey_from_keystroke};
use crate::icons;
use crate::theme::UiTheme;

// 纯逻辑放在 core 里，这样它们的单测能在任意平台执行
pub use rolan_core::session::{MenuCommand, OnboardingStep};

/// 当前展示哪一屏（PRD §8.1 界面清单）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    Panel,
    Settings,
    /// 首次引导 3 步（PRD §5.11.1）
    Onboarding(OnboardingStep),
    /// 项目编辑器（PRD §5.1.3d / §5.2.4）
    ItemEditor,
    /// 勾选导入已安装应用（PRD §5.2.2c）
    AppImport,
}

/// 浮层对话框（不替换主 screen，叠在上面）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Overlay {
    /// 移动到分组（PRD §5.1.3d）
    MoveToGroup { item_id: Id },
    /// 分组 emoji 选择器（PRD §5.1.2）
    EmojiPicker { group_id: Id },
    /// 快照恢复列表（PRD §5.8.2）
    SnapshotRestore,
    /// 单项热键集中管理（PRD §5.5.3）
    HotkeyManager,
}

/// 右键菜单状态（PRD §5.1.3d）。
#[derive(Debug, Clone)]
pub struct ContextMenu {
    pub item_id: Id,
    /// Stable IDs as of the right press, not whatever later occupies the slot.
    remove: Vec<Id>,
    /// 菜单左上角（窗口坐标）
    pub position: Point<Pixels>,
}

/// 网格里要画的一格。
#[derive(Debug, Clone)]
pub struct CellView {
    pub item_id: Id,
    pub name: String,
    pub subtitle: String,
    pub kind: ItemKind,
    pub broken: bool,
    /// 内置图标名（真实图标未取到时用它兜底）
    pub icon: &'static str,
    /// 磁盘上的真实图标 PNG（macOS NSWorkspace / Windows Shell 缓存）
    pub icon_file: Option<PathBuf>,
    /// 单项热键显示文案（右下角键帽）
    pub hotkey_label: Option<String>,
    /// 搜索结果来自“已安装应用”而非面板
    pub from_installed: bool,
    /// 网址项目的 favicon 候选地址，按 PRD §5.2.3 顺序（设置里可关闭联网）
    pub favicons: Vec<String>,
}

/// 当前宿主是否 macOS（决定 ⌘ / Alt 策略）。
pub fn is_mac_host() -> bool {
    cfg!(target_os = "macos")
}

/// 单元格视觉状态（纯数据，便于单测）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellStyleFlags {
    pub hovered: bool,
    pub selected: bool,
    pub focused: bool,
    pub broken: bool,
    pub reorder_mode: bool,
    pub dragging: bool,
}

impl CellStyleFlags {
    pub fn opacity(self) -> f32 {
        if self.broken {
            0.4
        } else {
            1.0
        }
    }

    pub fn show_selection_ring(self) -> bool {
        self.selected
    }

    pub fn show_focus_ring(self) -> bool {
        self.focused && !self.selected
    }

    pub fn show_hover_fill(self) -> bool {
        self.hovered && !self.selected
    }

    pub fn show_dashed_reorder(self) -> bool {
        self.reorder_mode && !self.dragging
    }
}

/// 短暂提示（异常兜底：写日志 + 提示，不弹崩溃框，PRD §6）。
#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub at: Instant,
    pub is_error: bool,
}

impl Toast {
    pub const TTL: Duration = Duration::from_secs(3);

    pub fn deadline(&self) -> Option<Instant> {
        (!self.is_error).then(|| self.at + Self::TTL)
    }

    fn due(&self, armed: Instant, now: Instant) -> bool {
        self.deadline() == Some(armed) && now >= armed
    }
}

/// 面板根视图。
pub struct RolanApp {
    pub jobs: crate::jobs::Jobs,
    pub store: AppStore,
    pub session: PanelSession,
    pub services: PlatformServices,
    pub theme: UiTheme,
    pub screen: Screen,
    pub context_menu: Option<ContextMenu>,
    pub toast: Option<Toast>,
    toast_timer: Option<(Instant, gpui::Task<()>)>,
    #[doc(hidden)]
    pub package_controls: Option<crate::render::PackageControls>,
    pub monitors: MonitorSet,
    /// 系统深浅色（由平台层探测，`WM_SETTINGCHANGE` 时刷新）
    pub system_is_dark: bool,
    /// 已安装应用索引（PRD §5.4.3）
    pub installed_apps: Vec<InstalledApp>,
    /// 排序修饰键是否按住（mac=⌘ / win=Alt，PRD §5.1.3b）
    pub reorder_mod_held: bool,
    // GPUI may synthesize Click after Up or after Alt has already been
    // released. The press, not the current modifier, owns that click.
    reorder_press: bool,
    pub(crate) search_line: crate::textline::LineSlot,
    pub(crate) search_gesture: crate::textline::SelectionDrag,
    blur_hold: crate::blur_hold::BlurHold,
    /// 面板窗口的原生句柄（Windows 为 HWND），由组合根在窗口创建后写入
    pub native_window: Option<u64>,
    /// 与设置联动的 favicon 联网开关（组合根注入；关掉后 HTTP 客户端直接拒绝请求）
    pub favicon_switch: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// 第几次呼出。用作动画元素 id，让每次呼出都重播一遍入场动效（PRD §5.3.6）
    pub summon_epoch: usize,
    /// 贴边吸附状态机（PRD §5.3.2）
    pub dock: EdgeDockController,
    /// 最近一次读到的鼠标物理坐标（贴边命中判定用；由轮询写入）
    pub cursor_position: Option<(i32, i32)>,
    /// 网格垂直滚动偏移（DIP）
    pub scroll_top: f32,
    /// 分组标签横向滚动偏移（DIP）
    pub tab_scroll: f32,
    pub(crate) tab_strip:gpui::ScrollHandle,
    pub(crate) last_tab:Option<Id>,
    /// 项目编辑草稿
    pub item_editor: Option<ItemEditorState>,
    pub(crate) edit_fields:Vec<(EditorField,gpui::Entity<crate::field::Field>)>,
    pub(crate) filter_field:Option<gpui::Entity<crate::field::Field>>,
    /// 勾选导入状态
    pub app_import: Option<AppImportState>,
    /// 浮层
    pub overlay: Option<Overlay>,
    /// 设置页当前分类
    pub settings_tab: SettingsTab,
    /// 设置页下拉浮层（主题等）
    pub settings_dropdown: Option<&'static str>,
    focus: FocusHandle,
    pub(crate) hotkey_focus: FocusHandle,
    shortcuts_suspended: bool,
    pub(crate) recording_item: bool,
    pub hotkey_host: Option<std::sync::Arc<dyn Fn(bool) -> anyhow::Result<()> + Send + Sync>>,
    /// 网格容器的窗口坐标，由 canvas 在 prepaint 阶段写入
    grid_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// 组签窗口坐标（拖到组签移组）
    tab_bounds: Rc<RefCell<Vec<(Id, Bounds<Pixels>)>>>,
    /// Last measured viewport of the shared launcher grid (logical pixels).
    grid_available_width: Option<f32>,
    /// 最近一次网格视口高度
    pub grid_viewport_h: f32,
    /// 拖拽时悬停的目标分组（组签高亮）
    pub drag_hover_group: Option<Id>,
    /// 图标文件路径备忘录（cache_key → path）
    pub(crate) icon_file_memo: HashMap<String,Option<PathBuf>>,
    pub(crate) grid_icon_revision: u64,
}

impl RolanApp {
    /// 装配根视图。
    pub fn new(store: AppStore, services: PlatformServices, cx: &mut Context<Self>) -> Self {
        let system_is_dark = services.backdrop.system_is_dark();
        let theme = UiTheme::resolve(&store.settings().appearance, system_is_dark);
        // PRD §5.11.1：首次运行走 3 步引导
        let screen = if store.settings().onboarding_done {
            Screen::Panel
        } else {
            Screen::Onboarding(OnboardingStep::Summon)
        };
        let mut app = RolanApp {
            jobs:crate::jobs::Jobs::new(store.paths().cloned().expect("persistent launcher"),store.database().last_write_at),
            store,
            session: PanelSession::default(),
            services,
            theme,
            screen,
            context_menu: None,
            toast: None,
            toast_timer: None,
            package_controls: None,
            monitors: MonitorSet::default(),
            system_is_dark,
            installed_apps: Vec::new(),
            reorder_mod_held: false,
            reorder_press: false,
            search_line: Default::default(),
            search_gesture: Default::default(),
            blur_hold:crate::blur_hold::BlurHold::Off,
            native_window: None,
            favicon_switch: None,
            summon_epoch: 0,
            dock: EdgeDockController::default(),
            cursor_position: None,
            scroll_top: 0.0,
            tab_scroll: 0.0,
            tab_strip:gpui::ScrollHandle::new(),last_tab:None,
            item_editor: None,
            edit_fields:Vec::new(),filter_field:None,
            app_import: None,
            overlay: None,
            settings_tab: SettingsTab::General,
            settings_dropdown: None,
            focus: cx.focus_handle(),
            hotkey_focus:cx.focus_handle(),
            shortcuts_suspended:false,recording_item:false,hotkey_host:None,
            grid_bounds: Rc::new(Cell::new(None)),
            tab_bounds: Rc::new(RefCell::new(Vec::new())),
            grid_available_width: None,
            grid_viewport_h: 400.0,
            drag_hover_group: None,
            icon_file_memo: HashMap::new(),
            grid_icon_revision: 0,
        };
        // 面板初始为隐藏：窗口先离屏渲染一次（PRD §5.1.7），
        // 由组合根决定是立刻呼出还是保持隐藏（`--autostart`）。
        app.refresh_theme();app.register_hotkeys();
        app
    }

    // ---------------- 主题 / 设置 ----------------

    /// 重新解析主题（设置变更或系统深浅色变化后调用）。
    pub fn refresh_theme(&mut self) {
        self.theme = UiTheme::resolve(&self.store.settings().appearance, self.system_is_dark);
        if self.store.settings().appearance.accent_override.is_none(){
            if let Some(accent)=self.services.backdrop.system_accent_color(){self.theme.palette.accent=accent;}
        }
    }

    /// 是否应该播放动效（PRD §5.3.6：遵循系统"动画效果"开关）。
    pub fn animations_enabled(&self) -> bool {
        self.jobs.glass && self.store.settings().appearance.respect_system_animation
            && self.services.capabilities.animations_enabled
    }

    /// 记住窗口位置与大小（PRD §5.1.1：以"所在显示器 + 相对工作区比例"存储）。
    ///
    /// 由轮询在检测到几何变化时调用，走 [`AppStore`] 的防抖写入，
    /// 因此拖动/缩放过程中不会反复落盘。
    pub fn remember_geometry(&mut self, logical: Rect) -> bool {
        // 贴边收起/滑出时的位置是临时的，不能覆盖用户记住的几何
        if self.dock.is_docked() {
            return false;
        }
        let Some(monitor) = self.monitor_containing(logical) else {
            return false;
        };
        // GPUI 给的是逻辑像素，先换算成物理像素再走 core 的比例算法
        let physical = Rect::from_size(
            (logical.left as f32 * monitor.scale).round() as i32,
            (logical.top as f32 * monitor.scale).round() as i32,
            (logical.width() as f32 * monitor.scale).round() as i32,
            (logical.height() as f32 * monitor.scale).round() as i32,
        );
        self.remember_on(physical,monitor)
    }

    /// Coordinates from a PMv2 HWND are already physical. Never rescale the
    /// entire virtual desktop by the scale of the monitor under the pointer.
    pub fn remember_physical(&mut self,physical:Rect)->bool{
        if self.dock.is_docked() || physical.width()<=0 || physical.height()<=0{return false;}
        let (x,y)=physical.center();
        let Some(monitor)=self.monitors.from_point(x,y).cloned() else{return false;};
        self.remember_on(physical,monitor)
    }

    fn remember_on(&mut self,physical:Rect,monitor:rolan_core::geometry::MonitorInfo)->bool{
        let next = rolan_core::geometry::capture_panel_geometry(physical, &monitor);
        if rolan_core::geometry::geometry_is_close(&next, &self.store.settings().panel) {
            // 即便几何未变到持久化阈值，拖到边缘仍可能需要吸附
            self.try_auto_dock(physical, &monitor);
            return false;
        }
        self.update_settings(|s| s.panel = next);
        // PRD §5.3.2：把面板拖到边缘自动吸附（状态机已在，此前仅设置页开关）
        self.try_auto_dock(physical, &monitor);
        true
    }

    /// 拖动结束后若贴边足够近则自动吸附。
    fn try_auto_dock(&mut self, physical: Rect, monitor: &rolan_core::geometry::MonitorInfo) {
        let settings = &self.store.settings().summon.edge_dock;
        if !settings.enabled || self.dock.is_docked() {
            return;
        }
        if self.session.mode() == PanelMode::Reorder || self.session.is_reordering() {
            return;
        }
        // 阈值用感应条厚度的若干倍，避免必须贴到 1px 才触发
        let threshold = settings.sensor_thickness.max(3.0) * 4.0;
        if let Some(edge) = rolan_core::geometry::dock_edge_for(physical, monitor, threshold) {
            self.dock_to_edge(edge, physical);
        }
    }

    /// 逻辑矩形中心落在哪块屏幕上。
    ///
    /// GPUI 给的是逻辑像素，而每块屏幕的缩放不同，所以不能用某一块屏的缩放
    /// 去换算全部坐标（混合 DPI 下会选错屏）。这里逐屏用**该屏自己的缩放**
    /// 换算一次并检查命中，全都不命中时才回落到"按主屏缩放取最近屏"。
    fn monitor_containing(&self, logical: Rect) -> Option<rolan_core::geometry::MonitorInfo> {
        if self.monitors.monitors.is_empty() {
            return None;
        }
        let logical_center = (
            logical.left + logical.width() / 2,
            logical.top + logical.height() / 2,
        );
        for monitor in &self.monitors.monitors {
            let scale = monitor.scale.max(0.1);
            let px = (logical_center.0 as f32 * scale).round() as i32;
            let py = (logical_center.1 as f32 * scale).round() as i32;
            if monitor.monitor_rect.contains(px, py) {
                return Some(monitor.clone());
            }
        }
        let scale = self.monitors.primary().map(|m| m.scale).unwrap_or(1.0);
        let px = (logical_center.0 as f32 * scale).round() as i32;
        let py = (logical_center.1 as f32 * scale).round() as i32;
        self.monitors.from_point(px, py).cloned()
    }

    /// 全屏场景策略（PRD §5.3.5）：`DoNotDisturb` 时前台是全屏窗口就不呼出。
    ///
    /// 判定逻辑在 [`rolan_core::session::should_suppress_summon`]（有单测），
    /// 这里只负责把平台探测结果喂进去。
    pub fn should_suppress_for_fullscreen(&self) -> bool {
        let strategy = self.store.settings().summon.fullscreen_strategy;
        if strategy != rolan_core::model::FullscreenStrategy::DoNotDisturb {
            // 默认策略下连探测都不必做，省掉一次 Win32 调用
            return false;
        }
        rolan_core::session::should_suppress_summon(
            strategy,
            self.services.window.foreground_is_fullscreen(),
        )
    }

    /// 重新枚举显示器（插拔外接屏后调用，PRD §5.3.4 验收）。    ///
    /// 显示器集合变化时，贴边感应条必须按新屏幕重建（PRD §5.3.2）。
    pub fn refresh_monitors(&mut self) -> bool {
        let next = self.services.window.monitors();
        if next.monitors.is_empty() || next == self.monitors {
            return false;
        }
        self.monitors = next;
        if !self.dock.is_docked() {
            return true;
        }
        let Some(monitor) = self.current_monitor().cloned() else {
            return true;
        };
        // 用吸附时记下的完整矩形在新屏幕上重建
        if let Some(panel) = self.dock.revealed_rect(&monitor) {
            if let Some(action) = self.dock.rebind(&monitor, panel) {
                if self.is_pinned() && self.session.is_visible() {
                    self.reveal_docked_panel(&monitor);
                } else {
                    self.apply_dock_action(action);
                }
            }
        }
        true
    }

    /// 系统深浅色变化（PRD §5.7.1）。
    pub fn set_system_dark(&mut self, dark: bool) -> bool {
        if self.system_is_dark == dark {
            return false;
        }
        self.system_is_dark = dark;
        self.refresh_theme();
        true
    }

    /// 改设置并同步副作用（主题、热键、自启）。
    pub fn update_settings<F>(&mut self, edit: F)
    where
        F: FnOnce(&mut Settings),
    {
        let before = self.store.settings().clone();
        if !self.store.update_settings(edit) {
            return;
        }
        let after = self.store.settings().clone();
        if after.general.layout_locked && !before.general.layout_locked {
            self.end_layout_gesture();
        }
        if after.appearance != before.appearance {
            self.refresh_theme();
        }
        if after.general.fetch_favicons != before.general.fetch_favicons {
            if let Some(switch) = self.favicon_switch.as_ref() {
                crate::http::FaviconHttpClient::set_enabled(
                    switch,
                    after.general.fetch_favicons,
                );
            }
        }
        if after.summon.search_hotkey != before.summon.search_hotkey {self.register_hotkeys();}
        if after.summon.pinned != before.summon.pinned ||
            after.summon.always_on_top != before.summon.always_on_top
        {
            if after.summon.pinned {
                self.blur_hold = crate::blur_hold::BlurHold::Off;
                if self.session.is_visible() {
                    if let Some(monitor) = self.current_monitor().cloned().filter(|_|self.dock.is_docked()) {
                        self.reveal_docked_panel(&monitor);
                    }
                }
            }
            self.sync_panel_topmost();
            rolan_platform_windows::wake();
        }
        if after.summon.edge_dock!=before.summon.edge_dock || after.summon.desktop_entry!=before.summon.desktop_entry
            || after.summon.desktop_entry_position!=before.summon.desktop_entry_position {rolan_platform_windows::wake();}
        if after.general.exclude_from_capture!=before.general.exclude_from_capture {
            if let Some(hwnd)=self.native_window{
                if !self.services.backdrop.set_exclude_from_capture(hwnd,after.general.exclude_from_capture){self.warn("系统未应用防截屏偏好");}
            }
        }
        if after.search.search_installed_apps && !before.search.search_installed_apps{self.jobs.scan(false);}
        self.save_if_changed(false);
    }

    // ---------------- 热键 ----------------

    pub fn pause_shortcuts(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.shortcuts_suspended, "另一个录制框正在使用");
        self.shortcuts_suspended=true;
        if let Err(e)=self.services.hotkeys.release_for_capture(){
            self.shortcuts_suspended=false;
            self.register_hotkeys();
            return Err(e.into());
        }
        Ok(())
    }

    pub fn resume_shortcuts(&mut self) {
        if std::mem::take(&mut self.shortcuts_suspended){self.register_hotkeys();}
    }

    pub fn begin_item_capture(&mut self,win:&mut Window,cx:&mut Context<Self>) {
        if self.item_editor.is_none() || self.recording_item || self.restricted(){return;}
        let host=self.hotkey_host.clone();
        if let Some(callback)=&host {
            if let Err(e)=callback(true){self.warn(e.to_string());cx.notify();return;}
        }
        if let Err(e)=self.pause_shortcuts(){
            if let Some(callback)=&host {let _=callback(false);}
            self.warn(e.to_string());cx.notify();return;
        }
        self.recording_item=true;
        if let Some(ed)=self.item_editor.as_mut(){
            ed.focus=EditorField::Hotkey;ed.capturing_hotkey=true;ed.error=None;
        }
        win.focus(&self.hotkey_focus,cx);cx.notify();
    }

    pub fn end_item_capture(&mut self) {
        if !std::mem::take(&mut self.recording_item){return;}
        if let Some(ed)=self.item_editor.as_mut(){ed.capturing_hotkey=false;}
        let host=self.hotkey_host.clone();
        if let Some(callback)=&host {
            if let Err(e)=callback(false){self.warn(e.to_string());}
        }
        self.resume_shortcuts();
    }

    pub(crate) fn capture_item_key(&mut self,event:&KeyDownEvent,win:&mut Window,cx:&mut Context<Self>){
        if !self.recording_item || !self.hotkey_focus.is_focused(win){return;}
        cx.stop_propagation();
        win.prevent_default();
        if event.keystroke.key=="escape"{
            self.end_item_capture();self.focus_panel(win,cx);cx.notify();return;
        }
        if let Some(ed)=self.item_editor.as_mut().filter(|ed|ed.capturing_hotkey){
            let mods=&event.keystroke.modifiers;
            if let Some(hk)=hotkey_from_keystroke(event.keystroke.key.as_str(),mods.control,mods.alt,mods.shift,mods.platform){
                ed.set_captured_hotkey(hk);
                cx.notify();
            }
        }
    }

    /// 注册呼出键 + 全部单项热键，失败逐条提示（PRD §5.3.1、§5.5.2）。
    pub fn register_hotkeys(&mut self) {
        if self.shortcuts_suspended { return; }
        let settings = self.store.settings().summon.clone();
        let mut desired = Vec::new();
        if self.jobs.enabled { if let Some(search) = settings.search_hotkey {
            desired.push((HotkeyBinding::Search, search));
        }
        for (id, hotkey) in self.store.item_hotkeys() {
            desired.push((HotkeyBinding::Item(id), hotkey));
        }
        }
        let failures =
            rolan_platform::hotkey::apply_bindings(self.services.hotkeys.as_mut(), &desired);
        if let Some((_,hotkey,err))=failures.first() {
            self.warn(format!("{} 个键位未注册，首个原因：{} · {err}",failures.len(),hotkey.display()));
        }
    }

    // ---------------- 显示 / 隐藏 ----------------

    /// 呼出面板。`foreground` 为 None 时自动向平台层询问当前前台窗口。
    ///
    /// 走 `SW_SHOWNA`/`SW_SHOW` 而不是重建窗口（PRD §5.1.7 离屏预热的另一半）。
    pub fn restore_position(&mut self, summon:bool){
        let Some(handle)=self.native_window else{return;};
        let mut geometry=self.store.settings().panel.clone();
        if summon {
            geometry.monitor_key=self.monitors.target_monitor(self.store.settings().summon.monitor_strategy,self.services.window.cursor_position()).map(|m|m.key.clone());
        }
        if let Some((_,rect))=rolan_core::geometry::resolve_panel_rect(&geometry,&self.monitors){
            self.services.window.set_bounds(handle,rect);
        }
    }

    pub fn show_panel(&mut self, foreground: Option<u64>) {
        self.summon(foreground, false);
    }

    /// Explicit desktop entry, not an app/manager activation or a modal dialog.
    /// An unfinished first-run flow and a locked or protected view still win.
    pub fn open_quick_launcher(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.recall(true, win, cx);
    }

    /// The separate search binding still requests focus; it is not the
    /// configurable show/hide chord owned by the Workbench.
    pub fn summon_from_hotkey(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.recall(false, win, cx);
    }

    pub fn toggle_from_hotkey(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if !self.jobs.enabled { return; }
        if self.session.is_visible() && !self.is_peeking() {
            // This is explicit, so normal pin, Ctrl, busy and layout guards
            // against automatic hide do not apply. End only the active drag
            // via the normal hide path; committed layout and pin are kept.
            if self.services.foreground.current().is_some_and(|focused| Some(focused)!=self.native_window) {
                self.session.note_launch(); // do not steal focus back from a different foreground window
            }
            self.hide_panel();
            self.dock.require_edge_reentry();
            cx.notify();
        } else {
            self.recall(false, win, cx);
        }
    }

    pub(crate) fn choose_launcher_hotkey(&mut self, cx:&mut Context<Self>) {
        self.jobs.choose_summon=true;
        self.session.note_launch();
        self.hide_panel();
        rolan_platform_windows::wake();
        cx.notify();
    }

    fn recall(&mut self, quick: bool, win: &mut Window, cx: &mut Context<Self>) {
        let before = self.services.foreground.current();
        if !self.summon(before, quick) { return; }
        if let Some(hwnd) = self.native_window {
            rolan_platform_windows::window_control::foreground_launcher(hwnd);
            if self.services.foreground.current() == Some(hwnd) {
                if let Some(from) = before.filter(|from| *from != hwnd) {
                    self.session.refocus_from(from);
                }
                self.clear_blur_hold();
            }
        }
        // A launch already in flight belongs to the prior interaction.
        // Its success still updates usage and link metadata, but cannot take
        // away the window the user just explicitly requested again.
        self.jobs.keep_panel_after_launch();
        self.focus_panel(win,cx);
        cx.notify();
    }

    fn reveal_docked_panel(&mut self, monitor: &rolan_core::geometry::MonitorInfo) {
        if let (Some(h),Some(r))=(self.native_window,self.dock.set_revealed(true,monitor)){
            self.services.window.set_bounds(h,r);
        }
    }

    fn summon(&mut self, foreground: Option<u64>, quick: bool) -> bool {
        if !self.jobs.enabled{return false;}
        if self.should_suppress_for_fullscreen() {
            // PRD §5.3.5：用户选择"不打扰"时，全屏应用前台不弹面板
            tracing::debug!("前台是全屏窗口且策略为不打扰，跳过呼出");
            return false;
        }
        let foreground = foreground.or_else(|| self.services.foreground.current());
        let lock = self.store.settings().general.lock_when_hidden;
        let was_hidden = !self.session.is_visible();
        if was_hidden {
            if let Some(m)=self.current_monitor().cloned().filter(|_|self.dock.is_docked()){
                self.reveal_docked_panel(&m);
            }else{self.restore_position(true);}
            self.session.show(foreground, lock);
            self.summon_epoch = self.summon_epoch.wrapping_add(1);
        }
        if (quick || self.screen != Screen::Settings)
            && !matches!(self.screen, Screen::Onboarding(_))
        {
            self.screen = Screen::Panel;
            if quick {
                self.overlay = None;
                self.settings_dropdown = None;
                self.close_context_menu();
                self.end_item_capture();
            }
        }
        self.sync_panel_topmost();
        let shown=self.native_window.is_some_and(|h|self.services.window.show(h,rolan_platform::ShowMode::Activate));
        if lock && self.session.is_locked() {
            self.try_unlock();
        }
        shown
    }

    /// 隐藏面板，必要时归还焦点（PRD §5.3.1b）。
    ///
    /// 本次显示期间启动过项目就不归还（让新进程拿焦点）。
    pub fn hide_panel(&mut self) -> Option<u64> {
        self.search_gesture.reset();
        self.end_layout_gesture();
        self.clear_blur_hold();
        self.end_item_capture();
        self.context_menu = None;
        self.clear_transient_toast();
        if let Some(handle) = self.native_window {
            self.services.window.hide(handle);
        }
        if let Some(m)=self.current_monitor().cloned().filter(|_|self.dock.is_docked()){
            self.dock.set_revealed(false,&m);
            // A pinned, expanded panel had no edge polling to resume this
            // after explicit Esc/close.
            rolan_platform_windows::wake();
        }
        let restore = self.session.hide();
        if let Some(window) = restore {
            if !self.services.foreground.restore(window) {
                tracing::debug!(window, "焦点归还未成功");
            }
        }
        restore
    }

    /// Legacy toggle for the tray keyboard activation and Quick Launch menu.
    pub fn toggle_panel(&mut self, foreground: Option<u64>) {
        if self.session.is_visible() && !self.is_peeking() {
            self.hide_panel();
        } else {
            self.show_panel(foreground);
        }
    }

    /// 走 Windows Hello / PIN 解锁（PRD §5.7.4）。
    pub fn try_unlock(&mut self) { self.authenticate(); }
    // ---------------- 数据视图 ----------------

    /// 贴边收起时只露出感应条，不必渲染内容。
    pub fn is_peeking(&self) -> bool {
        self.dock.is_concealed()
    }

    /// 网址项目的 favicon 候选；未开启联网或不是网址时为空。
    fn favicons_for(&self, kind: ItemKind, target: &str) -> Vec<String> {
        rolan_platform::icon::favicon_urls_for_target(
            self.store.settings().general.fetch_favicons,
            kind,
            target,
        )
    }

    /// 解析并缓存真实图标文件路径。
    fn resolve_icon_file(&mut self, request: &IconRequest) -> Option<PathBuf> {
        let key = request.cache_key();
        if let Some(cached) = self.icon_file_memo.get(&key) {
            return cached.clone();
        }
        if self.jobs.request_icon(key.clone(),request.clone()) {
            if self.icon_file_memo.len()>=2048 {self.icon_file_memo.clear();}
            self.icon_file_memo.insert(key,None);
        }
        None
    }

    /// 当前应该画出来的格子。
    pub fn cell_count(&self)->usize{
        if self.session.mode()==PanelMode::Search {self.session.hits().len()}
        else {self.store.selected_group().map_or(0,|g|g.items.len())}
    }
    pub fn reveal_cursor(&mut self){
        let metrics=self.grid_metrics();
        let y=metrics.cell_origin(self.session.cursor()).1;
        let bottom=y+metrics.cell_height;
        if y<self.scroll_top{self.scroll_top=y.max(0.);}
        else if bottom>self.scroll_top+self.grid_viewport_h{self.scroll_top=(bottom-self.grid_viewport_h).max(0.);}
    }
    // Selection/edit commands must not materialize 2,000 cell views or
    // enqueue shell icon reads for items outside the visible viewport.
    pub(crate) fn panel_id_at(&self,index:usize)->Option<Id>{
        if self.session.mode()==PanelMode::Search{
            let hit=self.session.hits().get(index)?;
            (hit.source==HitSource::Panel).then(||hit.item_id.clone())
        }else{self.store.selected_group()?.items.get(index).map(|item|item.id.clone())}
    }
    pub fn cells_range(&mut self,range:std::ops::Range<usize>) -> Vec<CellView> {
        match self.session.mode() {
            PanelMode::Search => {
                let hits: Vec<_> = self.session.hits().get(range).unwrap_or_default().to_vec();
                hits.into_iter()
                    .map(|hit| {
                        let icon = icons::fallback_icon_for(hit.kind);
                        // 搜索结果无完整 Item，暂不取磁盘图标
                        CellView {
                            item_id: hit.item_id,
                            name: hit.name,
                            subtitle: hit.subtitle.clone(),
                            kind: hit.kind,
                            broken: false,
                            icon,
                            icon_file: None,
                            hotkey_label: None,
                            from_installed: hit.source == HitSource::InstalledApp,
                            favicons: self.favicons_for(hit.kind, &hit.subtitle),
                        }
                    })
                    .collect()
            }
            _ => self.group_cells_range(range),
        }
    }

    /// The selected saved group in its stored order, regardless of the other
    /// window's current search. Request icons only for the projected cells.
    pub fn group_cells_range(&mut self, range: std::ops::Range<usize>) -> Vec<CellView> {
        if self.restricted() {
            return Vec::new();
        }
        let allow_favicon = self.store.settings().general.fetch_favicons;
        let icon_pixels = self.theme.icon_size.pixel_request(2.0);
        let db=self.store.database();
        let Some(group)=db.selected_group.as_ref().and_then(|id|db.group_index(id))else{return Vec::new();};
        let end=range.end.min(db.groups[group].items.len());
        let mut cells=Vec::with_capacity(end.saturating_sub(range.start));
        for index in range.start..end {
            let item=&self.store.groups()[group].items[index];
            let icon=item.system_action.map(SystemAction::icon_name)
                .unwrap_or_else(||icons::fallback_icon_for(item.kind));
            let broken=item.is_broken();
            let request=(!item.needs_review && !broken && !item.target.starts_with(r"\\") &&
                (!matches!(item.kind,ItemKind::Url|ItemKind::SystemAction|ItemKind::ShellUri) || item.custom_icon.is_some()))
                .then(||IconRequest::from_item(item,icon_pixels));
            let mut cell=CellView {
                subtitle:item.subtitle().to_owned(),
                favicons:rolan_platform::icon::favicon_urls_for_target(allow_favicon,item.kind,&item.target),
                item_id:item.id.clone(),
                name:item.name.clone(),
                kind:item.kind,
                broken,
                icon,
                icon_file:None,
                hotkey_label:item.hotkey.map(|hk|hk.display()),
                from_installed:false,
            };
            cell.icon_file=request.as_ref().and_then(|request|self.resolve_icon_file(request));
            cells.push(cell);
        }
        cells
    }

    /// Current launcher geometry for both surfaces. Before the first viewport
    /// is measured, use its persisted width minus the two 1-DIP root borders.
    /// The workbench width must never change the number or position of cells.
    pub fn grid_metrics(&self) -> GridMetrics {
        self.grid_metrics_for_width(self.grid_available_width
            .unwrap_or_else(|| (self.store.settings().panel.width - 2.).max(1.)))
    }

    fn grid_metrics_for_width(&self, available_width: f32) -> GridMetrics {
        let (cell_w, cell_h) = self.theme.cell_size();
        let mut metrics = GridMetrics::justified(
            available_width, f32::from(cell_w), f32::from(cell_h),
            tokens::GRID_GAP, tokens::PANEL_PADDING, tokens::GRID_MAX_STRETCH,
        );
        if self.store.settings().appearance.layout == rolan_core::model::LayoutDirection::Vertical {
            metrics.columns = 1;
            metrics.cell_width = (available_width - 2. * tokens::PANEL_PADDING).max(1.);
        }
        metrics
    }

    pub fn update_columns(&mut self, available_width: f32) -> bool {
        if !available_width.is_finite() || available_width <= 0. {
            return false;
        }
        let before = self.grid_metrics();
        let after = self.grid_metrics_for_width(available_width);
        self.grid_available_width = Some(available_width);
        before.columns != after.columns || (before.cell_width - after.cell_width).abs() >= 0.25
    }

    /// Changes only when a new shell icon is ready, so the workbench can
    /// invalidate once per batch without repainting on unrelated replies.
    pub fn grid_icon_revision(&self) -> u64 {
        self.grid_icon_revision
    }

    /// 记录网格视口高度（滚动用）。
    pub fn set_grid_viewport_h(&mut self, h: f32) {
        if h > 0.0 {
            self.grid_viewport_h = h;
        }
    }

    /// 供 canvas 回填组签 bounds。
    pub fn tab_bounds_slot(&self) -> Rc<RefCell<Vec<(Id, Bounds<Pixels>)>>> {
        Rc::clone(&self.tab_bounds)
    }

    /// 窗口坐标命中哪个组签。
    pub fn hit_test_group_tab(&self, position: Point<Pixels>) -> Option<Id> {
        let tabs = self.tab_bounds.borrow();
        let px = f32::from(position.x);
        let py = f32::from(position.y);
        reorder::hit_test_tabs(
            (px, py),
            tabs.iter().map(|(id, b)| {
                (
                    id,
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height),
                )
            }),
        )
        .cloned()
    }

    pub fn is_pinned(&self) -> bool {
        self.store.settings().summon.pinned
    }

    pub fn toggle_pin(&mut self) {
        self.update_settings(|s| s.summon.pinned = !s.summon.pinned);
    }

    pub(crate) fn hides_after_launch(&self) -> bool {
        !self.is_pinned() && self.store.settings().summon.hide_after_launch
    }

    fn sync_panel_topmost(&self) {
        if let Some(hwnd)=self.native_window {
            self.services.window.set_topmost(
                hwnd,self.is_pinned() || self.store.settings().summon.always_on_top || self.blur_hold.active(),
            );
        }
    }

    /// 从修饰键更新排序模式。返回是否需要重绘。
    pub fn apply_reorder_modifiers(&mut self, mods: &Modifiers) -> bool {
        let held = reorder_modifier_held(mods.alt, mods.platform, is_mac_host());
        if !held || self.store.settings().general.layout_locked || self.restricted()
            || self.screen != Screen::Panel || self.session.mode() == PanelMode::Search {
            return self.end_layout_gesture();
        }
        let changed = self.session.set_reorder_mode(true);
        if !self.reorder_mod_held && self.session.mode() == PanelMode::Reorder {
            self.reorder_mod_held = true;
            crate::window::watch_reorder(self.native_window);
        }
        changed
    }

    pub fn settle_interrupted_layout(&mut self) -> bool {
        crate::window::interrupted(self.native_window) && self.end_layout_gesture()
    }

    /// A single end path owns every reorder-only bit. Do not touch a Ctrl
    /// drop hold, a pin, or a search. A successful drop retires the gesture
    /// even when Alt-up subsequently goes to another application.
    pub fn end_layout_gesture(&mut self) -> bool {
        if !self.reorder_mod_held && self.session.reorder.is_none()
            && self.session.mode() != PanelMode::Reorder && self.drag_hover_group.is_none() {
            return false;
        }
        crate::window::watch_reorder(None);
        self.reorder_mod_held = false;
        self.drag_hover_group = None;
        let dragging = self.session.reorder.is_some();
        self.session.set_reorder_mode(false);
        self.session.cancel_reorder();
        if dragging {
            if let Some(raw) = self.native_window {
                rolan_platform_windows::window_control::release_launcher_capture(raw);
            }
        }
        true
    }

    /// 把窗口坐标换算成网格局部坐标。
    pub fn to_grid_point(&self, position: Point<Pixels>) -> (f32, f32) {
        match self.grid_bounds.get() {
            Some(bounds) => (
                f32::from(position.x - bounds.origin.x),
                f32::from(position.y - bounds.origin.y) + self.scroll_top,
            ),
            None => (f32::from(position.x), f32::from(position.y) + self.scroll_top),
        }
    }

    /// 滚动网格。返回是否需要重绘。
    pub fn scroll_grid(&mut self, delta: f32, viewport_height: f32) -> bool {
        let count = self.cell_count();
        let content = self.grid_metrics().content_height(count);
        let max = (content - viewport_height).max(0.0);
        let next = (self.scroll_top - delta).clamp(0.0, max);
        if (next - self.scroll_top).abs() < 0.01 {
            return false;
        }
        self.scroll_top = next;
        true
    }

    /// 滚轮切换分组（PRD §5.1.2：超出可横向滚动/滚轮切换）。
    pub fn scroll_tabs(&mut self, delta: f32) -> bool {
        if delta.abs() < 0.5 {
            return false;
        }
        let step = if delta > 0.0 { -1 } else { 1 };
        let changed=self.store.select_relative_group(step);
        if changed{self.session.clear_selection();}
        changed
    }

    /// 切换分组时回到顶部。
    pub fn select_group(&mut self, id: &Id) -> bool {
        if !self.store.select_group(id) {
            return false;
        }
        self.scroll_top = 0.0;
        self.session.clear_selection();
        true
    }

    /// 供 canvas 在 prepaint 阶段回填网格 bounds。
    pub fn grid_bounds_slot(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        Rc::clone(&self.grid_bounds)
    }

    // ---------------- 搜索 ----------------

    /// 重算搜索结果。
    pub fn refresh_search(&mut self) {
        self.scroll_top=0.;
        let query = self.session.query().to_string();
        let hits = match QueryMode::parse(&query) {
            QueryMode::Empty | QueryMode::Command(_) => Vec::new(),
            QueryMode::Text(_) => self.store.search(&query, 60),
        };
        self.session.set_query(query, hits);
    }

    /// 键入一个字符。
    pub fn type_char(&mut self, c: char) {
        self.session.push_char(c);
        self.refresh_search();
    }

    /// 退格。
    pub fn backspace(&mut self) {
        if self.session.input().is_composing() { return; }
        self.search_gesture.reset();
        if self.session.backspace() {
            self.refresh_search();
        }
    }

    // ---------------- 启动 ----------------

    /// 启动第 `index` 个格子。
    pub fn activate_index(&mut self, index: usize) {
        let cells=self.cells_range(index..index+1);
        let Some(cell)=cells.first() else {
            return;
        };
        if cell.from_installed {
            let index = cell.item_id.as_str().strip_prefix("catalog:").and_then(|s|s.parse::<usize>().ok());
            if let Some(app) = index.and_then(|i| self.installed_apps.get(i)) {
                if app.target == cell.subtitle && app.name == cell.name {
                    self.request_open(app.to_item(),false);
                    return;
                }
            }
            self.warn("应用列表已更新，请重新搜索");
            return;
        }
        let item_id = cell.item_id.clone();
        self.activate_item(&item_id);
    }

    /// 搜索态回车 / 命令模式执行。
    pub fn activate_current(&mut self) {
        if let QueryMode::Command(command) = self.session.query_mode() {
            self.run_command(&command);
            return;
        }
        let index = if self.session.mode() == PanelMode::Search {
            self.session.cursor()
        } else {
            self.session.selection().first().copied().unwrap_or(0)
        };
        self.activate_index(index);
    }

    /// 启动某个项目。
    pub fn activate_item(&mut self,item_id:&Id) {
        if let Some(item)=self.store.database().find_item(item_id).cloned(){self.request_open(item,false);}
    }
    pub(crate) fn finish_launch_visibility(&mut self, owner: Option<usize>) {
        if owner != Some(self.summon_epoch) || !self.session.is_visible() { return; }
        self.session.note_launch();
        if self.hides_after_launch() {
            self.hide_panel();
        }
    }

    /// 执行系统操作（PRD §5.6）。
    pub fn perform_system_action(&mut self,action:SystemAction){
        self.request_open(rolan_core::model::Item::new_system_action(action),false);
    }
    pub fn run_command(&mut self,command:&str) {
        if !self.store.settings().general.command_mode {self.warn("请先在设置开启命令模式");return;}
        if !command.trim().is_empty(){self.jobs.pending=Some(crate::jobs::Pending::Command(command.to_owned()));}
    }
    /// 后台扫描结果并入索引（PRD §5.4.3）。
    pub fn set_installed_apps(&mut self, apps: Vec<InstalledApp>) {
        let payload: Vec<(String, String, ItemKind)> = apps
            .iter()
            .map(|a| (a.name.clone(), a.target.clone(), a.kind))
            .collect();
        self.installed_apps = apps;
        self.store.index_installed_apps(&payload);
    }

    // ---------------- 右键菜单 ----------------

    pub fn open_context_menu(&mut self, index: usize, position: Point<Pixels>) {
        if self.restricted() || self.jobs.pending.is_some() {return;}
        let Some(item_id)=self.panel_id_at(index).filter(|id|self.store.find_item(id).is_some()) else{return;};
        // Search results use a different ordering from Browse. Never carry a
        // stale grid multi-selection over to the right-clicked search result.
        let remove=if self.session.mode()!=PanelMode::Search
            && self.session.is_selected(index) && self.session.selection().len()>1
        {
            self.session.selection().iter().filter_map(|i|self.panel_id_at(*i)).collect()
        }else{vec![item_id.clone()]};
        self.context_menu=Some(ContextMenu{item_id,remove,position});
    }

    pub fn close_context_menu(&mut self) {
        self.context_menu = None;
    }

    /// 菜单命令的可用项。
    pub fn context_menu_items(&self) -> Vec<MenuCommand> {
        let Some(menu) = self.context_menu.as_ref() else {
            return Vec::new();
        };
        self.store
            .database()
            .find_item(&menu.item_id)
            .map(MenuCommand::menu_for)
            .unwrap_or_default()
    }

    /// 执行菜单命令。
    pub fn run_menu_command(&mut self, command: MenuCommand) {
        if self.restricted() || self.jobs.pending.is_some() {return;}
        let Some(menu) = self.context_menu.take() else{return;};
        let item_id = menu.item_id;
        let Some(item) = self.store.database().find_item(&item_id).cloned() else {
            return;
        };
        match command {
            MenuCommand::Open => self.activate_item(&item_id),
            MenuCommand::RunAsAdmin=>{
                let mut elevated=item;
                elevated.launch.run_as_admin=true;
                self.request_open(elevated,false);
            }
            MenuCommand::RevealInExplorer => {
                let request = LaunchRequest::Folder {
                    path: item.target.clone(),
                    mode: rolan_core::model::FolderMode::SelectInExplorer,
                };
                if let Err(err) = self.services.launcher.launch(&request) {
                    self.warn(format!("打开所在位置失败：{err}"));
                }
            }
            MenuCommand::CopyPath => {
                if let Err(err) = self.services.launcher.copy_to_clipboard(&item.target) {
                    self.warn(format!("复制路径失败：{err}"));
                } else {
                    self.info("路径已复制".to_string());
                }
            }
            MenuCommand::Delete => {
                if self.store.settings().general.layout_locked {
                    self.warn("解除布局锁后才能从启动台移除项目");
                    return;
                }
                self.jobs.pending=Some(crate::jobs::Pending::Remove(menu.remove));
            }
            MenuCommand::Relocate => {
                self.open_item_editor(&item_id);
                if let Some(ed) = self.item_editor.as_mut() {
                    ed.error = Some("请点击「重新定位」选择新目标".into());
                }
            }
            MenuCommand::Rename | MenuCommand::ChangeIcon | MenuCommand::SetHotkey => {
                self.open_item_editor(&item_id);
                if let Some(ed) = self.item_editor.as_mut() {
                    ed.focus = match command {
                        MenuCommand::SetHotkey => EditorField::Hotkey,
                        _ => EditorField::Name,
                    };
                    if command == MenuCommand::SetHotkey {
                        ed.error=Some("点热键栏开始安全录制".into());
                    }
                }
            }
            MenuCommand::MoveToGroup => {
                self.overlay = Some(Overlay::MoveToGroup {
                    item_id: item_id.clone(),
                });
            }
        }
    }

    // ---------------- 项目编辑器 / 导入 / 浮层（PRD 缺口补齐）----------------

    /// 打开项目编辑器。
    pub fn open_item_editor(&mut self, item_id: &Id) {
        self.end_item_capture();
        if self.restricted() || self.store.settings().general.layout_locked { self.warn("请先解除布局锁");return; }
        let Some(item) = self.store.find_item(item_id).cloned() else {
            self.warn("项目不存在".to_string());
            return;
        };
        self.jobs.icon_pending=None;
        self.edit_fields.clear();
        self.item_editor = Some(ItemEditorState::from_item(&item));
        self.screen = Screen::ItemEditor;
        self.overlay = None;
        self.context_menu = None;
    }

    /// 关闭编辑器回到面板。
    pub fn close_item_editor(&mut self) {
        self.end_item_capture();
        self.item_editor = None;
        self.edit_fields.clear();
        self.screen = Screen::Panel;
    }

    /// 保存编辑器草稿。
    pub fn save_item_editor(&mut self) -> bool {
        self.end_item_capture();
        if self.restricted() || self.store.settings().general.layout_locked{return false;}
        let Some(mut state) = self.item_editor.clone() else {
            return false;
        };
        if self.jobs.icon_pending.is_some(){self.warn("图标处理中，请稍后保存");return false;}
        if !state.validate() {
            self.item_editor = Some(state);
            return false;
        }
        let id = state.item_id.clone();
        let desired_hotkey = state.hotkey;
        if let Some(hk) = desired_hotkey {
            if let Some(reason) = hk.registration_error() {
                state.error = Some(format!("{reason}。原快捷键未更改"));
                self.item_editor = Some(state);
                return false;
            }
            if self.store.hotkey_conflict(hk,Some(&id)).is_some() {
                state.error = Some("热键与呼出键或其他项目冲突".into());
                self.item_editor = Some(state); return false;
            }
            if let Err(e) = self.services.hotkeys.register(HotkeyBinding::Item(id.clone()),hk) {
                state.error=Some(format!("保留旧热键：{e}"));self.item_editor=Some(state);return false;
            }
        } else {
            self.services.hotkeys.unregister(&HotkeyBinding::Item(id.clone()));
        }
        self.store.update_item(&id, |item| {
            state.apply_to_item(item);
            item.needs_review=false;
        });
        self.register_hotkeys();
        self.item_editor = None;
        self.edit_fields.clear();
        self.screen = Screen::Panel;
        self.info("已保存".to_string());
        true
    }

    /// 编辑器内重新定位：由文件选择器回调写入。
    pub fn apply_relocate(&mut self, path: impl Into<String>) {
        let path = path.into();
        let Some(state) = self.item_editor.as_mut() else {
            return;
        };
        if !state.kind.is_filesystem(){return;}
        state.target=path;
        state.is_broken=false;
        state.error=None;
        self.edit_fields.clear();
        self.info("已更改目标，保存后生效");
    }

    /// 打开勾选导入页（扫描后展示列表）。
    pub fn open_app_import(&mut self) {
        if self.store.settings().general.layout_locked{return;}
        self.jobs.scan(true); self.info("正在扫描开始菜单与应用目录…");self.overlay=None;
    }

    /// 把勾选的应用写入当前分组。
    pub fn commit_app_import(&mut self) -> usize {
        let Some(state) = self.app_import.take() else {
            return 0;
        };
        let Some(group_id) = self.store.selected_group_id() else {
            self.screen = Screen::Panel;
            return 0;
        };
        let mut existing:std::collections::HashSet<_>=self.store.database().all_items().map(crate::jobs::identity).collect();
        let items=state.take_selected().into_iter().map(|x|x.to_item()).filter(|i|existing.insert(crate::jobs::identity(i))).collect();
        let added=self.store.insert_batch(&group_id,None,items);
        self.screen=if self.jobs.return_to_import{Screen::Onboarding(OnboardingStep::Done)}else{Screen::Panel};
        self.filter_field=None;
        if added > 0 {
            self.info(format!("已导入 {added} 个应用"));
        } else {
            self.info("没有新应用被导入".to_string());
        }
        added
    }

    pub fn cancel_app_import(&mut self) {
        self.app_import = None;
        self.filter_field=None;
        self.screen=if self.jobs.return_to_import{Screen::Onboarding(OnboardingStep::Import)}else{Screen::Panel};
    }

    /// 移动项目到指定分组。
    pub fn move_item_to_group_id(&mut self, item_id: &Id, group_id: &Id) {
        if self.store.settings().general.layout_locked{return;}
        if self.store.move_item_to_group(item_id, group_id) {
            self.info("已移动到目标分组".to_string());
        }
        self.overlay = None;
    }

    /// 设置分组 emoji。
    pub fn set_group_emoji_pick(&mut self, group_id: &Id, emoji: Option<String>) {
        if self.store.settings().general.layout_locked || self.restricted(){return;}
        self.store.set_group_emoji(group_id, emoji);
        self.overlay = None;
    }

    /// 导出数据（PRD §5.8.3）。
    pub fn export_data_to(&mut self,path:&std::path::Path){ self.export_file(path.to_path_buf()); }
    pub fn import_data_from(&mut self,path:&std::path::Path,merge:bool){self.import_file(path.to_path_buf(),merge);}
    pub fn restore_snapshot_at(&mut self,path:&std::path::Path){
        self.overlay=None; self.import_file(path.to_path_buf(),false);
    }
    /// 清除全部单项热键。
    pub fn clear_all_hotkeys(&mut self) {
        let n = self.store.clear_all_item_hotkeys();
        self.register_hotkeys();
        self.info(format!("已清除 {n} 个单项热键"));
    }

    /// 打开选中项编辑器（F2）。
    pub fn rename_selection(&mut self) {
        let index = self
            .session
            .selection()
            .iter()
            .next()
            .copied()
            .or_else(|| {
                if self.session.mode() == PanelMode::Search {
                    Some(self.session.cursor())
                } else {
                    None
                }
            });
        let Some(index) = index else {
            return;
        };
        if let Some(id)=self.panel_id_at(index){self.open_item_editor(&id);}
    }

    // ---------------- 首次引导（PRD §5.11.1）----------------

    /// 当前引导步骤（不在引导中则为 None）。
    pub fn onboarding_step(&self) -> Option<OnboardingStep> {
        match self.screen {
            Screen::Onboarding(step) => Some(step),
            _ => None,
        }
    }

    /// 前进一步；最后一步则收尾并进入面板。
    pub fn onboarding_next(&mut self) {
        let Some(step) = self.onboarding_step() else {
            return;
        };
        match step.next() {
            Some(next) => self.screen = Screen::Onboarding(next),
            None => self.finish_onboarding(),
        }
    }

    /// 回退一步。
    pub fn onboarding_back(&mut self) {
        if let Some(step) = self.onboarding_step() {
            if let Some(previous) = step.previous() {
                self.screen = Screen::Onboarding(previous);
            }
        }
    }

    /// 结束引导：标记完成并落盘，避免下次再弹。
    pub fn finish_onboarding(&mut self) {
        self.update_settings(|s| s.onboarding_done = true);
        self.queue_snapshot(false);
        self.screen = Screen::Panel;
    }

    /// 跳过引导。
    pub fn skip_onboarding(&mut self) {
        self.finish_onboarding();
    }

    // ---------------- 提示 ----------------

    pub fn info(&mut self, text: impl Into<String>) {
        if !self.session.is_visible() {return;}
        self.toast = Some(Toast {
            text: text.into(),
            at: Instant::now(),
            is_error: false,
        });
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        tracing::warn!(message = %text, "面板提示");
        self.services.tray.notify("Rolan", &text);
        self.toast = Some(Toast {
            text,
            at: Instant::now(),
            is_error: true,
        });
    }

    pub(crate) fn dismiss_toast(&mut self) {
        self.toast = None;
        self.toast_timer = None;
    }

    fn clear_transient_toast(&mut self) {
        if self.toast.as_ref().and_then(Toast::deadline).is_some() {self.dismiss_toast();}
    }

    /// One cancellable UI task only while a transient toast exists. A late
    /// callback from a replaced toast must not dismiss its successor or a fault.
    pub(crate) fn arm_toast_expiry(&mut self,cx:&mut Context<Self>) {
        let deadline=self.toast.as_ref().and_then(Toast::deadline);
        if self.toast_timer.as_ref().map(|(at,_)|*at)==deadline{return;}
        self.toast_timer=None;
        let Some(deadline)=deadline else{return;};
        if Instant::now()>=deadline {self.toast=None;return;}
        let task=cx.spawn(async move |weak,cx|{
            loop {
                let delay=deadline.saturating_duration_since(Instant::now());
                if delay.is_zero(){break;}
                cx.background_executor().timer(delay).await;
            }
            let _=weak.update(cx,|p,cx|{
                if p.toast.as_ref().is_some_and(|toast|toast.due(deadline,Instant::now())){
                    p.toast=None;
                    cx.notify();
                }
            });
        });
        self.toast_timer=Some((deadline,task));
    }


    // ---------------- 贴边吸附（PRD §5.3.2）----------------

    /// 当前面板所在显示器。
    pub fn current_monitor(&self) -> Option<&rolan_core::geometry::MonitorInfo> {
        self.store.settings().panel.monitor_key.as_deref().and_then(|key|self.monitors.by_key(key))
           .or_else(||self.monitors.target_monitor(self.store.settings().summon.monitor_strategy,self.services.window.cursor_position()))
    }

    /// 把面板吸附到某条边。
    pub fn dock_to_edge(&mut self, edge: rolan_core::model::ScreenEdge, panel: Rect) {
        let Some(monitor) = self.current_monitor().cloned() else {
            return;
        };
        let action = self.dock.dock(edge, &monitor, panel);
        if self.session.is_visible(){
            if let (Some(h),Some(r))=(self.native_window,self.dock.set_revealed(true,&monitor)){
                self.services.window.set_bounds(h,r);
            }
        }else{self.apply_dock_action(action);}
        self.update_settings(|s| s.summon.edge_dock.docked_edge = Some(edge));
    }

    /// 把当前面板吸附到某条边（用持久化的几何推导完整矩形）。
    pub fn dock_current_panel(&mut self, edge: rolan_core::model::ScreenEdge) {
        let geometry = self.store.settings().panel.clone();
        let panel = rolan_core::geometry::resolve_panel_rect(&geometry, &self.monitors)
            .map(|(_, rect)| rect)
            .unwrap_or_else(|| {
                let (w, h) = rolan_core::model::tokens::PANEL_DEFAULT;
                Rect::from_size(0, 0, w as i32, h as i32)
            });
        self.dock_to_edge(edge, panel);
    }

    /// 解除吸附。
    pub fn undock(&mut self) {
        let Some(monitor) = self.current_monitor().cloned() else {
            return;
        };
        if let Some(action) = self.dock.undock(&monitor) {
            self.apply_dock_action(action);
        }
        self.update_settings(|s| s.summon.edge_dock.docked_edge = None);
    }

    /// 驱动一次贴边状态机（在轮询里调用）。返回是否有动作发生。
    pub fn needs_edge_tick(&self) -> bool {
        self.store.settings().summon.edge_dock.enabled && self.dock.is_docked()
            && !(self.is_pinned() && self.session.is_visible() && !self.is_peeking())
    }

    pub fn tick_edge_dock(&mut self, now: Instant) -> bool {
        if !self.needs_edge_tick() {return false;}
        let cursor=self.services.window.cursor_position();
        self.advance_edge_dock(now,cursor)
    }

    #[doc(hidden)]
    pub fn advance_edge_dock(&mut self, now: Instant, cursor: Option<(i32,i32)>) -> bool {
        if !self.needs_edge_tick() {return false;}
        let settings = self.store.settings().summon.edge_dock.clone();
        let Some(monitor) = self.current_monitor().cloned() else {
            return false;
        };
        // 排序模式与拖拽中冻结（PRD §5.1.3b）
        let drag_keep_open=self.blur_hold.active() || (self.session.is_visible() && !self.is_peeking()
            && rolan_platform_windows::window_control::physical_ctrl_down());
        let frozen = drag_keep_open || self.session.mode() == PanelMode::Reorder || self.session.is_reordering() || self.reorder_mod_held
            || self.jobs.verifying||self.jobs.dialog||self.jobs.pending.is_some()||(self.session.is_visible() && self.screen!=Screen::Panel);
        if self.should_suppress_for_fullscreen(){return false;}
        // 每次 tick 前刷新鼠标坐标（不装钩子，只主动查询）
        self.cursor_position = cursor;
        match self.dock.tick(now, cursor, &monitor, &settings, frozen) {
            Some(action) => {
                self.apply_dock_action(action);
                true
            }
            None => false,
        }
    }

    fn apply_dock_action(&mut self, action: DockAction) {
        let Some(handle) = self.native_window else {
            return;
        };
        match action {
            DockAction::Reveal(rect) => {
                if !self.session.is_visible(){
                    let lock=self.store.settings().general.lock_when_hidden;
                    self.session.show(None,lock);self.summon_epoch=self.summon_epoch.wrapping_add(1);
                }
                self.services.window.set_bounds(handle, rect);
                // 滑出不抢焦点（PRD §5.3.2 是鼠标操作，不该打断打字）
                self.services
                    .window
                    .show(handle, rolan_platform::ShowMode::NoActivate);
            }
            DockAction::Conceal(rect) => {
                self.end_layout_gesture();
                self.clear_blur_hold();
                self.clear_transient_toast();
                self.session.note_launch();self.session.hide();
                self.services.window.set_bounds(handle, rect);
            }
        }
    }

    fn eligible_for_automatic_blur(&self) -> bool {
        self.session.is_visible() && !self.is_pinned() && self.store.settings().summon.hide_on_blur
            && !self.jobs.verifying && !self.jobs.dialog && !self.jobs.busy
            && self.jobs.pending.is_none() && self.overlay.is_none() && self.context_menu.is_none()
    }

    fn clear_blur_hold(&mut self) {
        if std::mem::take(&mut self.blur_hold).active() {
            self.sync_panel_topmost();
        }
    }

    /// GPUI queues Windows activation notifications. By delivery a window
    /// might have been hidden and reopened, so the notification is a wake,
    /// not a verdict on which HWND still has the foreground.
    pub fn activation_now(&self, win:&Window)->bool {
        self.native_window.and_then(|hwnd|self.services.foreground.current().map(|current|current==hwnd))
            .unwrap_or_else(||win.is_window_active())
    }

    /// Called from the native activation observer, only for this Rolan view.
    pub fn on_window_active_changed(&mut self, active: bool) -> bool {
        let down=!active && self.eligible_for_automatic_blur()
            && rolan_platform_windows::window_control::physical_ctrl_down();
        self.observe_blur_modifier(active,down)
    }

    #[doc(hidden)]
    pub fn observe_blur_modifier(&mut self,active:bool,ctrl:bool)->bool{
        let ended = !active && self.end_layout_gesture();
        if active || !self.eligible_for_automatic_blur(){
            self.clear_blur_hold();
            return ended;
        }
        if ctrl {
            if !self.blur_hold.active(){
                self.blur_hold=crate::blur_hold::BlurHold::Held;
                if let Some(h)=self.native_window {
                    // Stay above Explorer without taking back its activation.
                    self.services.window.set_topmost(h,true);
                }
                rolan_platform_windows::wake();
            }
            return ended;
        }
        self.session.note_launch(); // Blur must not reactivate the pre-drop window.
        self.hide_panel();
        true
    }

    pub fn waiting_for_ctrl_release(&self)->bool{self.blur_hold.active()}

    pub fn tick_ctrl_release(&mut self,active:bool,now:Instant)->bool{
        if !self.blur_hold.active(){return false;}
        let eligible=self.eligible_for_automatic_blur();
        let ctrl=eligible && !active && rolan_platform_windows::window_control::physical_ctrl_down();
        self.advance_ctrl_release(active,ctrl,now)
    }

    #[doc(hidden)]
    pub fn advance_ctrl_release(&mut self,active:bool,ctrl:bool,now:Instant)->bool{
        use crate::blur_hold::Step;
        if !self.blur_hold.active(){return false;}
        let eligible=self.eligible_for_automatic_blur();
        match self.blur_hold.tick(now,eligible,active,ctrl) {
            Step::Retain=>false,
            Step::Stop=>{self.sync_panel_topmost();false},
            Step::Hide=>{
                self.sync_panel_topmost();
                self.session.note_launch();self.hide_panel();true
            }
        }
    }

    /// 打开数据目录（托盘菜单 / 设置页）。
    pub fn open_data_folder(&mut self) {
        let Some(path)=self.store.paths().map(|p|p.root.clone()) else{return};
        std::thread::spawn(move||{let _=std::process::Command::new("explorer.exe").arg(path).spawn();});
    }

    /// 退出前落盘。
    pub fn save_before_exit(&mut self)->async_channel::Receiver<bool> {
        self.queue_snapshot(false);self.jobs.flush()
    }

    // ---------------- 鼠标 ----------------

    pub fn on_cell_mouse_down(
        &mut self,
        index: usize,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu();
        if event.button == MouseButton::Right {
            self.open_context_menu(index, event.position);
            cx.notify();
            return;
        }
        // 实时复核修饰键（flagsChanged 漏收时仍能起拖 / 多选）
        let multi = multi_select_held(
            event.modifiers.control,
            event.modifiers.platform,
            is_mac_host(),
        );
        let reorder_now = reorder_modifier_held(
            event.modifiers.alt,
            event.modifiers.platform,
            is_mac_host(),
        );
        self.apply_reorder_modifiers(&event.modifiers);
        self.reorder_press = reorder_now && self.session.mode() == PanelMode::Reorder;
        if multi {
            self.session.toggle_select(index);
        } else if event.modifiers.shift {
            self.session.select_range_to(index);
        } else {
            self.session.select_only(index);
        }
        // 排序模式下按下即准备拖动（PRD §5.1.3b）
        if self.session.mode() == PanelMode::Reorder {
            let point = self.to_grid_point(event.position);
            self.session.begin_reorder(index, point);
        }
        cx.notify();
    }

    pub fn on_cell_click(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.reorder_press || self.session.mode() == PanelMode::Reorder || !self.session.is_visible() {
            return;
        }
        self.activate_index(index);
        cx.notify();
    }

    pub fn on_grid_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let point = self.to_grid_point(event.position);
        let metrics = self.grid_metrics();
        let count = self.cell_count();
        let mut dirty = false;
        if event.pressed_button == Some(MouseButton::Left) {
            // 拖动过程中实时复核：漏掉 modifiers_changed 也能起拖
            if self.session.reorder.is_none()
                && !self.store.settings().general.layout_locked
                && reorder_modifier_held(
                    event.modifiers.alt,
                    event.modifiers.platform,
                    is_mac_host(),
                )
            {
                if let Some(index) = metrics.hit_test(point, count) {
                    self.apply_reorder_modifiers(&event.modifiers);
                    if self.session.mode() == PanelMode::Reorder {
                        self.reorder_press = true;
                        self.session.begin_reorder(index, point);
                        dirty = true;
                    }
                }
            }
            if self.session.reorder.is_some() {
                dirty |= self.session.update_reorder(point, &metrics, count);
                // 组签命中高亮
                let hover = self.hit_test_group_tab(event.position);
                if hover != self.drag_hover_group {
                    self.drag_hover_group = hover;
                    dirty = true;
                }
            } else if self.session.marquee.is_some() {
                dirty |= self.session.update_marquee(point, &metrics, count);
            }
        }
        dirty |= self.session.set_hovered(metrics.hit_test(point, count));
        if dirty {
            cx.notify();
        }
    }

    pub fn on_grid_mouse_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        // 点在空白处：开始框选（PRD §5.1.3c）
        self.close_context_menu();
        if event.button != MouseButton::Left {
            return;
        }
        let point = self.to_grid_point(event.position);
        let metrics = self.grid_metrics();
        let count = self.cell_count();
        if metrics.hit_test(point, count).is_none() {
            let multi = multi_select_held(
                event.modifiers.control,
                event.modifiers.platform,
                is_mac_host(),
            );
            self.session.begin_marquee(point, multi);
            cx.notify();
        }
    }

    pub fn on_grid_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let mut dirty = false;
        if let Some(snapshot) = self.session.reorder.clone() {
            if snapshot.started {
                // 拖到其它组签 → 整批移组
                let target_group = self.hit_test_group_tab(event.position);
                let current = self.store.selected_group_id();
                if let (Some(target), Some(current_id)) = (target_group, current.clone()) {
                    if target != current_id {
                        let ids: Vec<Id> = snapshot
                            .selection
                            .iter()
                            .filter_map(|i| self.panel_id_at(*i))
                            .collect();
                        let ids = if ids.is_empty() {
                            self.panel_id_at(snapshot.from).into_iter().collect()
                        } else {
                            ids
                        };
                        let n = self.store.move_items_to_group(&ids, &target);
                        if n > 0 {
                            self.info(format!("已移动 {n} 项到目标分组"));
                        }
                        self.end_layout_gesture();
                        self.session.clear_selection();
                        self.save_if_changed(false);
                        cx.notify();
                        return;
                    }
                }
                // 组内排序
                if let Some(group_id) = current {
                    if snapshot.is_multi() {
                        self.store.move_items_within_group(
                            &group_id,
                            &snapshot.selection,
                            snapshot.to,
                        );
                    } else {
                        self.store
                            .move_item_within_group(&group_id, snapshot.from, snapshot.to);
                    }
                }
            }
            self.end_layout_gesture();
            self.save_if_changed(false);
            dirty = true;
        }
        if self.session.marquee.is_some() {
            self.session.end_marquee();
            dirty = true;
        }
        if dirty {
            cx.notify();
        }
    }

    // ---------------- 键盘 ----------------

    /// 按键处理。
    ///
    /// **文本输入不在这里**：搜索框已通过 `EntityInputHandler` 注册给平台输入法，
    /// 普通字符与中文组字都走 `replace_text_in_range`，在这里再插一次会重复。
    /// 本方法只负责修饰键状态（长按 Alt 进排序模式，PRD §5.1.3b）。
    pub fn on_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.restricted() || self.jobs.pending.is_some() {
            return;
        }

        if self.screen != Screen::Panel || self.overlay.is_some(){return;}
        if self.apply_reorder_modifiers(&event.keystroke.modifiers) {
            cx.notify();
        }
    }

    /// ←→：搜索态下移动插入符，浏览态下移动网格游标。
    pub fn move_horizontally(&mut self, delta: isize) {
        if self.session.mode() == PanelMode::Search && !self.session.query().is_empty() {
            if self.session.input().is_composing() { return; }
            self.search_gesture.reset();
            if delta < 0 {
                self.session.input_mut().move_left();
            } else {
                self.session.input_mut().move_right();
            }
            return;
        }
        let count = self.cell_count();
        self.session.move_cursor(delta, count);
    }

    /// 修饰键状态变化（mac ⌘ / win Alt 进入/退出排序模式）。
    pub fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        cx: &mut Context<Self>,
    ) {
        let changed = if self.jobs.pending.is_some() || self.overlay.is_some() {
            self.end_layout_gesture()
        } else { self.apply_reorder_modifiers(&event.modifiers) };
        if changed { cx.notify(); }
    }

    pub fn hotkey_focus_handle(&self) -> FocusHandle { self.hotkey_focus.clone() }

    pub fn focus_handle_ref(&self) -> &FocusHandle {
        &self.focus
    }

    /// 供窗口初始化时把焦点交给面板。
    pub fn focus_panel(&self, window: &mut Window, cx:&mut gpui::App) {
        window.focus(&self.focus,cx);
    }
}

impl Focusable for RolanApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// 未使用但保留的类型别名，方便组合根书写。
pub type PanelEntity = Entity<RolanApp>;

/// 名称位置转成布局方向标记，供渲染层用。
pub fn name_below(position: NamePosition) -> bool {
    position == NamePosition::Below
}

/// 让编译器保留 `div` / `px` 的引用（渲染实现分散在其它模块）。
#[doc(hidden)]
pub fn _layout_probe() -> impl IntoElement {
    div().w(px(1.0)).h(px(1.0))
}

/// 搜索结果里第 n 项的键帽提示（Ctrl+1–9）。
pub fn keycap_for(index: usize) -> Option<String> {
    (index < 9).then(|| format!("Ctrl+{}", index + 1))
}

/// 当前终端选择的显示名。
pub fn terminal_label(kind: TerminalKind) -> &'static str {
    match kind {
        TerminalKind::Auto => "自动（wt → PowerShell → cmd）",
        TerminalKind::WindowsTerminal => "Windows Terminal",
        TerminalKind::PowerShell => "PowerShell",
        TerminalKind::Cmd => "cmd",
    }
}

/// 搜索结果条目的排序说明，用于设置页帮助文本。
pub fn ranking_hint() -> &'static str {
    "结果按“名称匹配 > 拼音首字母 > 全拼 > 路径”排序，并叠加使用频率与最近使用权重"
}

/// 供测试使用：把一次 `StoreEvent` 序列压缩成是否需要重绘。
pub fn events_need_redraw(events: &[StoreEvent]) -> bool {
    !events.is_empty()
}

/// 供测试使用：搜索命中是否来自已安装应用。
pub fn hit_is_installed(hit: &SearchHit) -> bool {
    hit.source == HitSource::InstalledApp
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keycap_hints_stop_at_nine() {
        assert_eq!(keycap_for(0).as_deref(), Some("Ctrl+1"));
        assert_eq!(keycap_for(8).as_deref(), Some("Ctrl+9"));
        assert_eq!(keycap_for(9), None);
    }

    #[test]
    fn terminal_labels_cover_all_choices() {
        for kind in [
            TerminalKind::Auto,
            TerminalKind::WindowsTerminal,
            TerminalKind::PowerShell,
            TerminalKind::Cmd,
        ] {
            assert!(!terminal_label(kind).is_empty());
        }
    }

    #[test]
    fn toast_expires_after_ttl() {
        let at=Instant::now();
        let first=Toast{text:"first".into(),at,is_error:false};
        let next=Toast{text:"next".into(),at:at+Duration::from_secs(2),is_error:false};
        let fault=Toast{text:"fault".into(),at,is_error:true};
        let drop_deadline=first.deadline().unwrap();
        let remove_deadline=next.deadline().unwrap();
        assert!(!first.due(drop_deadline,drop_deadline-Duration::from_millis(1)));
        assert!(first.due(drop_deadline,drop_deadline));
        assert!(!next.due(drop_deadline,remove_deadline));
        assert!(next.due(remove_deadline,remove_deadline));
        assert!(!fault.due(drop_deadline,remove_deadline));
        assert!(fault.deadline().is_none());
    }

    #[test]
    fn name_position_helper() {
        assert!(name_below(NamePosition::Below));
        assert!(!name_below(NamePosition::Right));
        assert!(!name_below(NamePosition::Hidden));
    }

    #[test]
    fn ranking_hint_is_documented() {
        assert!(ranking_hint().contains("拼音"));
    }
}
