// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 启动器抽象（PRD §5.2.4、§5.2.6、§5.2.7、§5.4.4）。

use rolan_core::cmdline::ProcessCommand;
use rolan_core::model::{FolderMode, Item, ItemKind, TerminalKind, WindowState};

/// 启动失败原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LaunchError {
    #[error("目标不存在：{0}")]
    NotFound(String),
    #[error("用户取消了 UAC 提权")]
    ElevationCancelled,
    #[error("需要以管理员身份运行")]
    NeedsElevation,
    #[error("当前平台不支持该操作：{0}")]
    Unsupported(String),
    #[error("启动失败：{0}")]
    Other(String),
}

/// 一次启动请求。把“该怎么起”从 UI 里抽出来，便于单测。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchRequest {
    /// 通过 Shell 打开路径（exe / 文件 / 文件夹）
    Shell {
        target: String,
        arguments: Option<String>,
        working_directory: Option<String>,
        run_as_admin: bool,
        window_state: WindowState,
    },
    /// 用指定程序打开某个文件
    OpenWith {
        program: String,
        target: String,
        run_as_admin: bool,
    },
    /// 打开网址
    Url {
        url: String,
        browser: Option<String>,
    },
    /// 启动 UWP 应用（AUMID）
    Uwp { aumid: String },
    /// Shell URI（`ms-settings:` / `shell:` 等）
    ShellUri { uri: String },
    /// 直接跑一条进程命令（脚本 / `>` 命令 / 在此处打开终端）
    Process {
        command: ProcessCommand,
        working_directory: Option<String>,
    },
    /// 打开文件夹（按 [`FolderMode`]）
    Folder { path: String, mode: FolderMode },
}

impl LaunchRequest {
    /// 由一个项目推导出启动请求。这是纯逻辑，可完整单测。
    pub fn from_item(item: &Item, terminal: TerminalKind, tool_exists: &dyn Fn(&str) -> bool) -> Self {
        let launch = &item.launch;
        match item.kind {
            ItemKind::Url => LaunchRequest::Url {
                url: item.target.clone(),
                browser: launch.browser_path.clone(),
            },
            ItemKind::UwpApp => LaunchRequest::Uwp {
                aumid: item.target.clone(),
            },
            ItemKind::ShellUri => LaunchRequest::ShellUri {
                uri: item.target.clone(),
            },
            ItemKind::Folder => match launch.folder_mode {
                FolderMode::OpenTerminalHere => LaunchRequest::Process {
                    command: rolan_core::cmdline::terminal_at_command(
                        terminal,
                        &item.target,
                        tool_exists,
                    ),
                    working_directory: Some(item.target.clone()),
                },
                mode => LaunchRequest::Folder {
                    path: item.target.clone(),
                    mode,
                },
            },
            ItemKind::Script => {
                let args = launch
                    .arguments
                    .as_deref()
                    .map(rolan_core::cmdline::parse_arguments)
                    .unwrap_or_default();
                LaunchRequest::Process {
                    command: rolan_core::cmdline::script_command(&item.target, &args),
                    working_directory: launch.working_directory.clone(),
                }
            }
            ItemKind::SystemAction => LaunchRequest::Shell {
                // 系统操作由 SystemActions 处理，这里只是兜底
                target: item.target.clone(),
                arguments: None,
                working_directory: None,
                run_as_admin: false,
                window_state: WindowState::Normal,
            },
            ItemKind::App | ItemKind::File => match &launch.open_with_path {
                Some(program) => LaunchRequest::OpenWith {
                    program: program.clone(),
                    target: item.target.clone(),
                    run_as_admin: launch.run_as_admin,
                },
                None => LaunchRequest::Shell {
                    target: item.target.clone(),
                    arguments: launch.arguments.clone(),
                    working_directory: launch.working_directory.clone(),
                    run_as_admin: launch.run_as_admin,
                    window_state: launch.window_state,
                },
            },
        }
    }
}

/// 启动器。
pub trait Launcher: Send {
    fn launch(&self, request: &LaunchRequest) -> Result<(), LaunchError>;

    /// 判断某个可执行文件是否可用（用于 wt → PowerShell → cmd 降级）。
    fn tool_exists(&self, program: &str) -> bool;

    /// 复制文本到剪贴板（右键“复制路径”）。
    fn copy_to_clipboard(&self, text: &str) -> Result<(), LaunchError>;

    /// 读取剪贴板文本（面板内 Ctrl+V 识别 URL，PRD §5.2.2d）。
    ///
    /// 默认返回 None，由各平台按需实现。
    fn read_clipboard(&self) -> Option<String> {
        None
    }
}

/// 记录调用而不真正执行，用于测试。
#[derive(Debug, Default)]
pub struct NoopLauncher {
    pub calls: std::sync::Mutex<Vec<LaunchRequest>>,
    pub available_tools: Vec<String>,
}

impl NoopLauncher {
    /// 读取已记录的调用。
    pub fn recorded(&self) -> Vec<LaunchRequest> {
        self.calls.lock().map(|c| c.clone()).unwrap_or_default()
    }
}

impl Launcher for NoopLauncher {
    fn launch(&self, request: &LaunchRequest) -> Result<(), LaunchError> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(request.clone());
        }
        Ok(())
    }

    fn tool_exists(&self, program: &str) -> bool {
        self.available_tools.iter().any(|t| t == program)
    }

    fn copy_to_clipboard(&self, _text: &str) -> Result<(), LaunchError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_core::model::Item;

    fn no_tools(_: &str) -> bool {
        false
    }

    #[test]
    fn url_item_uses_default_browser_unless_overridden() {
        let mut item = Item::new("GitHub", ItemKind::Url, "https://github.com");
        assert_eq!(
            LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools),
            LaunchRequest::Url {
                url: "https://github.com".into(),
                browser: None
            }
        );
        item.launch.browser_path = Some(r"C:\Firefox\firefox.exe".into());
        assert_eq!(
            LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools),
            LaunchRequest::Url {
                url: "https://github.com".into(),
                browser: Some(r"C:\Firefox\firefox.exe".into())
            }
        );
    }

    #[test]
    fn uwp_item_launches_by_aumid() {
        let item = Item::new(
            "计算器",
            ItemKind::UwpApp,
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
        );
        assert_eq!(
            LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools),
            LaunchRequest::Uwp {
                aumid: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()
            }
        );
    }

    #[test]
    fn shell_uri_item() {
        let item = Item::new("蓝牙设置", ItemKind::ShellUri, "ms-settings:bluetooth");
        assert_eq!(
            LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools),
            LaunchRequest::ShellUri {
                uri: "ms-settings:bluetooth".into()
            }
        );
    }

    #[test]
    fn app_with_run_as_admin_and_args() {
        let mut item = Item::new("终端", ItemKind::App, r"C:\Windows\System32\cmd.exe");
        item.launch.run_as_admin = true;
        item.launch.arguments = Some("/K echo hi".into());
        item.launch.working_directory = Some(r"C:\".into());
        item.launch.window_state = WindowState::Maximized;
        match LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools) {
            LaunchRequest::Shell {
                target,
                arguments,
                working_directory,
                run_as_admin,
                window_state,
            } => {
                assert_eq!(target, r"C:\Windows\System32\cmd.exe");
                assert_eq!(arguments.as_deref(), Some("/K echo hi"));
                assert_eq!(working_directory.as_deref(), Some(r"C:\"));
                assert!(run_as_admin);
                assert_eq!(window_state, WindowState::Maximized);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn open_with_program_takes_precedence() {
        let mut item = Item::new("笔记", ItemKind::File, r"D:\note.md");
        item.launch.open_with_path = Some(r"C:\Code\Code.exe".into());
        assert_eq!(
            LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools),
            LaunchRequest::OpenWith {
                program: r"C:\Code\Code.exe".into(),
                target: r"D:\note.md".into(),
                run_as_admin: false
            }
        );
    }

    #[test]
    fn folder_modes_map_correctly() {
        let mut item = Item::new("项目", ItemKind::Folder, r"D:\proj");
        assert_eq!(
            LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools),
            LaunchRequest::Folder {
                path: r"D:\proj".into(),
                mode: FolderMode::ExplorerWindow
            }
        );
        item.launch.folder_mode = FolderMode::SelectInExplorer;
        assert!(matches!(
            LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools),
            LaunchRequest::Folder {
                mode: FolderMode::SelectInExplorer,
                ..
            }
        ));
        item.launch.folder_mode = FolderMode::OpenTerminalHere;
        match LaunchRequest::from_item(&item, TerminalKind::Cmd, &no_tools) {
            LaunchRequest::Process { command, working_directory } => {
                assert_eq!(command.program, "cmd.exe");
                assert_eq!(working_directory.as_deref(), Some(r"D:\proj"));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn ps1_script_respects_system_policy() {
        let mut item = Item::new("备份", ItemKind::Script, r"D:\tools\backup.ps1");
        item.launch.arguments = Some(r#"-Path "D:\我的 文档""#.into());
        match LaunchRequest::from_item(&item, TerminalKind::Auto, &no_tools) {
            LaunchRequest::Process { command, .. } => {
                assert_eq!(command.program, "powershell.exe");
                assert!(!command.args.contains(&"Bypass".to_string()));
                assert!(command.args.contains(&r"D:\我的 文档".to_string()));
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn noop_launcher_records_calls() {
        let l = NoopLauncher {
            available_tools: vec!["wt.exe".into()],
            ..Default::default()
        };
        assert!(l.tool_exists("wt.exe"));
        assert!(!l.tool_exists("powershell.exe"));
        l.launch(&LaunchRequest::Url {
            url: "https://x".into(),
            browser: None,
        })
        .unwrap();
        assert_eq!(l.recorded().len(), 1);
    }
}
