// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! Windows 能力探测（PRD §5.7.2、§5.7.5、§6 兼容性、§5.3.7 提权判定）。

use rolan_platform::{Capabilities, OsVersion};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

/// 探测当前系统能力。
pub fn detect() -> Capabilities {
    let os = os_version();
    let mut caps = Capabilities::from_windows_version(os);
    caps.is_elevated = is_elevated();
    caps.animations_enabled = animations_enabled();
    // WinRT availability can take seconds on machines without a verifier.
    // Never synchronously wait on the desktop launch path or when running a
    // system action. The UI enables this setting only after a positive reply.
    caps.supports_user_verification = false;
    if !caps.meets_minimum_os() {
        tracing::warn!(
            version = %os,
            "系统版本低于 PRD 规定的最低版本（Windows 10 1809 / build 17763），部分能力将走兜底"
        );
    }
    caps
}

/// 读取真实 OS 版本。
///
/// `GetVersionExW` 受应用兼容性清单影响会谎报，因此走 `RtlGetVersion`
/// （ntdll 导出，长期稳定；取不到时退回注册表 `CurrentBuildNumber`）。
pub fn os_version() -> OsVersion {
    if let Some(v) = rtl_get_version() {
        return v;
    }
    registry_version().unwrap_or_default()
}

fn rtl_get_version() -> Option<OsVersion> {
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(lpVersionInformation: *mut OSVERSIONINFOW) -> i32;
    }
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: info 是合法的、已填好 size 的 OSVERSIONINFOW
    let status = unsafe { RtlGetVersion(&mut info) };
    if status != 0 {
        return None;
    }
    Some(OsVersion::new(
        info.dwMajorVersion,
        info.dwMinorVersion,
        info.dwBuildNumber,
    ))
}

fn registry_version() -> Option<OsVersion> {
    let build: u32 = read_reg_string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber")?
        .trim()
        .parse()
        .ok()?;
    Some(OsVersion::new(10, 0, build))
}

fn read_reg_string(subkey: &str, name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    let key_name = crate::util::WideString::new(subkey);
    let value_name = crate::util::WideString::new(name);
    let mut key = HKEY::default();
    // SAFETY: 参数均为合法宽字符串与输出指针
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            key_name.as_pcwstr(),
            None,
            KEY_READ,
            &mut key,
        )
    };
    if opened.is_err() {
        return None;
    }
    let mut buffer = [0u16; 128];
    let mut size = (buffer.len() * 2) as u32;
    let mut kind = REG_VALUE_TYPE::default();
    // SAFETY: buffer/size 匹配，key 由上面成功打开
    let queried = unsafe {
        RegQueryValueExW(
            key,
            value_name.as_pcwstr(),
            None,
            Some(&mut kind),
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    // SAFETY: key 是上面成功打开的句柄
    unsafe {
        let _ = RegCloseKey(key);
    }
    if queried.is_err() {
        return None;
    }
    Some(crate::util::wide_to_string(&buffer))
}

/// 当前进程是否以管理员身份运行（PRD §5.3.7）。
pub fn is_elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: GetCurrentProcess 返回伪句柄，token 为合法输出指针
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    // SAFETY: token 有效，缓冲大小与 TOKEN_ELEVATION 一致
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(std::ptr::from_mut(&mut elevation).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    // SAFETY: token 是上面打开的句柄
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(token);
    }
    ok.is_ok() && elevation.TokenIsElevated != 0
}

/// 系统“动画效果”开关（PRD §5.3.6 需遵循）。
pub fn animations_enabled() -> bool {
    let mut enabled = windows::core::BOOL::from(true);
    // SAFETY: 输出缓冲类型与 SPI_GETCLIENTAREAANIMATION 约定一致
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(std::ptr::from_mut(&mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_err() {
        return true; // 读不到就按开启处理
    }
    enabled.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detected_version_is_plausible() {
        let v = os_version();
        assert!(v.major >= 6, "{v}");
        assert!(v.build > 0, "{v}");
    }

    #[test]
    fn detect_fills_capabilities_consistently() {
        let caps = detect();
        assert_eq!(caps.os, os_version());
        // 材质能力必须互斥：官方 Mica 与两档非公开不可能同时为真
        let undocumented = caps.supports_legacy_mica || caps.supports_legacy_acrylic;
        assert!(!(caps.supports_mica && undocumented));
        // 兜底永远可用
        assert_eq!(
            caps.resolve_material(rolan_core::model::BackdropMaterial::SolidTranslucent),
            rolan_core::model::BackdropMaterial::SolidTranslucent
        );
    }
}
