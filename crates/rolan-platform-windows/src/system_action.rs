// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 内置系统操作（PRD §5.6，全部官方或长期稳定 API，无授权弹窗）。

use rolan_core::model::SystemAction;
use rolan_platform::{Capabilities, SystemActionError, SystemActions};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    EWX_LOGOFF, EWX_REBOOT, EWX_SHUTDOWN, ExitWindowsEx, LockWorkStation,
    SHUTDOWN_REASON,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{SHEmptyRecycleBinW, SHERB_NOCONFIRMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SC_MONITORPOWER, SendMessageW, WM_SYSCOMMAND,
};

use crate::util::WideString;

/// `SC_SCREENSAVE`：启动屏幕保护（`WM_SYSCOMMAND` 的 wParam，windows crate 未导出）。
const SC_SCREENSAVE: u32 = 0xF140;

/// Windows 系统操作执行器。
#[derive(Debug)]
pub struct WindowsSystemActions {
    capabilities: Capabilities,
}

impl WindowsSystemActions {
    pub fn new(capabilities: Capabilities) -> Self {
        WindowsSystemActions { capabilities }
    }

    /// 打开系统关机权限（`SE_SHUTDOWN_NAME`），关机/重启/注销前必需。
    fn enable_shutdown_privilege() -> bool {
        let mut token = HANDLE::default();
        // SAFETY: 伪句柄 + 合法输出指针
        if unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
        }
        .is_err()
        {
            return false;
        }
        let name = WideString::new("SeShutdownPrivilege");
        let mut luid = Default::default();
        // SAFETY: name 合法；luid 为合法输出
        let looked_up = unsafe { LookupPrivilegeValueW(None, name.as_pcwstr(), &mut luid) }.is_ok();
        let mut ok = false;
        if looked_up {
            let mut privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            // SAFETY: privileges 已正确填充，PrivilegeCount 与数组长度一致
            ok = unsafe {
                AdjustTokenPrivileges(token, false, Some(&mut privileges), 0, None, None)
            }
            .is_ok();
        }
        // SAFETY: token 由上面打开
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(token);
        }
        ok
    }

    fn exit_windows(flags: windows::Win32::System::Shutdown::EXIT_WINDOWS_FLAGS) -> Result<(), SystemActionError> {
        if !Self::enable_shutdown_privilege() {
            return Err(SystemActionError::NeedsElevation);
        }
        // SAFETY: 标志组合合法；系统会走标准确认流程（PRD §5.6.1）
        unsafe { ExitWindowsEx(flags, SHUTDOWN_REASON(0)) }
            .map_err(|e| SystemActionError::Other(e.to_string()))
    }

    fn broadcast_syscommand(command: u32, param: isize) {
        // SAFETY: 广播标准 WM_SYSCOMMAND，无输出参数
        unsafe {
            SendMessageW(
                HWND_BROADCAST,
                WM_SYSCOMMAND,
                Some(WPARAM(command as usize)),
                Some(LPARAM(param)),
            );
        }
    }

    /// 通过 Shell 打开一个 URI / 程序（用于 `ms-screenclip:` 等）。
    fn shell_open(target: &str) -> Result<(), SystemActionError> {
        use rolan_platform::{LaunchRequest, Launcher};
        crate::launcher::WindowsLauncher
            .launch(&LaunchRequest::ShellUri {
                uri: target.to_string(),
            })
            .map_err(|e| SystemActionError::Other(e.to_string()))
    }

    /// 切换系统深浅色（PRD §5.6 第 10 项，**非公开**，失败仅记日志）。
    fn toggle_appearance() -> Result<(), SystemActionError> {
        let current = crate::backdrop::read_apps_use_light_theme().unwrap_or(1);
        let next = if current == 0 { 1u32 } else { 0u32 };
        let wrote_apps = write_theme_dword("AppsUseLightTheme", next);
        let wrote_system = write_theme_dword("SystemUsesLightTheme", next);
        if !wrote_apps && !wrote_system {
            tracing::warn!("写入深浅色注册表失败（非公开路径），已静默降级");
            return Err(SystemActionError::Unavailable(
                "AppsUseLightTheme / SystemUsesLightTheme".into(),
            ));
        }
        broadcast_setting_change("ImmersiveColorSet");
        Ok(())
    }

    /// 静音切换（Core Audio `IAudioEndpointVolume::SetMute`）。
    fn toggle_mute() -> Result<(), SystemActionError> {
        use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
        use windows::Win32::Media::Audio::{
            IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender,
        };
        use windows::Win32::System::Com::CLSCTX_INPROC_SERVER;

        let _com = crate::util::ComGuard::new();
        // SAFETY: CLSID/IID 与绑定类型一致
        let enumerator: IMMDeviceEnumerator = unsafe {
            windows::Win32::System::Com::CoCreateInstance(
                &MMDeviceEnumerator,
                None,
                CLSCTX_INPROC_SERVER,
            )
        }
        .map_err(|e| SystemActionError::Other(e.to_string()))?;
        // SAFETY: enumerator 有效
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
            .map_err(|e| SystemActionError::Other(e.to_string()))?;
        // SAFETY: device 有效；请求 IAudioEndpointVolume 接口
        let volume: IAudioEndpointVolume =
            unsafe { device.Activate(CLSCTX_INPROC_SERVER, None) }
                .map_err(|e| SystemActionError::Other(e.to_string()))?;
        // SAFETY: volume 有效
        let muted = unsafe { volume.GetMute() }
            .map_err(|e| SystemActionError::Other(e.to_string()))?;
        // SAFETY: 同上；传空 GUID 表示无事件上下文
        unsafe { volume.SetMute(!muted.as_bool(), std::ptr::null()) }
            .map_err(|e| SystemActionError::Other(e.to_string()))
    }

    /// 显示桌面（`Shell.Application::ToggleDesktop`，半官方长期可用）。
    fn show_desktop() -> Result<(), SystemActionError> {
        // 用 explorer 的最小化全部窗口热键等价实现，避免引入 IDispatch 调用链
        // Win+D 的系统实现即 ToggleDesktop
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_D, VK_LWIN, keybd_event,
        };
        // SAFETY: 只合成 Win+D 一次按下与释放
        unsafe {
            keybd_event(VK_LWIN.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(VK_D.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
            keybd_event(VK_D.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            keybd_event(VK_LWIN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        }
        Ok(())
    }

    fn clear_clipboard() -> Result<(), SystemActionError> {
        use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
        // SAFETY: Open/Empty/Close 严格配对
        unsafe {
            OpenClipboard(None).map_err(|e| SystemActionError::Other(e.to_string()))?;
            let result = EmptyClipboard();
            let _ = CloseClipboard();
            result.map_err(|e| SystemActionError::Other(e.to_string()))
        }
    }
}

impl SystemActions for WindowsSystemActions {
    fn perform(&self, action: SystemAction) -> Result<(), SystemActionError> {
        match action {
            // SAFETY: 无参数官方 API
            SystemAction::LockScreen => unsafe { LockWorkStation() }
                .map_err(|e| SystemActionError::Other(e.to_string())),
            // SAFETY: 官方 API；第一个参数 FALSE=睡眠 TRUE=休眠
            SystemAction::Sleep => {
                let ok = unsafe { SetSuspendState(false, false, false) };
                if ok {
                    Ok(())
                } else {
                    Err(SystemActionError::Other("系统拒绝进入睡眠".into()))
                }
            }
            SystemAction::Hibernate => {
                // SAFETY: 同上
                let ok = unsafe { SetSuspendState(true, false, false) };
                if ok {
                    Ok(())
                } else {
                    Err(SystemActionError::Unavailable("休眠未启用".into()))
                }
            }
            SystemAction::TurnOffDisplay => {
                Self::broadcast_syscommand(SC_MONITORPOWER as u32, 2);
                Ok(())
            }
            SystemAction::Restart => Self::exit_windows(EWX_REBOOT),
            SystemAction::Shutdown => Self::exit_windows(EWX_SHUTDOWN),
            SystemAction::LogOff => Self::exit_windows(EWX_LOGOFF),
            SystemAction::EmptyRecycleBin => {
                // PRD §5.6.1：保留系统确认弹窗，因此不传 SHERB_NOCONFIRMATION
                let _ = SHERB_NOCONFIRMATION;
                // SAFETY: 传空表示所有驱动器；flags=0 保留确认
                unsafe { SHEmptyRecycleBinW(None, None, 0) }
                    .map_err(|e: windows::core::Error| SystemActionError::Other(e.to_string()))
            }
            SystemAction::ToggleMute => Self::toggle_mute(),
            SystemAction::ToggleAppearance => Self::toggle_appearance(),
            SystemAction::StartScreenSaver => {
                Self::broadcast_syscommand(SC_SCREENSAVE, 0);
                Ok(())
            }
            SystemAction::ShowDesktop => Self::show_desktop(),
            SystemAction::ScreenClip => Self::shell_open("ms-screenclip:"),
            SystemAction::ClearClipboard => Self::clear_clipboard(),
            SystemAction::RunDialog => {
                // Win+R 的系统实现
                use windows::Win32::UI::Input::KeyboardAndMouse::{
                    KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_LWIN, VK_R, keybd_event,
                };
                // SAFETY: 只合成 Win+R 一次按下与释放
                unsafe {
                    keybd_event(VK_LWIN.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
                    keybd_event(VK_R.0 as u8, 0, KEYBD_EVENT_FLAGS(0), 0);
                    keybd_event(VK_R.0 as u8, 0, KEYEVENTF_KEYUP, 0);
                    keybd_event(VK_LWIN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
                }
                Ok(())
            }
            SystemAction::TaskManager => Self::shell_open("taskmgr.exe"),
        }
    }

    fn is_supported(&self, action: SystemAction) -> bool {
        match action {
            // 需要提权的操作在非提权模式下不保证成功（PRD §5.6.3）
            SystemAction::Restart | SystemAction::Shutdown | SystemAction::LogOff => true,
            SystemAction::ToggleAppearance => self.capabilities.os.build >= 17763, // Win10 1809+
            _ => true,
        }
    }
}

fn write_theme_dword(name: &str, value: u32) -> bool {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, RegCloseKey, RegOpenKeyExW, RegSetValueExW,
    };
    let key_name =
        WideString::new(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value_name = WideString::new(name);
    let mut key = HKEY::default();
    // SAFETY: 参数合法
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            key_name.as_pcwstr(),
            None,
            KEY_WRITE,
            &mut key,
        )
    }
    .is_err()
    {
        return false;
    }
    let bytes = value.to_ne_bytes();
    // SAFETY: bytes 长度与 REG_DWORD 一致
    let set = unsafe { RegSetValueExW(key, value_name.as_pcwstr(), None, REG_DWORD, Some(&bytes)) };
    // SAFETY: key 由上面打开
    unsafe {
        let _ = RegCloseKey(key);
    }
    set.is_ok()
}

/// 广播 `WM_SETTINGCHANGE`，让所有窗口重读主题（PRD §5.6 第 10 项）。
pub fn broadcast_setting_change(section: &str) {
    use windows::Win32::UI::WindowsAndMessaging::WM_SETTINGCHANGE;
    let text = WideString::new(section);
    // SAFETY: text 在调用期间保持有效
    unsafe {
        SendMessageW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            Some(WPARAM(0)),
            Some(LPARAM(text.as_slice().as_ptr() as isize)),
        );
    }
    let _ = HWND::default();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_platform::OsVersion;

    fn actions() -> WindowsSystemActions {
        WindowsSystemActions::new(Capabilities::from_windows_version(OsVersion::new(
            10, 0, 22631,
        )))
    }

    #[test]
    fn every_prd_action_is_declared_supported_or_not_without_panicking() {
        let a = actions();
        for action in SystemAction::ALL {
            let _ = a.is_supported(*action);
        }
    }

    #[test]
    fn appearance_toggle_requires_win10_1809() {
        let old = WindowsSystemActions::new(Capabilities::from_windows_version(OsVersion::new(
            10, 0, 17134,
        )));
        assert!(!old.is_supported(SystemAction::ToggleAppearance));
        assert!(actions().is_supported(SystemAction::ToggleAppearance));
    }

    #[test]
    fn destructive_operations_require_explicit_confirm() {
        for action in [SystemAction::Restart,SystemAction::Shutdown,SystemAction::LogOff,SystemAction::EmptyRecycleBin] {
            assert!(action.is_destructive());
        }
    }
}
