// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 项目录入（PRD §5.2.2）：把"用户拖进来 / 选中 / 粘贴的东西"变成一个 [`Item`]。
//!
//! 覆盖：
//! - a) 从资源管理器 / 桌面 / 开始菜单拖拽（`.lnk` 需交由平台层解析出真实目标）
//! - b) `+` 按钮的文件选择器结果
//! - d) 从浏览器地址栏拖 URL、或面板内 Ctrl+V 粘贴 URL 自动识别为网址项目
//! - e) 含 `%USERPROFILE%` 等环境变量的路径展开后存储，并保留原始串用于显示
//!
//! 这里全部是纯字符串逻辑，因此 `.lnk` 之外的分类判断都能在任意平台单测。
//!
//! **注意**：不能用 `std::path::Path` 来切 Windows 路径 —— 在类 Unix 宿主上
//! `\` 不算分隔符，`C:\a\b.exe` 会被当成一个文件名。本模块因此自带
//! 同时识别 `\` 与 `/` 的 basename / 扩展名解析。

use crate::model::{Item, ItemKind};

/// 脚本类扩展名（PRD §5.2.1-6）。
const SCRIPT_EXTENSIONS: &[&str] = &["bat", "cmd", "ps1", "vbs", "js", "wsf", "sh"];
/// 可执行扩展名（含 macOS `.app` 包）。
const EXECUTABLE_EXTENSIONS: &[&str] = &["exe", "com", "msc", "cpl", "app"];
/// 同时支持 Windows 与 POSIX 分隔符。
const SEPARATORS: [char; 2] = ['\\', '/'];

/// 取路径最后一段（同时识别 `\` 与 `/`）。
pub fn base_name(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches(SEPARATORS);
    match trimmed.rsplit(SEPARATORS).next() {
        Some(name) if !name.is_empty() => name,
        _ => trimmed,
    }
}

/// 取路径最后一段去掉扩展名的部分。
pub fn base_stem(path: &str) -> &str {
    let name = base_name(path);
    match name.rsplit_once('.') {
        // 隐藏文件（`.gitignore`）整体保留
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// 取小写扩展名。
pub fn extension_of(path: &str) -> Option<String> {
    let name = base_name(path);
    name.rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        .map(|(_, ext)| ext.to_ascii_lowercase())
}

/// 一次录入的中间结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDraft {
    pub name: String,
    pub kind: ItemKind,
    /// 已展开环境变量的目标
    pub target: String,
    /// 原始未展开串（仅在与 `target` 不同时保留）
    pub raw_target: Option<String>,
}

impl ItemDraft {
    /// 转成正式项目。
    pub fn into_item(self) -> Item {
        let mut item = Item::new(self.name, self.kind, self.target);
        item.raw_target = self.raw_target;
        item
    }
}

/// 判断一段文本是否是 http/https 网址（PRD §5.2.2d）。
pub fn is_url(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.contains(char::is_whitespace) {
        return false;
    }
    let lowered = trimmed.to_ascii_lowercase();
    (lowered.starts_with("http://") || lowered.starts_with("https://"))
        && trimmed.len() > "https://".len()
}

/// 判断一段文本是否是 Shell URI（`ms-settings:` / `shell:` 等，PRD §5.2.1-8）。
pub fn is_shell_uri(text: &str) -> bool {
    let trimmed = text.trim().to_ascii_lowercase();
    trimmed.starts_with("ms-settings:")
        || trimmed.starts_with("shell:")
        || trimmed.starts_with("ms-screenclip:")
        || trimmed.starts_with("control:")
}

/// 是否看起来是 `.lnk` 快捷方式（必须交给平台层用 `IShellLink` 解析）。
pub fn is_shortcut(path: &str) -> bool {
    has_extension(path, &["lnk"])
}

/// 是否看起来是 AUMID（`包家族名!应用Id`，PRD 附录 C）。
pub fn is_aumid(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.contains('!')
        && !trimmed.contains(':')
        && !trimmed.contains('/')
        && !trimmed.contains('\\')
        && !trimmed.contains(char::is_whitespace)
}

fn has_extension(path: &str, candidates: &[&str]) -> bool {
    match extension_of(path) {
        Some(ext) => candidates.contains(&ext.as_str()),
        None => false,
    }
}

/// 由路径推导项目类型。
///
/// `is_dir` 由调用方提供（磁盘探测结果）；拿不到时传 `None`，
/// 此时按"有扩展名即文件"的启发式判断。
pub fn classify_path(path: &str, is_dir: Option<bool>) -> ItemKind {
    // .app 在 macOS 上是目录包，但语义上是应用
    if has_extension(path, &["app"]) {
        return ItemKind::App;
    }
    if let Some(true) = is_dir {
        return ItemKind::Folder;
    }
    if has_extension(path, SCRIPT_EXTENSIONS) {
        return ItemKind::Script;
    }
    if has_extension(path, EXECUTABLE_EXTENSIONS) {
        return ItemKind::App;
    }
    if is_dir == Some(false) {
        return ItemKind::File;
    }
    // 无磁盘信息：没有扩展名的更像目录
    if extension_of(path).is_none() {
        ItemKind::Folder
    } else {
        ItemKind::File
    }
}

/// 由目标串推导默认显示名。
pub fn display_name(target: &str, kind: ItemKind) -> String {
    let trimmed = target.trim();
    match kind {
        ItemKind::Url => host_or_target(trimmed),
        ItemKind::ShellUri => shell_uri_label(trimmed),
        ItemKind::UwpApp => trimmed
            .split('!')
            .next()
            .and_then(|family| family.split('_').next())
            .filter(|s| !s.is_empty())
            .unwrap_or(trimmed)
            .to_string(),
        // 目录保留完整最后一段（含 `.` 的目录名不该被截断）
        ItemKind::Folder => base_name(trimmed).to_string(),
        // macOS .app 包：basename 是 "Calculator.app"，显示名去掉后缀
        ItemKind::App if has_extension(trimmed, &["app"]) => {
            base_stem(trimmed).to_string()
        }
        _ => base_stem(trimmed).to_string(),
    }
}

fn host_or_target(url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    rest.split(['/', '?', '#'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(url)
        .to_string()
}

fn shell_uri_label(uri: &str) -> String {
    let tail = uri.split(':').nth(1).unwrap_or(uri);
    let tail = tail.trim_matches(['/', '\\']);
    if tail.is_empty() {
        uri.to_string()
    } else {
        tail.to_string()
    }
}

/// 从一段自由文本录入（拖入的 URL、粘贴板内容）。
///
/// 不是可识别目标时返回 None。
pub fn draft_from_text(text: &str) -> Option<ItemDraft> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_url(trimmed) {
        return Some(ItemDraft {
            name: display_name(trimmed, ItemKind::Url),
            kind: ItemKind::Url,
            target: trimmed.to_string(),
            raw_target: None,
        });
    }
    if is_shell_uri(trimmed) {
        return Some(ItemDraft {
            name: display_name(trimmed, ItemKind::ShellUri),
            kind: ItemKind::ShellUri,
            target: trimmed.to_string(),
            raw_target: None,
        });
    }
    if is_aumid(trimmed) {
        return Some(ItemDraft {
            name: display_name(trimmed, ItemKind::UwpApp),
            kind: ItemKind::UwpApp,
            target: trimmed.to_string(),
            raw_target: None,
        });
    }
    None
}

/// 从一个文件系统路径录入。
///
/// - `expanded`：已展开环境变量后的路径（平台层提供，回退平台可直接传原串）
/// - `is_dir`：磁盘探测结果，`None` 表示不确定
pub fn draft_from_path(original: &str, expanded: &str, is_dir: Option<bool>) -> Option<ItemDraft> {
    let original = original.trim();
    let expanded = expanded.trim();
    if expanded.is_empty() {
        return None;
    }
    let kind = classify_path(expanded, is_dir);
    Some(ItemDraft {
        name: display_name(expanded, kind),
        kind,
        target: expanded.to_string(),
        raw_target: (original != expanded).then(|| original.to_string()),
    })
}

/// 平台层解析 `.lnk` 后的结果转成 draft。
pub fn draft_from_shortcut(
    link_path: &str,
    resolved_target: &str,
    is_dir: Option<bool>,
) -> Option<ItemDraft> {
    let mut draft = draft_from_path(resolved_target, resolved_target, is_dir)?;
    // 显示名优先用快捷方式的名字（开始菜单里的名字通常更可读）
    let name = base_stem(link_path);
    if !name.is_empty() {
        draft.name = name.to_string();
    }
    Some(draft)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_name_handles_windows_and_posix_separators() {
        // 这是本模块存在的理由：类 Unix 宿主上 std::path 不认 `\`
        assert_eq!(base_name(r"C:\Program Files\App\app.exe"), "app.exe");
        assert_eq!(base_name("/usr/local/bin/tool"), "tool");
        assert_eq!(base_name(r"D:\我的 文档\"), "我的 文档");
        assert_eq!(base_name(r"D:\"), "D:");
        assert_eq!(base_name("plain"), "plain");
        assert_eq!(base_name("  spaced  "), "spaced");
    }

    #[test]
    fn base_stem_strips_only_the_last_extension() {
        assert_eq!(base_stem(r"C:\a\report.final.docx"), "report.final");
        assert_eq!(base_stem(r"C:\a\app.exe"), "app");
        assert_eq!(base_stem(r"C:\a\noext"), "noext");
        assert_eq!(base_stem(".gitignore"), ".gitignore", "隐藏文件整体保留");
    }

    #[test]
    fn extension_of_is_lowercased_and_separator_aware() {
        assert_eq!(extension_of(r"C:\a\App.EXE").as_deref(), Some("exe"));
        assert_eq!(extension_of(r"C:\dir.with.dots\file").as_deref(), None);
        assert_eq!(extension_of(".gitignore"), None);
        assert_eq!(extension_of(r"D:\a.ps1").as_deref(), Some("ps1"));
    }

    #[test]
    fn folder_with_dot_in_name_keeps_full_name() {
        let draft = draft_from_path(r"D:\v1.2.3", r"D:\v1.2.3", Some(true)).unwrap();
        assert_eq!(draft.kind, ItemKind::Folder);
        assert_eq!(draft.name, "v1.2.3");
    }

    #[test]
    fn url_detection() {
        assert!(is_url("https://github.com"));
        assert!(is_url("http://example.com/a/b?c=1"));
        assert!(is_url("HTTPS://Example.COM"));
        assert!(!is_url("https://"));
        assert!(!is_url("ftp://x.com"));
        assert!(!is_url(r"C:\Windows"));
        assert!(!is_url("https://a.com 还有别的"));
        assert!(!is_url(""));
    }

    #[test]
    fn shell_uri_detection() {
        assert!(is_shell_uri("ms-settings:bluetooth"));
        assert!(is_shell_uri("shell:RecycleBinFolder"));
        assert!(is_shell_uri("ms-screenclip:"));
        assert!(!is_shell_uri("https://x.com"));
        assert!(!is_shell_uri(r"C:\a.exe"));
    }

    #[test]
    fn aumid_detection() {
        assert!(is_aumid("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        assert!(!is_aumid(r"C:\path\app.exe"));
        assert!(!is_aumid("ms-settings:bluetooth"));
        assert!(!is_aumid("no bang here"));
    }

    #[test]
    fn shortcut_detection_is_case_insensitive() {
        assert!(is_shortcut(r"C:\Users\Public\Desktop\微信.lnk"));
        assert!(is_shortcut(r"C:\a.LNK"));
        assert!(!is_shortcut(r"C:\a.exe"));
    }

    #[test]
    fn classify_uses_disk_info_when_available() {
        assert_eq!(classify_path(r"D:\proj", Some(true)), ItemKind::Folder);
        assert_eq!(
            classify_path(r"D:\proj\readme", Some(false)),
            ItemKind::File
        );
        // 扩展名优先于"是文件"
        assert_eq!(classify_path(r"D:\a.exe", Some(false)), ItemKind::App);
        assert_eq!(classify_path(r"D:\a.ps1", Some(false)), ItemKind::Script);
    }

    #[test]
    fn classify_falls_back_to_extension_heuristic() {
        assert_eq!(classify_path(r"D:\proj", None), ItemKind::Folder);
        assert_eq!(classify_path(r"D:\a.docx", None), ItemKind::File);
        assert_eq!(classify_path(r"D:\a.bat", None), ItemKind::Script);
        assert_eq!(classify_path(r"C:\Windows\notepad.exe", None), ItemKind::App);
    }

    #[test]
    fn macos_app_bundle_is_app_and_name_strips_suffix() {
        // .app 在磁盘上是目录，但语义是应用
        assert_eq!(
            classify_path("/Applications/Calculator.app", Some(true)),
            ItemKind::App
        );
        assert_eq!(
            classify_path("/System/Applications/Calculator.app", None),
            ItemKind::App
        );
        assert_eq!(
            display_name("/Applications/Calculator.app", ItemKind::App),
            "Calculator"
        );
        let draft = draft_from_path(
            "/Applications/Beyond Compare.app",
            "/Applications/Beyond Compare.app",
            Some(true),
        )
        .unwrap();
        assert_eq!(draft.kind, ItemKind::App);
        assert_eq!(draft.name, "Beyond Compare");
    }

    #[test]
    fn display_names_are_human_readable() {
        assert_eq!(
            display_name(r"C:\Program Files\App\app.exe", ItemKind::App),
            "app"
        );
        assert_eq!(display_name(r"D:\我的 文档", ItemKind::Folder), "我的 文档");
        assert_eq!(display_name(r"D:\", ItemKind::Folder), "D:");
        assert_eq!(
            display_name("https://github.com/zed-industries", ItemKind::Url),
            "github.com"
        );
        assert_eq!(
            display_name("ms-settings:bluetooth", ItemKind::ShellUri),
            "bluetooth"
        );
        assert_eq!(
            display_name(
                "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
                ItemKind::UwpApp
            ),
            "Microsoft.WindowsCalculator"
        );
        assert_eq!(display_name(r"D:\report.docx", ItemKind::File), "report");
    }

    #[test]
    fn draft_from_pasted_url() {
        // PRD §5.2.2d：面板内 Ctrl+V 粘贴 URL 自动识别为网址项目
        let draft = draft_from_text("  https://github.com/zed-industries/zed  ").unwrap();
        assert_eq!(draft.kind, ItemKind::Url);
        assert_eq!(draft.name, "github.com");
        assert_eq!(draft.target, "https://github.com/zed-industries/zed");
        assert!(draft.raw_target.is_none());
    }

    #[test]
    fn draft_from_shell_uri_and_aumid() {
        let settings = draft_from_text("ms-settings:bluetooth").unwrap();
        assert_eq!(settings.kind, ItemKind::ShellUri);
        assert_eq!(settings.name, "bluetooth");

        let uwp = draft_from_text("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App").unwrap();
        assert_eq!(uwp.kind, ItemKind::UwpApp);
    }

    #[test]
    fn draft_from_text_rejects_garbage() {
        assert!(draft_from_text("").is_none());
        assert!(draft_from_text("   ").is_none());
        assert!(draft_from_text("这只是一段普通文字").is_none());
    }

    #[test]
    fn env_variable_path_keeps_original_for_display() {
        // PRD §5.2.2e：展开后存储，保留原始串用于显示
        let draft = draft_from_path(
            r"%USERPROFILE%\Documents",
            r"C:\Users\Public\Documents",
            Some(true),
        )
        .unwrap();
        assert_eq!(draft.target, r"C:\Users\Public\Documents");
        assert_eq!(draft.raw_target.as_deref(), Some(r"%USERPROFILE%\Documents"));
        assert_eq!(draft.name, "Documents");

        let item = draft.into_item();
        assert_eq!(item.subtitle(), r"%USERPROFILE%\Documents");
    }

    #[test]
    fn plain_path_has_no_raw_target() {
        let draft = draft_from_path(r"C:\Windows\notepad.exe", r"C:\Windows\notepad.exe", Some(false))
            .unwrap();
        assert!(draft.raw_target.is_none());
        assert_eq!(draft.kind, ItemKind::App);
        assert_eq!(draft.name, "notepad");
    }

    #[test]
    fn shortcut_draft_uses_link_name_and_real_target() {
        // PRD §5.2.2a：不能把 lnk 本身当目标，但显示名用 lnk 的名字
        let draft = draft_from_shortcut(
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\微信.lnk",
            r"C:\Program Files\Tencent\WeChat\WeChat.exe",
            Some(false),
        )
        .unwrap();
        assert_eq!(draft.name, "微信");
        assert_eq!(draft.kind, ItemKind::App);
        assert_eq!(draft.target, r"C:\Program Files\Tencent\WeChat\WeChat.exe");
        assert!(!draft.target.to_lowercase().ends_with(".lnk"));
    }

    #[test]
    fn draft_from_empty_path_is_rejected() {
        assert!(draft_from_path("", "", None).is_none());
        assert!(draft_from_path("  ", "   ", None).is_none());
    }

    #[test]
    fn drafts_become_valid_items() {
        let drafts = [
            draft_from_text("https://example.com").unwrap(),
            draft_from_path(r"C:\a.exe", r"C:\a.exe", Some(false)).unwrap(),
            draft_from_path(r"D:\dir", r"D:\dir", Some(true)).unwrap(),
        ];
        for draft in drafts {
            let kind = draft.kind;
            let item = draft.into_item();
            assert_eq!(item.kind, kind);
            assert!(!item.name.is_empty());
            assert!(!item.target.is_empty());
            assert!(item.created_at > 0);
        }
    }
}
