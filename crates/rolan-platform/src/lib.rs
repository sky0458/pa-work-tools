//! # rolan-platform
//!
//! 平台能力抽象层。UI 与核心逻辑只依赖这里的 trait，具体实现按平台切换
//! （`rolan-platform-windows` / `rolan-platform-macos`）。
//!
//! 这样做的目的：
//! 1. PRD 的首要目标是 Windows，但代码不锁死在 Windows；
//! 2. 平台 API 全部可 mock，UI 逻辑可以在任何机器上单测；
//! 3. 非公开 API（Win10 毛玻璃、深浅色注册表）的“探测 + 降级 + 写日志”
//!    统一收敛在实现里，抽象层只暴露“成功用了哪一档”。

pub mod app_scan;
pub mod backdrop;
pub mod biometrics;
pub mod capability;
pub mod foreground;
pub mod hotkey;
pub mod icon;
pub mod launcher;
pub mod single_instance;
pub mod startup;
pub mod system_action;
pub mod tray;
pub mod window_control;

pub use app_scan::{AppScanner, InstalledApp, NoopAppScanner};
pub use backdrop::{BackdropApplier, BackdropOutcome, NoopBackdropApplier};
pub use biometrics::{NoopVerifier, UserVerifier, VerificationOutcome};
pub use capability::{Capabilities, OsVersion};
pub use foreground::{ForegroundTracker, NoopForegroundTracker};
pub use hotkey::{HotkeyBinding, HotkeyError, HotkeyEvent, HotkeyManager, NoopHotkeyManager};
pub use icon::{IconBitmap, IconProvider, IconRequest, NoopIconProvider};
pub use launcher::{LaunchError, LaunchRequest, Launcher, NoopLauncher};
pub use single_instance::{InstanceGuard, SingleInstance};
pub use startup::{AutoStartMode, AutoStartService, NoopAutoStart};
pub use system_action::{NoopSystemActions, SystemActionError, SystemActions};
pub use tray::{NoopTray, TrayCommand, TrayIcon};
pub use window_control::{NoopWindowControl, ShowMode, WindowControl};

/// 平台服务集合。组合根一次性装配好后交给 UI。
pub struct PlatformServices {
    pub capabilities: Capabilities,
    pub hotkeys: Box<dyn HotkeyManager>,
    pub launcher: Box<dyn Launcher>,
    pub icons: Box<dyn IconProvider>,
    pub scanner: Box<dyn AppScanner>,
    pub tray: Box<dyn TrayIcon>,
    pub autostart: Box<dyn AutoStartService>,
    pub backdrop: Box<dyn BackdropApplier>,
    pub verifier: Box<dyn UserVerifier>,
    pub system_actions: Box<dyn SystemActions>,
    pub foreground: Box<dyn ForegroundTracker>,
    pub window: Box<dyn WindowControl>,
}

impl PlatformServices {
    /// 全 no-op 实现，用于测试与尚未适配的平台。
    pub fn noop() -> Self {
        PlatformServices {
            capabilities: Capabilities::unknown(),
            hotkeys: Box::new(NoopHotkeyManager::default()),
            launcher: Box::new(NoopLauncher::default()),
            icons: Box::new(NoopIconProvider),
            scanner: Box::new(NoopAppScanner),
            tray: Box::new(NoopTray::default()),
            autostart: Box::new(NoopAutoStart::default()),
            backdrop: Box::new(NoopBackdropApplier),
            verifier: Box::new(NoopVerifier),
            system_actions: Box::new(NoopSystemActions::default()),
            foreground: Box::new(NoopForegroundTracker),
            window: Box::new(NoopWindowControl),
        }
    }
}

impl std::fmt::Debug for PlatformServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlatformServices")
            .field("capabilities", &self.capabilities)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_services_assemble() {
        let services = PlatformServices::noop();
        assert!(!services.capabilities.supports_mica);
        assert!(format!("{services:?}").contains("PlatformServices"));
    }
}
