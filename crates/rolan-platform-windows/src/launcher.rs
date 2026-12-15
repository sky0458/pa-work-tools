//! 启动器（PRD §5.2.4、§5.2.6、§5.2.7、§5.4.4）。
//!
//! - Win32 / 文件 / 文件夹：`ShellExecuteExW`，管理员身份用 verb=`runas`；
//! - UWP：`shell:AppsFolder\<AUMID>`（PRD §7.2 明示的可靠路径）；
//! - 文件夹“打开并选中”：`SHOpenFolderAndSelectItems`；
//! - `>` 命令 / 脚本：`ShellExecuteExW` 直起，参数按 `CreateProcess` 规则转义。

use rolan_core::cmdline::{ProcessCommand, quote_argument};
use rolan_core::model::{FolderMode, WindowState};
use rolan_platform::{LaunchError, LaunchRequest, Launcher};
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    SHOpenFolderAndSelectItems, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SHOW_WINDOW_CMD, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL,
};

use crate::util::{ComGuard, WideString, optional_wide};

/// Windows 启动器。
#[derive(Debug, Default)]
pub struct WindowsLauncher;

impl WindowsLauncher {
    /// `ShellExecuteExW` 的统一封装。
    fn shell_execute(
        &self,
        verb: Option<&str>,
        file: &str,
        parameters: Option<&str>,
        directory: Option<&str>,
        show: SHOW_WINDOW_CMD,
    ) -> Result<(), LaunchError> {
        let _com = ComGuard::new();
        let verb_w = optional_wide(verb);
        let file_w = WideString::new(file);
        let params_w = optional_wide(parameters);
        let dir_w = optional_wide(directory);

        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: verb_w
                .as_ref()
                .map(|w| w.as_pcwstr())
                .unwrap_or_else(windows::core::PCWSTR::null),
            lpFile: file_w.as_pcwstr(),
            lpParameters: params_w
                .as_ref()
                .map(|w| w.as_pcwstr())
                .unwrap_or_else(windows::core::PCWSTR::null),
            lpDirectory: dir_w
                .as_ref()
                .map(|w| w.as_pcwstr())
                .unwrap_or_else(windows::core::PCWSTR::null),
            nShow: show.0,
            ..Default::default()
        };

        // SAFETY: info 已按文档填好 cbSize，所有字符串在调用期间保持有效
        let result = unsafe { ShellExecuteExW(&mut info) };
        if !info.hProcess.is_invalid() {
            // SAFETY: SEE_MASK_NOCLOSEPROCESS 让我们拿到进程句柄，用完必须关
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(info.hProcess);
            }
        }
        match result {
            Ok(()) => Ok(()),
            Err(err) => {
                let code = err.code().0 as u32 & 0xFFFF;
                if code == ERROR_CANCELLED.0 {
                    // 用户在 UAC 弹窗点了“否”
                    return Err(LaunchError::ElevationCancelled);
                }
                Err(LaunchError::Other(format!("{file}: {err}")))
            }
        }
    }

    fn verb_for(run_as_admin: bool) -> Option<&'static str> {
        if run_as_admin { Some("runas") } else { None }
    }

    fn show_for(state: WindowState) -> SHOW_WINDOW_CMD {
        match state {
            WindowState::Normal => SW_SHOWNORMAL,
            WindowState::Minimized => SW_SHOWMINNOACTIVE,
            WindowState::Maximized => SW_SHOWMAXIMIZED,
        }
    }

    /// UWP 应用的启动路径：`shell:AppsFolder\<AUMID>`。
    fn uwp_target(aumid: &str) -> String {
        format!(r"shell:AppsFolder\{aumid}")
    }

    /// “打开并选中”：先打开父目录再选中目标。
    fn select_in_explorer(&self, path: &str) -> Result<(), LaunchError> {
        let _com = ComGuard::new();
        let wide = WideString::new(path);
        // SAFETY: wide 是合法宽字符串；返回的 PIDL 由我们释放
        let pidl = unsafe { ILCreateFromPathW(wide.as_pcwstr()) };
        if pidl.is_null() {
            return Err(LaunchError::NotFound(path.to_string()));
        }
        // SAFETY: pidl 非空，传空选择集表示只定位到该项
        let result = unsafe { SHOpenFolderAndSelectItems(pidl, None, 0) };
        // SAFETY: 释放上面创建的 PIDL
        unsafe { ILFree(Some(pidl)) };
        result.map_err(|err| LaunchError::Other(format!("{path}: {err}")))
    }

    fn run_process(
        &self,
        command: &ProcessCommand,
        working_directory: Option<&str>,
    ) -> Result<(), LaunchError> {
        self.shell_execute(
            None,
            &command.program,
            Some(&command.arguments_string()),
            working_directory,
            SW_SHOWNORMAL,
        )
    }
}

impl Launcher for WindowsLauncher {
    fn launch(&self, request: &LaunchRequest) -> Result<(), LaunchError> {
        match request {
            LaunchRequest::Shell {
                target,
                arguments,
                working_directory,
                run_as_admin,
                window_state,
            } => self.shell_execute(
                Self::verb_for(*run_as_admin),
                target,
                arguments.as_deref(),
                working_directory.as_deref(),
                Self::show_for(*window_state),
            ),
            LaunchRequest::OpenWith {
                program,
                target,
                run_as_admin,
            } => self.shell_execute(
                Self::verb_for(*run_as_admin),
                program,
                Some(&quote_argument(target)),
                None,
                SW_SHOWNORMAL,
            ),
            LaunchRequest::Url { url, browser } => match browser {
                Some(exe) => self.shell_execute(
                    None,
                    exe,
                    Some(&quote_argument(url)),
                    None,
                    SW_SHOWNORMAL,
                ),
                // 无指定浏览器时交给系统默认关联
                None => self.shell_execute(Some("open"), url, None, None, SW_SHOWNORMAL),
            },
            LaunchRequest::Uwp { aumid } => self.shell_execute(
                None,
                &Self::uwp_target(aumid),
                None,
                None,
                SW_SHOWNORMAL,
            ),
            LaunchRequest::ShellUri { uri } => {
                self.shell_execute(Some("open"), uri, None, None, SW_SHOWNORMAL)
            }
            LaunchRequest::Process {
                command,
                working_directory,
            } => self.run_process(command, working_directory.as_deref()),
            LaunchRequest::Folder { path, mode } => match mode {
                FolderMode::ExplorerWindow => {
                    self.shell_execute(Some("open"), path, None, None, SW_SHOWNORMAL)
                }
                FolderMode::SelectInExplorer => self.select_in_explorer(path),
                FolderMode::OpenTerminalHere => {
                    // 正常路径上 LaunchRequest::from_item 已转成 Process，这里兜底
                    self.shell_execute(Some("open"), path, None, None, SW_SHOWNORMAL)
                }
            },
        }
    }

    fn tool_exists(&self, program: &str) -> bool {
        crate::util::tool_on_path(program)
    }

    fn copy_to_clipboard(&self, text: &str) -> Result<(), LaunchError> {
        clipboard::set_text(text).map_err(LaunchError::Other)
    }

    fn read_clipboard(&self) -> Option<String> {
        clipboard::get_text()
    }
}

/// 剪贴板读写（右键“复制路径”、Ctrl+V 粘贴 URL）。
pub mod clipboard {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    /// 写入 Unicode 文本。
    pub fn set_text(text: &str) -> Result<(), String> {
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        let bytes = std::mem::size_of_val(wide.as_slice());

        // SAFETY: 依次 Open/Empty/Set/Close，每一步都检查返回值
        unsafe {
            OpenClipboard(None).map_err(|e| format!("打开剪贴板失败：{e}"))?;
            let guard = ClipboardGuard;
            EmptyClipboard().map_err(|e| format!("清空剪贴板失败：{e}"))?;
            let handle =
                GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| format!("分配剪贴板内存失败：{e}"))?;
            let ptr = GlobalLock(handle) as *mut u16;
            if ptr.is_null() {
                return Err("锁定剪贴板内存失败".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(handle);
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(handle.0)))
                .map_err(|e| format!("写入剪贴板失败：{e}"))?;
            drop(guard);
        }
        Ok(())
    }

    /// 读取 Unicode 文本（面板内 Ctrl+V 识别 URL，PRD §5.2.2d）。
    pub fn get_text() -> Option<String> {
        // SAFETY: Open/Get/Close 配对，指针有效性通过判空检查
        unsafe {
            OpenClipboard(None).ok()?;
            let guard = ClipboardGuard;
            let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let ptr = GlobalLock(windows::Win32::Foundation::HGLOBAL(handle.0)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 1_048_576 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(handle.0));
            drop(guard);
            Some(text)
        }
    }

    struct ClipboardGuard;

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            // SAFETY: 与前面成功的 OpenClipboard 配对
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uwp_target_uses_appsfolder() {
        assert_eq!(
            WindowsLauncher::uwp_target("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
            r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        );
    }

    #[test]
    fn admin_verb_only_when_requested() {
        assert_eq!(WindowsLauncher::verb_for(true), Some("runas"));
        assert_eq!(WindowsLauncher::verb_for(false), None);
    }

    #[test]
    fn window_state_maps_to_show_command() {
        assert_eq!(WindowsLauncher::show_for(WindowState::Normal), SW_SHOWNORMAL);
        assert_eq!(
            WindowsLauncher::show_for(WindowState::Minimized),
            SW_SHOWMINNOACTIVE
        );
        assert_eq!(
            WindowsLauncher::show_for(WindowState::Maximized),
            SW_SHOWMAXIMIZED
        );
    }

    #[test]
    fn clipboard_round_trip() {
        let text = "C:\\某个 路径\\文件.txt";
        if clipboard::set_text(text).is_ok() {
            assert_eq!(clipboard::get_text().as_deref(), Some(text));
        }
    }

    #[test]
    fn tool_detection_finds_system_binary() {
        let l = WindowsLauncher;
        assert!(l.tool_exists("cmd.exe"), "cmd.exe 应能在 PATH 中找到");
        assert!(!l.tool_exists("definitely-not-a-real-tool-xyz.exe"));
    }
}
