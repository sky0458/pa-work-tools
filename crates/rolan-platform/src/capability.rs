// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 系统能力探测（PRD §5.7.2、§5.7.5、§6 兼容性）。
//!
//! 所有非公开 / 版本相关能力都必须先探测再用，失败走降级并写日志。

use rolan_core::model::BackdropMaterial;

/// 操作系统版本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OsVersion {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
}

impl OsVersion {
    pub const fn new(major: u32, minor: u32, build: u32) -> Self {
        OsVersion {
            major,
            minor,
            build,
        }
    }

    /// PA：最低 Windows 10 版本 1809（build 17763）。
    pub const MIN_SUPPORTED_WINDOWS_BUILD: u32 = 17763;
    /// Win11 起始 build。
    pub const WINDOWS_11_BUILD: u32 = 22000;
    /// Win11 22H2，官方 `DWMWA_SYSTEMBACKDROP_TYPE` 起始 build。
    pub const WINDOWS_11_22H2_BUILD: u32 = 22621;

    pub fn is_windows_11(&self) -> bool {
        self.build >= Self::WINDOWS_11_BUILD
    }

    pub fn supports_documented_backdrop(&self) -> bool {
        self.build >= Self::WINDOWS_11_22H2_BUILD
    }

    pub fn meets_minimum(&self) -> bool {
        self.build >= Self::MIN_SUPPORTED_WINDOWS_BUILD
    }
}

impl std::fmt::Display for OsVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.build)
    }
}

/// 探测到的能力集合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    pub os: OsVersion,
    /// `DWMWA_SYSTEMBACKDROP_TYPE`（Win11 22621+，官方）
    pub supports_mica: bool,
    /// 未文档化 `DWMWA_MICA_EFFECT`(1029)（Win11 21H2）
    pub supports_legacy_mica: bool,
    /// 未文档化 `SetWindowCompositionAttribute`（Win10）
    pub supports_legacy_acrylic: bool,
    /// `DWMWA_WINDOW_CORNER_PREFERENCE`（Win11）
    pub supports_rounded_corners: bool,
    /// `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`（Win10 2004+）
    pub supports_exclude_from_capture: bool,
    /// Windows Hello / PIN（WinRT `UserConsentVerifier`）
    pub supports_user_verification: bool,
    /// 当前进程是否以管理员身份运行（PRD §5.3.7）
    pub is_elevated: bool,
    /// 系统“动画效果”开关（`SPI_GETCLIENTAREAANIMATION`）
    pub animations_enabled: bool,
}

impl Capabilities {
    /// 未探测状态：一切按最保守假设，全部走兜底路径。
    pub const fn unknown() -> Self {
        Capabilities {
            os: OsVersion::new(0, 0, 0),
            supports_mica: false,
            supports_legacy_mica: false,
            supports_legacy_acrylic: false,
            supports_rounded_corners: false,
            supports_exclude_from_capture: false,
            supports_user_verification: false,
            is_elevated: false,
            animations_enabled: true,
        }
    }

    /// 由 Windows 版本号推导材质相关能力（PRD §5.7.2 表格）。
    pub fn from_windows_version(os: OsVersion) -> Self {
        Capabilities {
            os,
            supports_mica: os.supports_documented_backdrop(),
            supports_legacy_mica: false,
            supports_legacy_acrylic: false,
            supports_rounded_corners: os.is_windows_11(),
            supports_exclude_from_capture: os.build>=19041,
            supports_user_verification: true,
            is_elevated: false,
            animations_enabled: true,
        }
    }

    /// 某档材质当前是否可用。
    pub fn supports(&self, material: BackdropMaterial) -> bool {
        match material {
            BackdropMaterial::SolidTranslucent => true,
            BackdropMaterial::Mica | BackdropMaterial::MicaAlt | BackdropMaterial::Acrylic => {
                self.supports_mica
            }
            BackdropMaterial::LegacyMica => self.supports_legacy_mica,
            BackdropMaterial::LegacyAcrylic => self.supports_legacy_acrylic,
        }
    }

    /// 沿降级链找出第一个当前系统支持的材质（PRD §5.7.2）。
    pub fn resolve_material(&self, preferred: BackdropMaterial) -> BackdropMaterial {
        preferred
            .fallback_chain()
            .into_iter()
            .find(|m| self.supports(*m))
            .unwrap_or(BackdropMaterial::SolidTranslucent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_11_22h2_gets_documented_mica() {
        let caps = Capabilities::from_windows_version(OsVersion::new(10, 0, 22621));
        assert!(caps.supports_mica);
        assert!(!caps.supports_legacy_mica);
        assert!(!caps.supports_legacy_acrylic);
        assert!(caps.supports_rounded_corners);
        assert_eq!(caps.resolve_material(BackdropMaterial::Mica), BackdropMaterial::Mica);
        assert_eq!(
            caps.resolve_material(BackdropMaterial::Acrylic),
            BackdropMaterial::Acrylic
        );
    }

    #[test]
    fn windows_11_21h2_uses_flat() {
        let caps = Capabilities::from_windows_version(OsVersion::new(10, 0, 22000));
        assert!(!caps.supports_mica);
        assert!(!caps.supports_legacy_mica);
        assert_eq!(
            caps.resolve_material(BackdropMaterial::Mica),
            BackdropMaterial::SolidTranslucent
        );
    }

    #[test]
    fn windows_10_2004_uses_flat() {
        let caps = Capabilities::from_windows_version(OsVersion::new(10, 0, 19041));
        assert!(!caps.supports_mica);
        assert!(!caps.supports_legacy_mica);
        assert!(!caps.supports_legacy_acrylic);
        assert!(caps.supports_exclude_from_capture, "Win10 2004+ 支持防截屏");
        assert!(!caps.supports_rounded_corners, "Win10 需自绘圆角");
        assert_eq!(
            caps.resolve_material(BackdropMaterial::Mica),
            BackdropMaterial::SolidTranslucent
        );
    }

    #[test]
    fn supported_floor_is_not_the_backdrop_or_privacy_floor() {
        let caps=Capabilities::from_windows_version(OsVersion::new(10,0,17763));
        assert!(caps.meets_minimum_os());
        assert!(!caps.supports_exclude_from_capture);
        assert_eq!(caps.resolve_material(BackdropMaterial::Acrylic),BackdropMaterial::SolidTranslucent);
    }

    #[test]
    fn below_minimum_version_gets_solid_only() {
        let caps = Capabilities::from_windows_version(OsVersion::new(10, 0, 17762));
        assert!(!caps.meets_minimum_os());
        assert!(!caps.supports_legacy_acrylic);
        assert!(!caps.supports_exclude_from_capture);
        assert_eq!(
            caps.resolve_material(BackdropMaterial::Mica),
            BackdropMaterial::SolidTranslucent
        );
    }

    #[test]
    fn unknown_capabilities_always_resolve_to_solid() {
        let caps = Capabilities::unknown();
        for m in [
            BackdropMaterial::Mica,
            BackdropMaterial::MicaAlt,
            BackdropMaterial::Acrylic,
            BackdropMaterial::LegacyMica,
            BackdropMaterial::LegacyAcrylic,
        ] {
            assert_eq!(caps.resolve_material(m), BackdropMaterial::SolidTranslucent);
        }
    }

    #[test]
    fn version_display_and_predicates() {
        let v = OsVersion::new(10, 0, 22631);
        assert_eq!(v.to_string(), "10.0.22631");
        assert!(v.is_windows_11());
        assert!(v.supports_documented_backdrop());
        assert!(v.meets_minimum());
    }
}

impl Capabilities {
    /// 当前系统是否达到 PRD 规定的最低版本。
    pub fn meets_minimum_os(&self) -> bool {
        self.os.meets_minimum()
    }
}
