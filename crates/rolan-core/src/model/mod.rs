//! 数据模型。JSON schema 与 macOS 版共用（附录 B）。

pub mod database;
pub mod group;
pub mod hotkey;
pub mod id;
pub mod item;
pub mod settings;
pub mod theme;

pub use database::{Database, Platform, SCHEMA_VERSION};
pub use group::{Group, SOFT_LIMIT_PER_GROUP, SOFT_LIMIT_TOTAL};
pub use hotkey::{Hotkey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN};
pub use id::Id;
pub use item::{
    FileTrack, FolderMode, Item, ItemKind, LaunchOptions, LinkState, SystemAction, Usage,
    WindowState,
};
pub use settings::{
    AppearanceSettings, EdgeDockSettings, FullscreenStrategy, GeneralSettings, IconSize,
    LayoutDirection, MonitorStrategy, NamePosition, PanelGeometry, ScreenEdge, SearchSettings,
    Settings, SettingsChoice, SettingsTab, SummonSettings, TerminalKind, settings_row_tab,
};
pub use theme::{
    Appearance, AppearanceMode, BackdropMaterial, Palette, Theme, ThemeId, tokens,
};
