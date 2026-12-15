// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 设置模型（PRD §5.11.2 六个分页的全部可配置项）。

use serde::{Deserialize, Serialize};

use crate::model::hotkey::Hotkey;
use crate::model::theme::{AppearanceMode, BackdropMaterial, ThemeId};

/// 网格排布方向（PRD §5.1.4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LayoutDirection {
    /// 横向排布，列数随宽度自适应
    #[default]
    Horizontal,
    /// 纵向排布
    Vertical,
}

/// 图标尺寸 3 档（36/48/64 DIP，PRD §5.1.4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IconSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl IconSize {
    /// 逻辑像素（DIP）。
    pub fn dip(self) -> f32 {
        match self {
            IconSize::Small => 36.0,
            IconSize::Medium => 48.0,
            IconSize::Large => 64.0,
        }
    }

    /// 需要向图标提供方请求的位图边长（按 DPI 缩放后向上取到 2 的幂档位）。
    pub fn pixel_request(self, scale: f32) -> u32 {
        let want = (self.dip() * scale.max(1.0)).ceil() as u32;
        [32u32, 48, 64, 96, 128, 256]
            .into_iter()
            .find(|s| *s >= want)
            .unwrap_or(256)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            IconSize::Small => "小（36）",
            IconSize::Medium => "中（48）",
            IconSize::Large => "大（64）",
        }
    }
}

/// 名称位置（PRD §5.1.4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NamePosition {
    #[default]
    Below,
    Right,
    Hidden,
}

/// 多显示器策略（PRD §5.3.4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MonitorStrategy {
    /// 固定主屏
    PrimaryOnly,
    /// 跟随鼠标所在屏幕
    #[default]
    FollowMouse,
}

/// 全屏场景策略（PRD §5.3.5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FullscreenStrategy {
    /// 浮层覆盖（默认）
    #[default]
    Overlay,
    /// 不打扰
    DoNotDisturb,
}

/// 贴边方向（PRD §5.3.2，下边缘留给任务栏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScreenEdge {
    Left,
    Right,
    Top,
}

/// 终端优先级（PRD §5.4.4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TerminalKind {
    /// Windows Terminal → PowerShell → cmd 自动探测
    #[default]
    Auto,
    WindowsTerminal,
    PowerShell,
    Cmd,
}

/// 贴边吸附参数（PRD §5.3.2）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EdgeDockSettings {
    pub enabled: bool,
    /// 已吸附到哪条边；None 表示当前未吸附
    pub docked_edge: Option<ScreenEdge>,
    /// 感应条厚度（DIP）
    pub sensor_thickness: f32,
    /// 触边驻留多久滑出（毫秒）
    pub reveal_delay_ms: u64,
    /// 离开面板多久收回（毫秒）
    pub conceal_delay_ms: u64,
}

impl Default for EdgeDockSettings {
    fn default() -> Self {
        EdgeDockSettings {
            enabled: false,
            docked_edge: None,
            sensor_thickness: 3.0,
            reveal_delay_ms: 150,
            conceal_delay_ms: 300,
        }
    }
}

/// 面板几何记忆（PRD §5.1.1：显示器 + 相对工作区比例）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PanelGeometry {
    /// 显示器稳定标识（Windows 用设备名，如 `\\.\DISPLAY1`）
    pub monitor_key: Option<String>,
    /// 相对工作区的左上角比例 [0,1]
    pub x_ratio: f32,
    pub y_ratio: f32,
    /// 尺寸以 DIP 存储（DPI 无关）
    pub width: f32,
    pub height: f32,
}

impl Default for PanelGeometry {
    fn default() -> Self {
        PanelGeometry {
            monitor_key: None,
            x_ratio: 0.5,
            y_ratio: 0.4,
            width: crate::model::theme::tokens::PANEL_DEFAULT.0,
            height: crate::model::theme::tokens::PANEL_DEFAULT.1,
        }
    }
}

/// 外观分页设置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppearanceSettings {
    pub mode: AppearanceMode,
    pub theme: ThemeId,
    /// 首选材质；实际生效走 [`BackdropMaterial::fallback_chain`]
    pub material: BackdropMaterial,
    /// 不透明度滑杆 0.60–1.00（PRD §5.7.2）
    pub opacity: f32,
    pub icon_size: IconSize,
    pub name_position: NamePosition,
    pub layout: LayoutDirection,
    /// 强调色：None = 跟随系统
    pub accent_override: Option<String>,
    /// 遵循系统动画开关（`SPI_GETCLIENTAREAANIMATION`）
    pub respect_system_animation: bool,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        AppearanceSettings {
            mode: AppearanceMode::default(),
            theme: ThemeId::default(),
            material: BackdropMaterial::Mica,
            opacity: 0.95,
            icon_size: IconSize::default(),
            name_position: NamePosition::default(),
            layout: LayoutDirection::default(),
            accent_override: None,
            respect_system_animation: true,
        }
    }
}

impl AppearanceSettings {
    /// PRD §5.7.2：不透明度滑杆范围 60–100%。
    pub const OPACITY_MIN: f32 = 0.60;
    pub const OPACITY_MAX: f32 = 1.00;

    pub fn clamped_opacity(&self) -> f32 {
        self.opacity.clamp(Self::OPACITY_MIN, Self::OPACITY_MAX)
    }
}

/// 呼出与热键分页设置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SummonSettings {
    pub hotkey: Hotkey,
    /// 直接进搜索态的独立热键（PRD §13 建议加项）
    pub search_hotkey: Option<Hotkey>,
    pub monitor_strategy: MonitorStrategy,
    pub fullscreen_strategy: FullscreenStrategy,
    pub edge_dock: EdgeDockSettings,
    /// 置顶
    pub always_on_top: bool,
    /// Pin the open launcher: remain above other windows and suppress automatic hiding.
    pub pinned: bool,
    /// 启动项目后自动隐藏（默认开，PRD §5.1.5）
    pub hide_after_launch: bool,
    /// 失焦即隐藏（默认开，可关）
    pub hide_on_blur: bool,
    /// Standalone Rolan launcher badge; independent of the MSTSC controller.
    pub desktop_entry: bool,
    /// Physical origin; clamped on display/DPI changes.
    pub desktop_entry_position: Option<(i32,i32)>,
}

impl Default for SummonSettings {
    fn default() -> Self {
        SummonSettings {
            hotkey: Hotkey::default_summon(),
            search_hotkey: None,
            monitor_strategy: MonitorStrategy::default(),
            fullscreen_strategy: FullscreenStrategy::default(),
            edge_dock: EdgeDockSettings::default(),
            always_on_top: true,
            pinned: false,
            hide_after_launch: true,
            hide_on_blur: true,
            desktop_entry:true,
            desktop_entry_position:None,
        }
    }
}

/// 搜索分页设置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchSettings {
    /// 拼音搜索总开关
    pub pinyin_enabled: bool,
    /// 多音字变体上限，防组合爆炸（PRD §5.4.2）
    pub max_pinyin_variants: usize,
    /// 同时搜索已安装应用（默认开，PRD §5.4.3）
    pub search_installed_apps: bool,
    /// `>` 命令使用的终端
    pub terminal: TerminalKind,
    /// `>` 命令执行前二次确认（默认关，PRD §5.4.4）
    pub confirm_before_command: bool,
}

impl Default for SearchSettings {
    fn default() -> Self {
        SearchSettings {
            pinyin_enabled: true,
            max_pinyin_variants: 64,
            search_installed_apps: true,
            terminal: TerminalKind::default(),
            confirm_before_command: true,
        }
    }
}

/// 通用分页设置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralSettings {
    pub layout_locked: bool,
    pub compact: bool,
    pub command_mode: bool,
    /// 开机自启（PRD §5.11.3）
    pub launch_at_login: bool,
    /// 以管理员身份随 Windows 启动（走任务计划程序，PRD §5.3.7）
    pub elevated_autostart: bool,
    /// 隐藏时锁定，需 Windows Hello / PIN（PRD §5.7.4）
    pub lock_when_hidden: bool,
    /// 防截屏（PRD §5.7.5）
    pub exclude_from_capture: bool,
    /// 允许联网抓取网址 favicon（唯一外网请求，可关）
    pub fetch_favicons: bool,
    /// 便携模式：数据放程序目录（PRD §5.8.1）
    pub portable_mode: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        GeneralSettings {
            layout_locked:false,compact:false,command_mode:false,
            launch_at_login: true,
            elevated_autostart: false,
            lock_when_hidden: false,
            exclude_from_capture: false,
            fetch_favicons: false,
            portable_mode: false,
        }
    }
}

/// 全部设置。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub general: GeneralSettings,
    pub appearance: AppearanceSettings,
    pub summon: SummonSettings,
    pub search: SearchSettings,
    pub panel: PanelGeometry,
    /// 首次引导是否已完成（PRD §5.11.1）
    pub onboarding_done: bool,
}

/// 设置页分类标签（PRD §5.11.2 六个分页）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Appearance,
    Activation,
    Search,
    Data,
    About,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 6] = [
        SettingsTab::General,
        SettingsTab::Appearance,
        SettingsTab::Activation,
        SettingsTab::Search,
        SettingsTab::Data,
        SettingsTab::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            SettingsTab::General => "通用",
            SettingsTab::Appearance => "外观",
            SettingsTab::Activation => "呼出与热键",
            SettingsTab::Search => "搜索",
            SettingsTab::Data => "数据",
            SettingsTab::About => "关于",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            SettingsTab::General => "settings",
            SettingsTab::Appearance => "paint",
            SettingsTab::Activation => "keyboard",
            SettingsTab::Search => "search",
            SettingsTab::Data => "folder",
            SettingsTab::About => "info",
        }
    }
}

/// 设置页可单测的选择动作（主题 / 尺寸 / 名称位置等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsChoice {
    Theme(ThemeId),
    IconSize(IconSize),
    NamePosition(NamePosition),
    Material(BackdropMaterial),
    Fullscreen(FullscreenStrategy),
    Monitor(MonitorStrategy),
    Terminal(TerminalKind),
    LaunchAtLogin(bool),
    ElevatedAutostart(bool),
    LockWhenHidden(bool),
    ExcludeFromCapture(bool),
    FetchFavicons(bool),
    PinyinEnabled(bool),
    SearchInstalledApps(bool),
    HideAfterLaunch(bool),
    HideOnBlur(bool),
    EdgeDockEnabled(bool),
}

impl SettingsChoice {
    /// 把选择写进设置。返回是否实际变更。
    pub fn apply(self, settings: &mut Settings) -> bool {
        let before = settings.clone();
        match self {
            SettingsChoice::Theme(v) => settings.appearance.theme = v,
            SettingsChoice::IconSize(v) => settings.appearance.icon_size = v,
            SettingsChoice::NamePosition(v) => settings.appearance.name_position = v,
            SettingsChoice::Material(v) => settings.appearance.material = v,
            SettingsChoice::Fullscreen(v) => settings.summon.fullscreen_strategy = v,
            SettingsChoice::Monitor(v) => settings.summon.monitor_strategy = v,
            SettingsChoice::Terminal(v) => settings.search.terminal = v,
            SettingsChoice::LaunchAtLogin(v) => settings.general.launch_at_login = v,
            SettingsChoice::ElevatedAutostart(v) => settings.general.elevated_autostart = v,
            SettingsChoice::LockWhenHidden(v) => settings.general.lock_when_hidden = v,
            SettingsChoice::ExcludeFromCapture(v) => settings.general.exclude_from_capture = v,
            SettingsChoice::FetchFavicons(v) => settings.general.fetch_favicons = v,
            SettingsChoice::PinyinEnabled(v) => settings.search.pinyin_enabled = v,
            SettingsChoice::SearchInstalledApps(v) => settings.search.search_installed_apps = v,
            SettingsChoice::HideAfterLaunch(v) => settings.summon.hide_after_launch = v,
            SettingsChoice::HideOnBlur(v) => settings.summon.hide_on_blur = v,
            SettingsChoice::EdgeDockEnabled(v) => settings.summon.edge_dock.enabled = v,
        }
        *settings != before
    }
}

/// 设置行归属的分类（表驱动断言用）。
pub fn settings_row_tab(row_id: &str) -> Option<SettingsTab> {
    match row_id {
        "launch_at_login"
        | "elevated_autostart"
        | "lock_when_hidden"
        | "exclude_from_capture"
        | "fetch_favicons" => Some(SettingsTab::General),
        "theme" | "icon_size" | "name_position" | "material" | "opacity" => {
            Some(SettingsTab::Appearance)
        }
        "hotkey_list"
        | "hide_after_launch"
        | "hide_on_blur"
        | "desktop_entry"
        | "edge_dock"
        | "fullscreen"
        | "monitor"
        | "edge_params" => Some(SettingsTab::Activation),
        "pinyin" | "search_installed" | "terminal" | "ranking" => Some(SettingsTab::Search),
        "open_data_dir"
        | "import_installed"
        | "export_data"
        | "import_merge"
        | "import_overwrite"
        | "restore_snapshot"
        | "manage_hotkeys"
        | "clear_hotkeys"
        | "save_now"
        | "capabilities" => Some(SettingsTab::Data),
        "version" | "about" => Some(SettingsTab::About),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_prd() {
        let s = Settings::default();
        assert_eq!(s.summon.hotkey, Hotkey::default_summon());
        assert!(!s.summon.pinned, "旧配置默认不进入固定面板状态");
        assert!(s.summon.hide_after_launch, "启动后自动隐藏默认开");
        assert!(s.summon.hide_on_blur, "失焦即隐藏默认开");
        assert!(!s.summon.edge_dock.enabled, "贴边是 P1，默认关");
        assert!(s.search.pinyin_enabled);
        assert!(s.search.search_installed_apps, "同时搜索已安装应用默认开");
        assert!(s.search.confirm_before_command, "命令需要明确确认");
        assert!(s.general.launch_at_login);
        assert!(!s.general.elevated_autostart, "提权模式默认关");
        assert!(!s.onboarding_done);
    }

    #[test]
    fn edge_dock_defaults_match_prd_timings() {
        let d = EdgeDockSettings::default();
        assert_eq!(d.sensor_thickness, 3.0);
        assert_eq!(d.reveal_delay_ms, 150);
        assert_eq!(d.conceal_delay_ms, 300);
    }

    #[test]
    fn opacity_is_clamped_to_60_100() {
        let mut a = AppearanceSettings::default();
        a.opacity = 0.1;
        assert_eq!(a.clamped_opacity(), 0.60);
        a.opacity = 2.0;
        assert_eq!(a.clamped_opacity(), 1.00);
        a.opacity = 0.8;
        assert_eq!(a.clamped_opacity(), 0.8);
    }

    #[test]
    fn icon_size_pixel_request_scales_with_dpi() {
        assert_eq!(IconSize::Medium.dip(), 48.0);
        assert_eq!(IconSize::Medium.pixel_request(1.0), 48);
        assert_eq!(IconSize::Medium.pixel_request(1.5), 96);
        assert_eq!(IconSize::Medium.pixel_request(2.0), 96);
        assert_eq!(IconSize::Large.pixel_request(2.0), 128);
        assert_eq!(IconSize::Large.pixel_request(4.0), 256);
        assert_eq!(IconSize::Small.pixel_request(1.0), 48);
    }

    #[test]
    fn settings_survive_json_round_trip() {
        let mut s = Settings::default();
        s.appearance.theme = ThemeId::Bamboo;
        s.summon.hotkey = Hotkey::parse("Ctrl+Alt+Space").unwrap();
        s.summon.edge_dock.docked_edge = Some(ScreenEdge::Right);
        let json = serde_json::to_string_pretty(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(s, back);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        // 老版本配置文件缺字段时不能报错（PRD §6 稳定性）
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Settings::default());
        let s: Settings = serde_json::from_str(r#"{"search":{"pinyinEnabled":false}}"#).unwrap();
        assert!(!s.search.pinyin_enabled);
        assert!(s.search.search_installed_apps, "未提供的字段仍用默认值");
    }

    #[test]
    fn panel_geometry_defaults_to_720x460() {
        let p = PanelGeometry::default();
        assert_eq!((p.width, p.height), (720.0, 460.0));
    }

    #[test]
    fn settings_tabs_are_ordered_and_titled() {
        assert_eq!(SettingsTab::ALL.len(), 6);
        assert_eq!(SettingsTab::ALL[0], SettingsTab::General);
        assert_eq!(SettingsTab::ALL[5], SettingsTab::About);
        for tab in SettingsTab::ALL {
            assert!(!tab.title().is_empty());
            assert!(!tab.icon_name().is_empty());
        }
    }

    #[test]
    fn every_known_settings_row_belongs_to_exactly_one_tab() {
        let rows = [
            "launch_at_login",
            "elevated_autostart",
            "lock_when_hidden",
            "exclude_from_capture",
            "fetch_favicons",
            "theme",
            "icon_size",
            "name_position",
            "material",
            "opacity",
            "hotkey_list",
            "hide_after_launch",
            "hide_on_blur",
            "edge_dock",
            "fullscreen",
            "monitor",
            "edge_params",
            "pinyin",
            "search_installed",
            "terminal",
            "ranking",
            "open_data_dir",
            "import_installed",
            "export_data",
            "import_merge",
            "import_overwrite",
            "restore_snapshot",
            "manage_hotkeys",
            "clear_hotkeys",
            "save_now",
            "capabilities",
            "version",
            "about",
        ];
        for row in rows {
            assert!(
                settings_row_tab(row).is_some(),
                "row {row} has no tab"
            );
        }
        assert!(settings_row_tab("no_such_row").is_none());
    }

    #[test]
    fn settings_choice_apply_mutates_fields() {
        let mut s = Settings::default();
        assert!(SettingsChoice::Theme(ThemeId::Bamboo).apply(&mut s));
        assert_eq!(s.appearance.theme, ThemeId::Bamboo);
        assert!(!SettingsChoice::Theme(ThemeId::Bamboo).apply(&mut s));
        assert!(SettingsChoice::IconSize(IconSize::Large).apply(&mut s));
        assert_eq!(s.appearance.icon_size, IconSize::Large);
        assert!(SettingsChoice::HideAfterLaunch(false).apply(&mut s));
        assert!(!s.summon.hide_after_launch);
        assert!(SettingsChoice::PinyinEnabled(false).apply(&mut s));
        assert!(!s.search.pinyin_enabled);
    }
}
