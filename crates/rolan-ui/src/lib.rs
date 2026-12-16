// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! # rolan-ui
//!
//! GPUI 界面层。面板、分组标签、图标网格、搜索、拖拽排序、设置全部在这里绘制。
//!
//! 分层原则：
//! - **状态与算法**在 [`rolan_core`]（`session` / `reorder` / `search` / `geometry`），
//!   所以拖拽让位、框选、搜索排序、DPI 换算都能在无 GUI 环境下单测；
//! - **系统能力**在 [`rolan_platform`]，UI 只通过 trait 调用；
//! - 本 crate 只负责“把状态画出来 + 把事件转成状态变更”。

pub mod actions;
pub mod app;
mod blur_hold;
pub mod editor;
pub mod field;
pub mod slider;
pub mod http;
pub mod icons;
pub mod input;
pub mod jobs;
pub mod render;
pub mod theme;
pub mod window;

pub use actions::{CONTEXT_PANEL, SHORTCUT_TABLE, bind_default_keys};
pub use app::{CellView, ContextMenu, MenuCommand, OnboardingStep, RolanApp, Screen, Toast};
pub use editor::{AppImportState, EditorField, ItemEditorState, GROUP_EMOJIS};
pub use http::FaviconHttpClient;
pub use icons::RolanAssets;
pub use theme::UiTheme;
pub use window::{panel_window_options, prepare_window};

mod textline;
