// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! # rolan-platform-windows
//!
//! [`rolan_platform`] 的 Windows 实现。整个 crate 在非 Windows 目标上编译为空，
//! 因此可以无条件加入 workspace（跨平台检查用 `cargo check --target x86_64-pc-windows-msvc`）。
//!
//! 对照 PRD §7.2 API 映射表：
//!
//! | 能力 | 实现 |
//! | --- | --- |
//! | 全局热键 | `RegisterHotKey` + 消息专用窗口线程 + `WM_HOTKEY` |
//! | 启动应用 | `ShellExecuteExW`（含 verb=`runas`）；UWP 走 `shell:AppsFolder\<AUMID>` |
//! | 取图标 | `IShellItemImageFactory::GetImage`，退化 `SHGetFileInfoW` |
//! | 应用扫描 | 开始菜单双目录递归 + `IShellLink` 解析 + AppsFolder 枚举 |
//! | 托盘 | `Shell_NotifyIconW` + `TaskbarCreated` 重建 |
//! | 材质 | `DwmSetWindowAttribute` / 非公开 `SetWindowCompositionAttribute` / 纯色兜底 |
//! | 防截屏 | `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` |
//! | 生物识别 | WinRT `UserConsentVerifier` |
//! | 文件追踪 | 卷 GUID + `FILE_ID_INFO` + `OpenFileById` |
//! | 自启 | `HKCU\...\Run` 或任务计划程序（提权） |
//! | 单实例 | 命名 Mutex + 广播唤醒消息 |
//! | 焦点归还 | `GetForegroundWindow` + `SetForegroundWindow` |
//! | 窗口显隐 | `ShowWindow(SW_SHOWNA / SW_HIDE)` + `SetWindowPos`（不重建窗口） |

#![cfg(windows)]

pub mod app_scan;
pub mod backdrop;
pub mod biometrics;
pub mod capability;
pub mod file_track;
pub mod foreground;
pub mod hotkey;
pub mod icon;
pub mod launcher;
pub mod monitors;
pub mod single_instance;
pub mod startup;
pub mod system_action;
pub mod tray;
pub mod util;
pub mod window_control;

use rolan_core::persist::DataPaths;
use rolan_platform::PlatformServices;

/// 装配一整套 Windows 平台服务。
pub fn services(paths: &DataPaths) -> PlatformServices {
    let capabilities = capability::detect();
    PlatformServices {
        capabilities,
        hotkeys: Box::new(hotkey::WindowsHotkeyManager::new()),
        launcher: Box::new(launcher::WindowsLauncher::default()),
        icons: Box::new(icon::WindowsIconProvider::new(paths.icons_dir.clone(), true)),
        scanner: Box::new(app_scan::WindowsAppScanner::default()),
        tray: Box::new(tray::WindowsTray::new()),
        autostart: Box::new(startup::WindowsAutoStart::default()),
        backdrop: Box::new(backdrop::WindowsBackdrop::new(capabilities)),
        verifier: Box::new(biometrics::WindowsVerifier),
        system_actions: Box::new(system_action::WindowsSystemActions::new(capabilities)),
        foreground: Box::new(foreground::WindowsForegroundTracker),
        window: Box::new(window_control::WindowsWindowControl),
    }
}

/// OS message threads notify the GPUI executor; there is no repeating idle UI timer.
static SINK: std::sync::OnceLock<async_channel::Sender<()>> = std::sync::OnceLock::new();

pub fn listen() -> async_channel::Receiver<()> {
    let (sender,receiver) = async_channel::bounded(1);
    SINK.set(sender).expect("single desktop host");
    receiver
}
pub fn wake() {
    if let Some(tx) = SINK.get() { let _ = tx.try_send(()); }
}
