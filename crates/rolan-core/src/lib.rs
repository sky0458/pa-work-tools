//! # rolan-core
//!
//! Rolan 的平台无关核心。**不依赖任何 UI 框架与系统 API**，因此可以在任意平台
//! 完整单测（PRD §10 M1：核心逻辑移植 + xUnit 语料 → 这里换成 Rust `#[test]`）。
//!
//! 模块地图：
//!
//! | 模块 | PRD 对应 |
//! | --- | --- |
//! | [`model`] | §5.1/§5.2/§5.7/§5.11 数据模型、附录 B schema |
//! | [`persist`] | §5.8 原子写 / 每日快照 / 导入导出 |
//! | [`search`] | §5.4 拼音搜索 |
//! | [`reorder`] | §5.1.3a 自绘拖拽排序几何 |
//! | [`geometry`] | §7.3 Per-Monitor DPI、工作区、贴边几何 |
//! | [`edgedock`] | §5.3.2 贴边吸附自动隐藏状态机 |
//! | [`cmdline`] | §7.3-3 CreateProcess 引号规则 |
//! | [`intake`] | §5.2.2 拖入/选择/粘贴 → 项目的分类与命名 |
//! | [`session`] | §5.1.3/§5.4/§5.7.4 面板交互状态（搜索/排序/多选/锁定） |
//! | [`textinput`] | 搜索框文本模型 + UTF-16 换算（中文输入法支持） |
//! | [`store`] | 应用状态与变更（组合根用） |
//! | [`l10n`] | §6 本地化（仅简体中文，保留双语结构） |

pub mod cmdline;
pub mod edgedock;
pub mod geometry;
pub mod intake;
pub mod l10n;
pub mod model;
pub mod persist;
pub mod reorder;
pub mod search;
pub mod session;
pub mod store;
pub mod textinput;

pub use model::{Database, Group, Id, Item, ItemKind, Settings};
pub use session::{MenuCommand, OnboardingStep, PanelMode, PanelSession, Visibility};
pub use edgedock::{DockAction, DockPhase, EdgeDockController};
pub use textinput::SearchInput;
pub use store::AppStore;

/// 当前 Unix 时间（秒）。
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 应用版本（来自 Cargo）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    #[test]
    fn now_unix_is_plausible() {
        // 2024-01-01 之后
        assert!(super::now_unix() > 1_704_067_200);
    }
}
