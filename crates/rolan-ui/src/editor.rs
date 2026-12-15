// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 项目编辑器 / 勾选导入 / 分组选择 的纯状态（PRD §5.1.3d、§5.2.2c、§5.2.4、§5.5）。
//!
//! 逻辑与 UI 框架解耦，便于单测；GPUI 层只负责渲染与把按键/点击写回这里。

use std::collections::BTreeSet;

use rolan_core::model::{
    FolderMode, Hotkey, Id, Item, ItemKind, LaunchOptions, WindowState,
};
use rolan_platform::InstalledApp;

/// 编辑器当前聚焦的字段（用于键盘输入路由）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditorField {
    #[default]
    Name,
    Target,
    Arguments,
    WorkingDirectory,
    OpenWith,
    Browser,
    Hotkey,
}

/// 项目编辑草稿（PRD §5.1.3d / §5.2.4）。
#[derive(Debug, Clone, PartialEq)]
pub struct ItemEditorState {
    pub item_id: Id,
    pub kind: ItemKind,
    pub name: String,
    pub target: String,
    pub arguments: String,
    pub working_directory: String,
    pub run_as_admin: bool,
    pub window_state: WindowState,
    pub open_with_path: String,
    pub browser_path: String,
    pub folder_mode: FolderMode,
    pub hotkey: Option<Hotkey>,
    pub custom_icon: Option<String>,
    pub is_broken: bool,
    pub focus: EditorField,
    /// 下一组按键将被记为热键
    pub capturing_hotkey: bool,
    pub error: Option<String>,
}

impl ItemEditorState {
    pub fn from_item(item: &Item) -> Self {
        ItemEditorState {
            item_id: item.id.clone(),
            kind: item.kind,
            name: item.name.clone(),
            target: item.raw_target.clone().unwrap_or_else(||item.target.clone()),
            arguments: item.launch.arguments.clone().unwrap_or_default(),
            working_directory: item.launch.working_directory.clone().unwrap_or_default(),
            run_as_admin: item.launch.run_as_admin,
            window_state: item.launch.window_state,
            open_with_path: item.launch.open_with_path.clone().unwrap_or_default(),
            browser_path: item.launch.browser_path.clone().unwrap_or_default(),
            folder_mode: item.launch.folder_mode,
            hotkey: item.hotkey,
            custom_icon: item.custom_icon.clone(),
            is_broken: item.is_broken(),
            focus: EditorField::Name,
            capturing_hotkey: false,
            error: None,
        }
    }

    /// 向当前聚焦字段追加字符（退格由 [`backspace`](Self::backspace) 处理）。
    pub fn type_char(&mut self, c: char) {
        if self.capturing_hotkey || c.is_control() {
            return;
        }
        match self.focus {
            EditorField::Name => self.name.push(c),
            EditorField::Target => self.target.push(c),
            EditorField::Arguments => self.arguments.push(c),
            EditorField::WorkingDirectory => self.working_directory.push(c),
            EditorField::OpenWith => self.open_with_path.push(c),
            EditorField::Browser => self.browser_path.push(c),
            EditorField::Hotkey => {}
        }
    }

    pub fn backspace(&mut self) {
        if self.capturing_hotkey {
            return;
        }
        match self.focus {
            EditorField::Target => { self.target.pop(); }
            EditorField::Name => {
                self.name.pop();
            }
            EditorField::Arguments => {
                self.arguments.pop();
            }
            EditorField::WorkingDirectory => {
                self.working_directory.pop();
            }
            EditorField::OpenWith => {
                self.open_with_path.pop();
            }
            EditorField::Browser => {
                self.browser_path.pop();
            }
            EditorField::Hotkey => {}
        }
    }

    /// 写入捕获到的热键；非法组合写入 error 并返回 false。
    pub fn set_captured_hotkey(&mut self, hotkey: Hotkey) -> bool {
        self.capturing_hotkey = false;
        if let Some(reason) = hotkey.registration_error() {
            self.error = Some(format!("{reason}。原快捷键未更改"));
            return false;
        }
        self.hotkey = Some(hotkey);
        self.error = None;
        true
    }

    pub fn clear_hotkey(&mut self) {
        self.hotkey = None;
        self.capturing_hotkey = false;
        self.error = None;
    }

    /// 校验后生成可写回 Item 的字段补丁。
    pub fn validate(&mut self) -> bool {
        let name = self.name.trim();
        if name.is_empty() {
            self.error = Some("名称不能为空".into());
            return false;
        }
        self.name = name.to_string();
        self.target=self.target.trim().to_owned();
        if self.kind!=ItemKind::SystemAction && (self.target.is_empty() || self.target.chars().any(char::is_control)) {
            self.error=Some("请输入有效目标".into());return false;
        }
        if self.kind==ItemKind::Url && !url::Url::parse(&self.target).is_ok_and(|u|matches!(u.scheme(),"http"|"https") && u.host().is_some() && u.username().is_empty() && u.password().is_none()) {
            self.error=Some("请输入不含凭据的 HTTP(S) 网址".into());return false;
        }
        if self.kind==ItemKind::ShellUri && !rolan_core::intake::is_shell_uri(&self.target){
            self.error=Some("请输入可识别的系统位置".into());return false;
        }
        self.error = None;
        true
    }

    /// 应用到 Item（不处理热键冲突；调用方用 store.set_item_hotkey）。
    pub fn apply_to_item(&self, item: &mut Item) {
        item.name = self.name.trim().to_string();
        item.custom_icon = self.custom_icon.clone();
        item.launch = LaunchOptions {
            arguments: nonempty(self.arguments.trim()),
            working_directory: nonempty(self.working_directory.trim()),
            run_as_admin: self.run_as_admin,
            window_state: self.window_state,
            open_with_path: nonempty(self.open_with_path.trim()),
            browser_path: nonempty(self.browser_path.trim()),
            folder_mode: self.folder_mode,
        };
        let original=item.raw_target.as_deref().unwrap_or(&item.target);
        if original!=self.target && !matches!(self.kind,ItemKind::SystemAction|ItemKind::UwpApp){
            item.raw_target=(self.kind.is_filesystem() && self.target.contains('%')).then(||self.target.clone());
            item.target=self.target.clone();
            item.file_id=None;
            item.link_state=rolan_core::model::LinkState::Ok;
        }
        item.hotkey = self.hotkey;
    }

    pub fn supports_admin(&self) -> bool {
        matches!(
            self.kind,
            ItemKind::App | ItemKind::File | ItemKind::Script | ItemKind::ShellUri
        )
    }

    pub fn supports_folder_mode(&self) -> bool {
        self.kind == ItemKind::Folder
    }

    pub fn supports_browser(&self) -> bool {
        self.kind == ItemKind::Url
    }
}

fn nonempty(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// 勾选导入已安装应用（PRD §5.2.2c）。
#[derive(Debug, Clone)]
pub struct AppImportState {
    pub apps: Vec<InstalledApp>,
    pub selected: BTreeSet<usize>,
    pub filter: String,
}

impl AppImportState {
    pub fn new(apps: Vec<InstalledApp>) -> Self {
        AppImportState {
            apps,
            selected: BTreeSet::new(),
            filter: String::new(),
        }
    }

    /// 过滤后的 (原始下标, app) 列表。
    pub fn filtered(&self) -> Vec<(usize, &InstalledApp)> {
        let q = self.filter.trim().to_lowercase();
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                if q.is_empty() {
                    true
                } else {
                    a.name.to_lowercase().contains(&q) || a.target.to_lowercase().contains(&q)
                }
            })
            .collect()
    }

    pub fn toggle(&mut self, index: usize) {
        if index >= self.apps.len() {
            return;
        }
        if !self.selected.insert(index) {
            self.selected.remove(&index);
        }
    }

    pub fn select_all_filtered(&mut self) {
        let indices: Vec<usize> = self.filtered().into_iter().map(|(i, _)| i).collect();
        for i in indices {
            self.selected.insert(i);
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    /// 取出已勾选应用（保持 apps 原序）。
    pub fn take_selected(&self) -> Vec<InstalledApp> {
        self.selected
            .iter()
            .filter_map(|i| self.apps.get(*i).cloned())
            .collect()
    }

    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }
}

/// 常用分组 emoji（PRD §5.1.2，Segoe UI Emoji 直接可用）。
pub const GROUP_EMOJIS: &[&str] = &[
    "⭐", "🚀", "💼", "🎮", "🎵", "📷", "📁", "🛠", "🌐", "📝", "💬", "🔒", "🎨", "📊", "🧩",
    "⚡", "🏠", "📦", "🔧", "💡", "🎯", "📚", "🖥", "☁", "🔥",
];

/// 从键事件拼出 Hotkey（Windows vk 近似映射，用于编辑器捕获）。
pub fn hotkey_from_keystroke(
    key: &str,
    control: bool,
    alt: bool,
    shift: bool,
    meta: bool,
) -> Option<Hotkey> {
    let mut modifiers = 0u32;
    if control {
        modifiers |= rolan_core::model::MOD_CONTROL;
    }
    if alt {
        modifiers |= rolan_core::model::MOD_ALT;
    }
    if shift {
        modifiers |= rolan_core::model::MOD_SHIFT;
    }
    if meta {
        modifiers |= rolan_core::model::MOD_WIN;
    }
    let vk = vk_from_key_name(key)?;
    let hk = Hotkey::new(modifiers, vk);
    // Even bare F12 should show the debugger reservation instead of waiting silently.
    (hk.is_valid() || vk == rolan_core::model::hotkey::vk::F12).then_some(hk)
}

fn vk_from_key_name(key: &str) -> Option<u32> {
    use rolan_core::model::hotkey::vk;
    let k = key.to_lowercase();
    match k.as_str() {
        "space" => Some(vk::SPACE),
        "tab" => Some(vk::TAB),
        "enter" | "return" => Some(vk::RETURN),
        "escape" | "esc" => Some(vk::ESCAPE),
        "backspace" => Some(vk::BACK),
        "delete" => Some(vk::DELETE),
        "insert" => Some(vk::INSERT),
        "home" => Some(vk::HOME),
        "end" => Some(vk::END),
        "pageup" => Some(vk::PRIOR),
        "pagedown" => Some(vk::NEXT),
        "left" => Some(vk::LEFT),
        "right" => Some(vk::RIGHT),
        "up" => Some(vk::UP),
        "down" => Some(vk::DOWN),
        "`" | "oem_3" => Some(vk::OEM_3),
        "-" | "minus" => Some(vk::OEM_MINUS),
        "=" | "equal" | "plus" => Some(vk::OEM_PLUS),
        "," => Some(vk::OEM_COMMA),
        "." => Some(vk::OEM_PERIOD),
        "/" => Some(vk::OEM_2),
        other if other.len() == 1 => {
            let c = other.chars().next()?.to_ascii_uppercase();
            if c.is_ascii_alphabetic() {
                Some(u32::from(c as u8))
            } else if c.is_ascii_digit() {
                Some(u32::from(c as u8))
            } else {
                None
            }
        }
        other if other.starts_with('f') => {
            let n: u32 = other[1..].parse().ok()?;
            if (1..=24).contains(&n) {
                Some(vk::F1 + (n - 1))
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_core::model::{ItemKind, MOD_ALT, MOD_CONTROL};

    #[test]
    fn editor_round_trip_preserves_launch_options() {
        let mut item = Item::new("记事本", ItemKind::App, r"C:\Windows\notepad.exe");
        item.launch.arguments = Some("/A".into());
        item.launch.run_as_admin = true;
        let mut state = ItemEditorState::from_item(&item);
        state.name = "  Notepad  ".into();
        state.arguments = "/P".into();
        assert!(state.validate());
        state.apply_to_item(&mut item);
        assert_eq!(item.name, "Notepad");
        assert_eq!(item.launch.arguments.as_deref(), Some("/P"));
        assert!(item.launch.run_as_admin);
    }

    #[test]
    fn empty_name_is_rejected() {
        let item = Item::new("x", ItemKind::Url, "https://a.com");
        let mut state = ItemEditorState::from_item(&item);
        state.name = "   ".into();
        assert!(!state.validate());
        assert!(state.error.is_some());
    }

    #[test]
    fn app_import_filter_and_selection() {
        let apps = vec![
            InstalledApp::win32("微信", r"C:\WeChat\WeChat.exe"),
            InstalledApp::win32("Visual Studio Code", r"C:\VSCode\Code.exe"),
            InstalledApp::uwp("计算器", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
        ];
        let mut state = AppImportState::new(apps);
        state.filter = "code".into();
        let filtered = state.filtered();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].1.name, "Visual Studio Code");
        state.toggle(filtered[0].0);
        assert_eq!(state.selected_count(), 1);
        let taken = state.take_selected();
        assert_eq!(taken[0].name, "Visual Studio Code");
    }

    #[test]
    fn hotkey_from_keystroke_builds_alt_space() {
        let hk = hotkey_from_keystroke("space", false, true, false, false).unwrap();
        assert_eq!(hk.modifiers, MOD_ALT);
        assert_eq!(hk.display(), "Alt+Space");
    }

    #[test]
    fn rejected_recording_explains_failure_and_keeps_the_old_chord() {
        let item = Item::new("Demo", ItemKind::App, "demo.exe");
        let mut state = ItemEditorState::from_item(&item);
        let previous = Hotkey::parse("Ctrl+Alt+Q").unwrap();
        assert!(state.set_captured_hotkey(previous));
        for candidate in [
            hotkey_from_keystroke("a", false, false, true, false),
            hotkey_from_keystroke("f12", false, false, false, false),
            hotkey_from_keystroke("f12", true, false, false, false),
            hotkey_from_keystroke("s", false, false, true, true),
        ] {
            state.capturing_hotkey = true;
            let hk = candidate.unwrap();
            assert!(!state.set_captured_hotkey(hk));
            assert_eq!(state.hotkey, Some(previous));
            assert!(!state.capturing_hotkey);
            assert!(state.error.as_ref().unwrap().contains(hk.registration_error().unwrap()));
        }
    }

    #[test]
    fn hotkey_requires_modifier() {
        assert!(hotkey_from_keystroke("a", false, false, false, false).is_none());
        let hk = hotkey_from_keystroke("1", true, false, false, false).unwrap();
        assert_eq!(hk.modifiers, MOD_CONTROL);
    }

    #[test]
    fn group_emoji_table_is_non_empty() {
        assert!(GROUP_EMOJIS.len() >= 12);
        for e in GROUP_EMOJIS {
            assert!(!e.is_empty());
        }
    }
}
