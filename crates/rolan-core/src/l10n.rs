//! 本地化（PRD §6）。
//!
//! 只做简体中文，但保留 macOS 版 `L10n.t(zh, en)` 的双语内联结构，
//! 以便将来补英文（当前英文串可与中文相同）。

/// 界面语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Zh,
    En,
}

/// 当前语言。自用版固定简体中文。
pub fn current() -> Lang {
    Lang::Zh
}

/// 双语内联取串。
pub fn t(zh: &'static str, en: &'static str) -> &'static str {
    match current() {
        Lang::Zh => zh,
        Lang::En => {
            if en.is_empty() {
                zh
            } else {
                en
            }
        }
    }
}

/// 常用固定串。集中放这里，避免散落在 UI 层。
pub mod s {
    use super::t;

    pub fn app_name() -> &'static str {
        "Rolan"
    }
    pub fn empty_hint() -> &'static str {
        t("把应用拖到这里", "Drop apps here")
    }
    pub fn import_installed() -> &'static str {
        t("导入已安装应用", "Import installed apps")
    }
    pub fn search_placeholder() -> &'static str {
        t("搜索项目，输入 > 执行命令", "Search, type > to run a command")
    }
    pub fn locked_hint() -> &'static str {
        t("已锁定，需验证后查看", "Locked, verification required")
    }
    pub fn new_group() -> &'static str {
        t("新建分组", "New group")
    }
    pub fn rename() -> &'static str {
        t("重命名", "Rename")
    }
    pub fn delete() -> &'static str {
        t("删除", "Delete")
    }
    pub fn open() -> &'static str {
        t("打开", "Open")
    }
    pub fn run_as_admin() -> &'static str {
        t("以管理员身份运行", "Run as administrator")
    }
    pub fn reveal_in_explorer() -> &'static str {
        t("打开文件所在位置", "Open file location")
    }
    pub fn change_icon() -> &'static str {
        t("更换图标", "Change icon")
    }
    pub fn set_hotkey() -> &'static str {
        t("设置热键", "Set hotkey")
    }
    pub fn move_to_group() -> &'static str {
        t("移动到分组", "Move to group")
    }
    pub fn copy_path() -> &'static str {
        t("复制路径", "Copy path")
    }
    pub fn relocate() -> &'static str {
        t("重新定位", "Relocate")
    }
    pub fn broken_link() -> &'static str {
        t("目标已失效", "Target missing")
    }
    pub fn settings() -> &'static str {
        t("设置", "Settings")
    }
    pub fn open_data_dir() -> &'static str {
        t("打开数据目录", "Open data folder")
    }
    pub fn restart() -> &'static str {
        t("重启", "Restart")
    }
    pub fn quit() -> &'static str {
        t("退出", "Quit")
    }
    pub fn export_data() -> &'static str {
        t("导出数据…", "Export data…")
    }
    pub fn import_data_merge() -> &'static str {
        t("导入数据（合并）…", "Import data (merge)…")
    }
    pub fn import_data_overwrite() -> &'static str {
        t("导入数据（覆盖）…", "Import data (overwrite)…")
    }
    pub fn restore_snapshot() -> &'static str {
        t("从快照恢复…", "Restore from snapshot…")
    }
    pub fn manage_hotkeys() -> &'static str {
        t("管理单项热键…", "Manage item hotkeys…")
    }
    pub fn clear_all_hotkeys() -> &'static str {
        t("清除全部单项热键", "Clear all item hotkeys")
    }
    pub fn save() -> &'static str {
        t("保存", "Save")
    }
    pub fn cancel() -> &'static str {
        t("取消", "Cancel")
    }
    pub fn pick_emoji() -> &'static str {
        t("设置分组图标", "Set group emoji")
    }
    /// 排序模式浮动提示。`is_mac` 决定修饰键文案（⌘ / Alt）。
    pub fn reorder_hint(is_mac: bool) -> &'static str {
        if is_mac {
            t(
                "按住 ⌘ 拖动图标可排序，拖到组签移到其它分组",
                "Hold ⌘ and drag icons to reorder; drop on a tab to move groups",
            )
        } else {
            t(
                "按住 Alt 拖动图标可排序，拖到组签移到其它分组",
                "Hold Alt and drag icons to reorder; drop on a tab to move groups",
            )
        }
    }
    pub fn browse_hint(is_mac: bool) -> &'static str {
        if is_mac {
            t("按住 ⌘ 进入排序模式 · 直接键入以搜索", "Hold ⌘ to reorder · type to search")
        } else {
            t("长按 Alt 进入排序模式 · 直接键入以搜索", "Hold Alt to reorder · type to search")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zh_is_the_default_and_only_language() {
        assert_eq!(current(), Lang::Zh);
        assert_eq!(t("中文", "English"), "中文");
    }

    #[test]
    fn common_strings_are_non_empty() {
        let all = [
            s::app_name(),
            s::empty_hint(),
            s::import_installed(),
            s::search_placeholder(),
            s::locked_hint(),
            s::new_group(),
            s::rename(),
            s::delete(),
            s::open(),
            s::run_as_admin(),
            s::reveal_in_explorer(),
            s::change_icon(),
            s::set_hotkey(),
            s::move_to_group(),
            s::copy_path(),
            s::relocate(),
            s::broken_link(),
            s::settings(),
            s::open_data_dir(),
            s::restart(),
            s::quit(),
            s::export_data(),
            s::import_data_merge(),
            s::import_data_overwrite(),
            s::restore_snapshot(),
            s::manage_hotkeys(),
            s::clear_all_hotkeys(),
            s::save(),
            s::cancel(),
            s::pick_emoji(),
            s::reorder_hint(true),
            s::reorder_hint(false),
            s::browse_hint(true),
            s::browse_hint(false),
        ];
        for v in all {
            assert!(!v.is_empty());
        }
    }

    #[test]
    fn reorder_hint_mentions_platform_modifier() {
        assert!(s::reorder_hint(true).contains('⌘'));
        assert!(s::reorder_hint(false).contains("Alt"));
        assert!(!s::reorder_hint(true).contains("Alt"));
    }
}
