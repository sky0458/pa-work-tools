// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 窗口材质、圆角、防截屏、深浅色（PRD §5.7.1、§5.7.2、§5.7.5）。
//!
//! 降级链（探测 → 失败降级 → 写日志，纯色兜底永不缺席）：
//!
//! | 系统 | 方案 | 性质 |
//! | --- | --- | --- |
//! | Win11 22621+ | `DwmSetWindowAttribute(DWMWA_SYSTEMBACKDROP_TYPE)` | 官方 |
//! | Windows 10 1809 至 Windows 11 21H2 | 纯色，无非公开 API | 兜底 |

use rolan_core::model::BackdropMaterial;
use rolan_platform::{BackdropApplier, BackdropOutcome, Capabilities};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DEFAULT, DWMWCP_ROUND, DWM_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW, DWMSBT_NONE,
    DWMSBT_TABBEDWINDOW, DWMSBT_TRANSIENTWINDOW, DwmGetColorizationColor, DwmSetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, SetWindowDisplayAffinity, SetWindowLongPtrW,
    WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WDA_NONE, WS_EX_TOOLWINDOW,
};

/// Windows 窗口效果应用器。
#[derive(Debug)]
pub struct WindowsBackdrop {
    capabilities: Capabilities,
}

impl WindowsBackdrop {
    pub fn new(capabilities: Capabilities) -> Self {
        WindowsBackdrop { capabilities }
    }

    fn hwnd(window: u64) -> HWND {
        HWND(window as *mut std::ffi::c_void)
    }

    /// 官方路径：`DWMWA_SYSTEMBACKDROP_TYPE`。
    fn apply_system_backdrop(window: u64, kind: DWM_SYSTEMBACKDROP_TYPE) -> bool {
        let value = kind.0;
        // SAFETY: window 必须是有效 HWND（由调用方保证）；attribute 与缓冲大小匹配
        unsafe {
            DwmSetWindowAttribute(
                Self::hwnd(window),
                DWMWA_SYSTEMBACKDROP_TYPE,
                std::ptr::from_ref(&value).cast(),
                std::mem::size_of_val(&value) as u32,
            )
            .is_ok()
        }
    }

    fn try_material(&self, window: u64, material: BackdropMaterial) -> bool {
        match material {
            BackdropMaterial::SolidTranslucent => {
                // 关掉系统材质，交给 UI 自己画半透明纯色
                if self.capabilities.os.supports_documented_backdrop(){Self::apply_system_backdrop(window, DWMSBT_NONE);}
                true
            }
            BackdropMaterial::Mica => Self::apply_system_backdrop(window, DWMSBT_MAINWINDOW),
            BackdropMaterial::MicaAlt => Self::apply_system_backdrop(window, DWMSBT_TABBEDWINDOW),
            BackdropMaterial::Acrylic => {
                Self::apply_system_backdrop(window, DWMSBT_TRANSIENTWINDOW)
            }
            BackdropMaterial::LegacyMica => false,
            BackdropMaterial::LegacyAcrylic => false,
        }
    }

    /// 跟随系统深浅色时同步标题栏/边框（无边框窗口下影响阴影与边框色）。
    pub fn set_dark_mode(&self, window: u64, dark: bool) -> bool {
        let value = windows::core::BOOL::from(dark);
        // SAFETY: attribute 与缓冲大小匹配
        unsafe {
            DwmSetWindowAttribute(
                Self::hwnd(window),
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                std::ptr::from_ref(&value).cast(),
                std::mem::size_of_val(&value) as u32,
            )
            .is_ok()
        }
    }
}

impl BackdropApplier for WindowsBackdrop {
    fn apply_material(&self, window: u64, material: BackdropMaterial) -> BackdropOutcome {
        for candidate in material.fallback_chain() {
            if !self.capabilities.supports(candidate) {
                continue;
            }
            if self.try_material(window, candidate) {
                if candidate != material {
                    tracing::info!(
                        requested = ?material,
                        applied = ?candidate,
                        os = %self.capabilities.os,
                        "窗口材质已降级"
                    );
                    return BackdropOutcome::degraded(
                        material,
                        candidate,
                        format!("系统 {} 不支持 {material:?}", self.capabilities.os),
                    );
                }
                return BackdropOutcome::exact(candidate);
            }

        }
        BackdropOutcome::degraded(
            material,
            BackdropMaterial::SolidTranslucent,
            "全部材质路径均失败，使用半透明纯色",
        )
    }

    fn apply_rounded_corners(&self, window: u64, enabled: bool) -> bool {
        if !self.capabilities.supports_rounded_corners {
            return false; // Win10：交给 UI 自绘圆角 + 裁剪
        }
        let preference = if enabled { DWMWCP_ROUND } else { DWMWCP_DEFAULT };
        let value = preference.0;
        // SAFETY: attribute 与缓冲大小匹配
        unsafe {
            DwmSetWindowAttribute(
                Self::hwnd(window),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&value).cast(),
                std::mem::size_of_val(&value) as u32,
            )
            .is_ok()
        }
    }

    fn set_exclude_from_capture(&self, window: u64, enabled: bool) -> bool {
        let affinity = if !enabled {
            WDA_NONE
        } else if self.capabilities.supports_exclude_from_capture {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            // 低于 Win10 2004 退化为 WDA_MONITOR（截图里是黑屏）
            WDA_MONITOR
        };
        // SAFETY: window 为有效 HWND
        unsafe { SetWindowDisplayAffinity(Self::hwnd(window), affinity).is_ok() }
    }

    fn set_tool_window(&self, window: u64, enabled: bool) -> bool {
        let hwnd = Self::hwnd(window);
        // SAFETY: 读改写窗口扩展样式
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let flag = WS_EX_TOOLWINDOW.0 as isize;
            let updated = if enabled {
                current | flag
            } else {
                current & !flag
            };
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, updated);
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) == updated
        }
    }

    fn system_is_dark(&self) -> bool {
        // 读不到时按浅色处理
        read_apps_use_light_theme().unwrap_or(1) == 0
    }

    fn system_accent_color(&self) -> Option<u32> {
        let mut color: u32 = 0;
        let mut opaque = windows::core::BOOL::from(false);
        // SAFETY: 两个输出参数均为合法指针
        let ok = unsafe { DwmGetColorizationColor(&mut color, &mut opaque) };
        ok.ok().map(|()| color & 0x00FF_FFFF)
    }
}

/// 读注册表 `AppsUseLightTheme`（PRD §5.7.1）。1 = 浅色，0 = 深色。
pub fn read_apps_use_light_theme() -> Option<u32> {
    read_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    )
}

/// 读注册表 `SystemUsesLightTheme`。
pub fn transparency_allowed() -> bool {
    #[repr(C)] struct Contrast { size:u32, flags:u32, scheme:*mut u16 }
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW,SYSTEM_PARAMETERS_INFO_ACTION,SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let mut high=Contrast{size:std::mem::size_of::<Contrast>() as u32,flags:0,scheme:std::ptr::null_mut()};
    // SAFETY: SPI_GETHIGHCONTRAST only reads, no writes to system settings.
    let ok=unsafe{SystemParametersInfoW(SYSTEM_PARAMETERS_INFO_ACTION(0x42),high.size,Some(std::ptr::from_mut(&mut high).cast()),SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0))};
    ok.is_ok() && (high.flags & 1)==0 && read_dword(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize","EnableTransparency")==Some(1)
}

pub fn read_system_uses_light_theme() -> Option<u32> {
    read_dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "SystemUsesLightTheme",
    )
}

fn read_dword(subkey: &str, name: &str) -> Option<u32> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    let key_name = crate::util::WideString::new(subkey);
    let value_name = crate::util::WideString::new(name);
    let mut key = HKEY::default();
    // SAFETY: 参数均为合法宽字符串与输出指针
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            key_name.as_pcwstr(),
            None,
            KEY_READ,
            &mut key,
        )
    }
    .is_err()
    {
        return None;
    }
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: 输出缓冲为 u32，size 与之匹配
    let queried = unsafe {
        RegQueryValueExW(
            key,
            value_name.as_pcwstr(),
            None,
            None,
            Some(std::ptr::from_mut(&mut value).cast()),
            Some(&mut size),
        )
    };
    // SAFETY: key 由上面打开
    unsafe {
        let _ = RegCloseKey(key);
    }
    queried.is_ok().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_platform::OsVersion;

    fn caps(build: u32) -> Capabilities {
        Capabilities::from_windows_version(OsVersion::new(10, 0, build))
    }

    #[test]
    fn invalid_window_handle_degrades_to_solid_without_panicking() {
        // 传一个必然无效的句柄：所有系统调用都应失败，最终落到纯色兜底
        let b = WindowsBackdrop::new(caps(22631));
        let out = b.apply_material(0xDEAD_BEEF, BackdropMaterial::Mica);
        assert_eq!(out.requested, BackdropMaterial::Mica);
        assert!(out.applied == BackdropMaterial::SolidTranslucent || !out.is_degraded());
    }

    #[test]
    fn rounded_corners_unsupported_on_win10() {
        let b = WindowsBackdrop::new(caps(19041));
        assert!(!b.apply_rounded_corners(0xDEAD_BEEF, true), "Win10 应返回 false 交给自绘");
    }

    #[test]
    fn theme_registry_is_readable() {
        // 该值在所有 Win10 1809+ 上都存在
        let light = read_apps_use_light_theme();
        assert!(light.is_some(), "AppsUseLightTheme 应可读");
        assert!(matches!(light, Some(0) | Some(1)));
        let _ = read_system_uses_light_theme();
    }

    #[test]
    fn system_dark_flag_matches_registry() {
        let b = WindowsBackdrop::new(caps(22631));
        let expected = read_apps_use_light_theme().unwrap_or(1) == 0;
        assert_eq!(b.system_is_dark(), expected);
    }

    #[test]
    fn accent_color_is_rgb_only() {
        let b = WindowsBackdrop::new(caps(22631));
        if let Some(color) = b.system_accent_color() {
            assert_eq!(color & 0xFF00_0000, 0, "不应带 alpha 位");
        }
    }
}
