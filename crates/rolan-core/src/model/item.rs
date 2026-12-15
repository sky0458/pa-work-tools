// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 项目（Item）数据模型。
//!
//! 对应 PRD §5.2.1 的 8 类启动目标，并覆盖 §5.2.4 高级启动选项、
//! §5.2.5 文件 ID 追踪、附录 B 的跨平台 schema 差异。

use serde::{Deserialize, Serialize};

use crate::model::hotkey::Hotkey;
use crate::model::id::Id;

/// 项目类型（PRD §5.2.1）。
///
/// `target` 字段的语义随 kind 变化：
/// - `App` / `File` / `Folder` / `Script`：文件系统路径
/// - `Url`：http/https URL
/// - `UwpApp`：AUMID（`包家族名!应用Id`）
/// - `ShellUri`：`ms-settings:bluetooth` / `shell:RecycleBinFolder` 等
/// - `SystemAction`：为空，实际动作看 [`Item::system_action`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemKind {
    /// Win32 应用（.exe）；macOS 上指 .app
    App,
    /// UWP / MSIX 应用，用 AUMID 标识（Windows 特有）
    UwpApp,
    /// 任意文件
    File,
    /// 文件夹
    Folder,
    /// 网址
    Url,
    /// 脚本 / 命令（.bat/.cmd/.ps1/.vbs/.sh）
    Script,
    /// 内置系统操作（PRD §5.6）
    SystemAction,
    /// 系统设置页 / 特殊 Shell 位置（Windows 特有）
    ShellUri,
}

impl ItemKind {
    /// 是否为文件系统上的实体（需要断链检查）。
    pub fn is_filesystem(self) -> bool {
        matches!(
            self,
            ItemKind::App | ItemKind::File | ItemKind::Folder | ItemKind::Script
        )
    }

    /// 中文显示名。
    pub fn display_name(self) -> &'static str {
        match self {
            ItemKind::App => "应用",
            ItemKind::UwpApp => "商店应用",
            ItemKind::File => "文件",
            ItemKind::Folder => "文件夹",
            ItemKind::Url => "网址",
            ItemKind::Script => "脚本",
            ItemKind::SystemAction => "系统操作",
            ItemKind::ShellUri => "系统设置",
        }
    }
}

/// 启动时的窗口状态（PRD §5.2.4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowState {
    #[default]
    Normal,
    Minimized,
    Maximized,
}

/// 文件夹打开方式（PRD §5.2.7）。
///
/// macOS 版的 `finderTab` 已取消（Win11 资源管理器无公开 API）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderMode {
    /// 在资源管理器窗口打开
    #[default]
    ExplorerWindow,
    /// 打开父目录并选中
    SelectInExplorer,
    /// 在此处打开终端
    OpenTerminalHere,
}

/// 内置系统操作（PRD §5.6，12 项对齐 + Windows 特有新增）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemAction {
    /// 锁定屏幕 —— `LockWorkStation`
    LockScreen,
    /// 睡眠 —— `SetSuspendState(FALSE, ..)`
    Sleep,
    /// 休眠 —— `SetSuspendState(TRUE, ..)`（Windows 特有）
    Hibernate,
    /// 关闭显示器 —— `SC_MONITORPOWER(2)`
    TurnOffDisplay,
    /// 重新启动
    Restart,
    /// 关机
    Shutdown,
    /// 注销
    LogOff,
    /// 清空回收站 —— `SHEmptyRecycleBin`
    EmptyRecycleBin,
    /// 静音切换 —— Core Audio `IAudioEndpointVolume::SetMute`
    ToggleMute,
    /// 切换深色/浅色 —— 注册表（非公开，失败仅记日志）
    ToggleAppearance,
    /// 启动屏幕保护 —— `SC_SCREENSAVE`
    StartScreenSaver,
    /// 显示桌面 —— `Shell.Application::ToggleDesktop`
    ShowDesktop,
    /// 区域截图 —— `ms-screenclip:`
    ScreenClip,
    /// 清空剪贴板
    ClearClipboard,
    /// 打开“运行”对话框
    RunDialog,
    /// 任务管理器
    TaskManager,
}

impl SystemAction {
    /// 全部系统操作，按设置页展示顺序。
    pub const ALL: &'static [SystemAction] = &[
        SystemAction::LockScreen,
        SystemAction::Sleep,
        SystemAction::Hibernate,
        SystemAction::TurnOffDisplay,
        SystemAction::Restart,
        SystemAction::Shutdown,
        SystemAction::LogOff,
        SystemAction::EmptyRecycleBin,
        SystemAction::ToggleMute,
        SystemAction::ToggleAppearance,
        SystemAction::StartScreenSaver,
        SystemAction::ShowDesktop,
        SystemAction::ScreenClip,
        SystemAction::ClearClipboard,
        SystemAction::RunDialog,
        SystemAction::TaskManager,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            SystemAction::LockScreen => "锁定屏幕",
            SystemAction::Sleep => "睡眠",
            SystemAction::Hibernate => "休眠",
            SystemAction::TurnOffDisplay => "关闭显示器",
            SystemAction::Restart => "重新启动",
            SystemAction::Shutdown => "关机",
            SystemAction::LogOff => "注销",
            SystemAction::EmptyRecycleBin => "清空回收站",
            SystemAction::ToggleMute => "静音切换",
            SystemAction::ToggleAppearance => "切换深色/浅色",
            SystemAction::StartScreenSaver => "启动屏幕保护",
            SystemAction::ShowDesktop => "显示桌面",
            SystemAction::ScreenClip => "区域截图",
            SystemAction::ClearClipboard => "清空剪贴板",
            SystemAction::RunDialog => "运行对话框",
            SystemAction::TaskManager => "任务管理器",
        }
    }

    /// 破坏性操作必须保留系统自带确认（PRD §5.6.1）。
    pub fn is_destructive(self) -> bool {
        matches!(
            self,
            SystemAction::Restart
                | SystemAction::Shutdown
                | SystemAction::LogOff
                | SystemAction::EmptyRecycleBin
        )
    }

    /// 内置图标名（自带图标集，不依赖 Segoe Fluent / MDL2，PRD §5.2.3）。
    pub fn icon_name(self) -> &'static str {
        match self {
            SystemAction::LockScreen => "lock",
            SystemAction::Sleep => "moon",
            SystemAction::Hibernate => "snowflake",
            SystemAction::TurnOffDisplay => "monitor-off",
            SystemAction::Restart => "restart",
            SystemAction::Shutdown => "power",
            SystemAction::LogOff => "logout",
            SystemAction::EmptyRecycleBin => "trash",
            SystemAction::ToggleMute => "volume-mute",
            SystemAction::ToggleAppearance => "contrast",
            SystemAction::StartScreenSaver => "screensaver",
            SystemAction::ShowDesktop => "desktop",
            SystemAction::ScreenClip => "crop",
            SystemAction::ClearClipboard => "clipboard",
            SystemAction::RunDialog => "terminal",
            SystemAction::TaskManager => "activity",
        }
    }
}

/// 高级启动选项（PRD §5.2.4）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LaunchOptions {
    /// 启动参数（原始命令行串，按 Windows CreateProcess 规则解析）
    pub arguments: Option<String>,
    /// 工作目录
    pub working_directory: Option<String>,
    /// 以管理员身份运行（`ShellExecuteEx` verb=runas）
    pub run_as_admin: bool,
    /// 启动后的窗口状态
    pub window_state: WindowState,
    /// “用指定程序打开”——Windows 存 exe 路径（macOS 存 bundleID，不可迁移）
    pub open_with_path: Option<String>,
    /// 网址指定浏览器——exe 路径
    pub browser_path: Option<String>,
    /// 文件夹打开方式
    pub folder_mode: FolderMode,
}

impl LaunchOptions {
    pub fn is_default(&self) -> bool {
        self == &LaunchOptions::default()
    }
}

/// 文件 ID 追踪信息（PRD §5.2.5，替代 macOS 的 bookmarkData）。
///
/// 已知限制：跨卷移动、非 NTFS 卷、网络路径不支持自动追踪。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTrack {
    /// 卷 GUID 路径，形如 `\\?\Volume{GUID}\`
    pub volume_guid: String,
    /// `FILE_ID_INFO.FileId`（128bit，十六进制小写）
    pub file_id: String,
}

/// 使用统计，用于搜索排序（PRD §5.4.2 “使用频率 + 最近使用”加权）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Usage {
    pub launch_count: u32,
    /// Unix 秒
    pub last_launched_at: Option<i64>,
}

/// 断链状态（PRD §5.2.5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkState {
    /// 正常
    #[default]
    Ok,
    /// 断链：图标灰显 + 角标，右键“重新定位”
    Broken,
}

/// 一个可启动项目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: Id,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub needs_review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_icon: Option<String>,
    pub name: String,
    pub kind: ItemKind,
    /// 见 [`ItemKind`] 的字段语义说明；已展开环境变量
    #[serde(default)]
    pub target: String,
    /// 原始未展开串（含 `%USERPROFILE%` 等），仅用于显示（PRD §5.2.2e）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_target: Option<String>,
    /// kind == SystemAction 时有效
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_action: Option<SystemAction>,
    /// 自定义图标文件名（相对 `Icons/`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_icon: Option<String>,
    #[serde(default, skip_serializing_if = "LaunchOptions::is_default")]
    pub launch: LaunchOptions,
    /// 单项全局热键（PRD §5.5）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<Hotkey>,
    /// NTFS 文件 ID 追踪（Windows）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<FileTrack>,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub link_state: LinkState,
    /// 创建时间（Unix 秒）
    #[serde(default)]
    pub created_at: i64,
}

impl Item {
    /// 新建一个项目，使用默认选项。
    pub fn new(name: impl Into<String>, kind: ItemKind, target: impl Into<String>) -> Self {
        Item {
            id: Id::new(),
            pinned:false,needs_review:false,shortcut_icon:None,
            name: name.into(),
            kind,
            target: target.into(),
            raw_target: None,
            system_action: None,
            custom_icon: None,
            launch: LaunchOptions::default(),
            hotkey: None,
            file_id: None,
            usage: Usage::default(),
            link_state: LinkState::Ok,
            created_at: crate::now_unix(),
        }
    }

    /// 新建一个系统操作项目。
    pub fn new_system_action(action: SystemAction) -> Self {
        let mut item = Item::new(action.display_name(), ItemKind::SystemAction, "");
        item.system_action = Some(action);
        item
    }

    /// 用于显示的副标题（路径 / URL / AUMID）。
    pub fn subtitle(&self) -> &str {
        match self.kind {
            ItemKind::SystemAction => "系统操作",
            _ => self.raw_target.as_deref().unwrap_or(&self.target),
        }
    }

    /// 记录一次启动，更新使用统计。
    pub fn record_launch(&mut self) {
        self.usage.launch_count = self.usage.launch_count.saturating_add(1);
        self.usage.last_launched_at = Some(crate::now_unix());
    }

    pub fn is_broken(&self) -> bool {
        self.link_state == LinkState::Broken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_action_all_covers_every_variant() {
        // 防止新增变体后忘记加进 ALL
        for a in SystemAction::ALL {
            assert!(!a.display_name().is_empty());
            assert!(!a.icon_name().is_empty());
        }
        assert_eq!(SystemAction::ALL.len(), 16);
    }

    #[test]
    fn destructive_actions_are_marked() {
        assert!(SystemAction::Shutdown.is_destructive());
        assert!(SystemAction::EmptyRecycleBin.is_destructive());
        assert!(!SystemAction::LockScreen.is_destructive());
    }

    #[test]
    fn default_launch_options_are_skipped_in_json() {
        let item = Item::new("记事本", ItemKind::App, r"C:\Windows\notepad.exe");
        let json = serde_json::to_string(&item).unwrap();
        assert!(
            !json.contains("\"launch\":"),
            "默认启动选项不应写入 JSON: {json}"
        );
        assert!(json.contains("\"kind\":\"app\""));
    }

    #[test]
    fn record_launch_increments_usage() {
        let mut item = Item::new("微信", ItemKind::App, r"C:\WeChat\WeChat.exe");
        assert_eq!(item.usage.launch_count, 0);
        item.record_launch();
        item.record_launch();
        assert_eq!(item.usage.launch_count, 2);
        assert!(item.usage.last_launched_at.is_some());
    }

    #[test]
    fn filesystem_kinds_need_link_check() {
        assert!(ItemKind::App.is_filesystem());
        assert!(ItemKind::Folder.is_filesystem());
        assert!(!ItemKind::Url.is_filesystem());
        assert!(!ItemKind::UwpApp.is_filesystem());
        assert!(!ItemKind::SystemAction.is_filesystem());
    }
}
