// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 面板内的动作与默认快捷键（PRD §8.4，已按 Windows 习惯重映射）。
//!
//! | 功能 | macOS | Windows / 本实现 |
//! | --- | --- | --- |
//! | 隐藏 | ESC | `escape` |
//! | 搜索结果直达 | ⌘1–9 | `ctrl-1` … `ctrl-9` |
//! | 新建分组 | ⌘N | `ctrl-n` |
//! | 打开设置 | ⌘, | `ctrl-,` |
//! | 进入排序模式 | 长按 ⌘ | 长按 `alt` |
//! | 多选 | ⌘ 点选 | `ctrl` 点选 + `shift` 范围选 |
//! | 删除项目 | Delete | `delete` |
//! | 重命名 | Enter | `f2` |

use gpui::{App, KeyBinding, actions};

/// 面板的按键上下文名。
pub const CONTEXT_PANEL: &str = "RolanPanel";

actions!(
    rolan,
    [
        /// 隐藏面板（ESC）
        HidePanel,
        /// 打开当前选中/首个结果
        Activate,
        /// 上移游标
        MoveUp,
        /// 下移游标
        MoveDown,
        /// 左移游标
        MoveLeft,
        /// 右移游标
        MoveRight,
        /// 上一个分组
        PreviousGroup,
        /// 下一个分组
        NextGroup,
        /// 新建分组
        NewGroup,
        /// 打开设置
        OpenSettings,
        /// 删除选中项目
        DeleteSelection,
        /// 重命名（F2）
        RenameSelection,
        /// 全选
        SelectAll,
        /// 退格（搜索框）
        Backspace,
        /// 粘贴（Ctrl+V 识别 URL）
        Paste,
        /// 复制选中项路径
        CopyPath,
        /// 清空搜索
        ClearSearch,
        /// 直达第 1–9 项
        Direct1,
        Direct2,
        Direct3,
        Direct4,
        Direct5,
        Direct6,
        Direct7,
        Direct8,
        Direct9,
    ]
);

/// 注册默认键位。
pub fn bind_default_keys(cx: &mut App) {
    let ctx = Some(CONTEXT_PANEL);
    cx.bind_keys([
        KeyBinding::new("escape", HidePanel, ctx),
        KeyBinding::new("escape", HidePanel, Some("RolanForm")),
        KeyBinding::new("enter", Activate, ctx),
        KeyBinding::new("up", MoveUp, ctx),
        KeyBinding::new("down", MoveDown, ctx),
        KeyBinding::new("left", MoveLeft, ctx),
        KeyBinding::new("right", MoveRight, ctx),
        KeyBinding::new("shift-tab", PreviousGroup, ctx),
        KeyBinding::new("tab", NextGroup, ctx),
        KeyBinding::new("ctrl-n", NewGroup, ctx),
        KeyBinding::new("ctrl-,", OpenSettings, ctx),
        KeyBinding::new("delete", DeleteSelection, ctx),
        KeyBinding::new("f2", RenameSelection, ctx),
        KeyBinding::new("ctrl-a", SelectAll, ctx),
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("ctrl-v", Paste, ctx),
        KeyBinding::new("ctrl-c", CopyPath, ctx),
        KeyBinding::new("ctrl-1", Direct1, ctx),
        KeyBinding::new("ctrl-2", Direct2, ctx),
        KeyBinding::new("ctrl-3", Direct3, ctx),
        KeyBinding::new("ctrl-4", Direct4, ctx),
        KeyBinding::new("ctrl-5", Direct5, ctx),
        KeyBinding::new("ctrl-6", Direct6, ctx),
        KeyBinding::new("ctrl-7", Direct7, ctx),
        KeyBinding::new("ctrl-8", Direct8, ctx),
        KeyBinding::new("ctrl-9", Direct9, ctx),
    ]);
}

/// PRD §8.4 的键位表，供设置页“呼出与热键”分页展示。
pub const SHORTCUT_TABLE: &[(&str, &str)] = &[
    ("隐藏", "Esc"),
    ("搜索", "直接键入"),
    ("搜索结果直达", "Ctrl+1–9"),
    ("新建分组", "Ctrl+N"),
    ("打开设置", "Ctrl+,"),
    ("进入排序模式", "长按 Alt"),
    ("多选", "Ctrl 点选 / Shift 范围选"),
    ("删除项目", "Delete"),
    ("重命名", "F2"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_table_matches_prd_defaults() {
        let map: std::collections::HashMap<_, _> = SHORTCUT_TABLE.iter().copied().collect();
        assert!(!map.contains_key("呼出 / 隐藏")); // rendered from the actual registered chord
        assert_eq!(map.get("搜索结果直达"), Some(&"Ctrl+1–9"));
        assert_eq!(map.get("进入排序模式"), Some(&"长按 Alt"));
        assert_eq!(map.get("重命名"), Some(&"F2"));
        // PRD 明确禁止 Ctrl+Space 作为默认呼出键
        assert!(!SHORTCUT_TABLE.iter().any(|(_, keys)| *keys == "Ctrl+Space"));
    }

    #[test]
    fn direct_action_count_covers_one_to_nine() {
        // 保证九个直达动作都存在（编译期即可验证类型存在）
        let _ = (
            Direct1, Direct2, Direct3, Direct4, Direct5, Direct6, Direct7, Direct8, Direct9,
        );
    }
}
