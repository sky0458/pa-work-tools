// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 已安装应用扫描（PRD §5.2.2c、§5.4.3、§7.2 “预计 300–500 行”的高风险项）。
//!
//! Windows 上扫描范围 = 全局开始菜单 + 用户开始菜单 + AppsFolder(UWP)，
//! 其中 `.lnk` 必须用 `IShellLink` 解析出真实目标，AppsFolder 提供 UWP 的 AUMID。
//! 同一应用的 lnk 与 UWP 双份需去重。

use rolan_core::model::{Item, ItemKind};

/// 扫描到的一个可启动应用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApp {
    pub name: String,
    /// Win32 为 exe 路径；UWP 为 AUMID
    pub target: String,
    pub kind: ItemKind,
    /// 来源快捷方式路径（若来自 `.lnk`），用于取图标与去重
    pub source_link: Option<String>,
    pub arguments: Option<String>,
    pub working_directory: Option<String>,
}

impl InstalledApp {
    pub fn win32(name: impl Into<String>, exe: impl Into<String>) -> Self {
        InstalledApp {
            name: name.into(),
            target: exe.into(),
            kind: ItemKind::App,
            source_link: None,
            arguments: None,
            working_directory: None,
        }
    }

    pub fn uwp(name: impl Into<String>, aumid: impl Into<String>) -> Self {
        InstalledApp {
            name: name.into(),
            target: aumid.into(),
            kind: ItemKind::UwpApp,
            source_link: None,
            arguments: None,
            working_directory: None,
        }
    }

    /// 转成面板项目。
    pub fn to_item(&self) -> Item {
        let mut item = Item::new(self.name.clone(), self.kind, self.target.clone());
        item.shortcut_icon = self.source_link.clone();
        item.launch.arguments = self.arguments.clone();
        item.launch.working_directory = self.working_directory.clone();
        item
    }

    /// Preserve distinctly parameterised entries; display names are not identities.
    pub fn dedup_key(&self) -> String {
        format!("{:?}\0{}\0{}\0{}",self.kind,self.target.to_lowercase(),
            self.arguments.as_deref().unwrap_or_default(),
            self.working_directory.as_deref().unwrap_or_default().to_lowercase())
    }
}

/// 应用扫描器。
pub trait AppScanner: Send {
    /// 扫描全部可启动应用。实现应做后台化 + 10 分钟内用缓存（PRD §6 性能）。
    fn scan(&self) -> Vec<InstalledApp>;

    /// 解析一个 `.lnk` 快捷方式（PRD §5.2.2a）。
    ///
    /// 默认返回 None（非 Windows 平台没有 `IShellLink`）。
    fn resolve_shortcut(&self, _path: &str) -> Option<InstalledApp> {
        None
    }
}

/// Remove exact duplicate targets, not unrelated shortcuts with the same caption.
pub fn dedup(apps: Vec<InstalledApp>) -> Vec<InstalledApp> {
    let mut seen = std::collections::HashSet::new();
    apps.into_iter().filter(|a| !a.name.trim().is_empty() && !a.target.trim().is_empty()
        && seen.insert(a.dedup_key())).collect()
}

/// 空实现。
#[derive(Debug)]
pub struct NoopAppScanner;

impl AppScanner for NoopAppScanner {
    fn scan(&self) -> Vec<InstalledApp> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_title_is_not_identity() {
        let apps = vec![
            InstalledApp::win32("微信", r"C:\WeChat\WeChat.exe"),
            InstalledApp::uwp("微信", "Tencent.WeChat_xxx!App"),
            InstalledApp::win32("记事本", r"C:\Windows\notepad.exe"),
        ];
        let out = dedup(apps);
        assert_eq!(out.len(), 3);
        let wechat = out.iter().find(|a| a.kind==ItemKind::UwpApp).unwrap();
        assert_eq!(wechat.kind, ItemKind::UwpApp);
        assert_eq!(wechat.target, "Tencent.WeChat_xxx!App");
    }

    #[test]
    fn dedup_is_case_insensitive_and_preserves_first_seen_order() {
        let apps = vec![
            InstalledApp::win32("Notepad", r"C:\a.exe"),
            InstalledApp::win32("Paint", r"C:\b.exe"),
            InstalledApp::win32("NOTEPAD", r"C:\A.exe"),
        ];
        let out = dedup(apps);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "Notepad");
        assert_eq!(out[1].name, "Paint");
    }

    #[test]
    fn arguments_distinguish_shortcuts() {
        let first = InstalledApp::win32("One", r"C:\A.exe");
        let mut second = first.clone(); second.arguments = Some("--view".into());
        assert_eq!(dedup(vec![first.clone(), second, first]).len(), 2);
    }

    #[test]
    fn dedup_drops_nameless_entries() {
        let apps = vec![
            InstalledApp::win32("  ", r"C:\a.exe"),
            InstalledApp::win32("正常", r"C:\b.exe"),
        ];
        assert_eq!(dedup(apps).len(), 1);
    }

    #[test]
    fn to_item_carries_launch_options() {
        let mut app = InstalledApp::win32("VS Code", r"C:\Code\Code.exe");
        app.arguments = Some("--new-window".into());
        app.working_directory = Some(r"C:\proj".into());
        let item = app.to_item();
        assert_eq!(item.kind, ItemKind::App);
        assert_eq!(item.name, "VS Code");
        assert_eq!(item.launch.arguments.as_deref(), Some("--new-window"));
        assert_eq!(item.launch.working_directory.as_deref(), Some(r"C:\proj"));
    }

    #[test]
    fn noop_scanner_returns_nothing() {
        assert!(NoopAppScanner.scan().is_empty());
    }
}
