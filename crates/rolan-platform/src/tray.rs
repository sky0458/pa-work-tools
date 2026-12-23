// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 托盘常驻（PRD §5.3.3）。
//!
//! Windows 侧用 `Shell_NotifyIcon`，必须监听 `TaskbarCreated` 广播消息，
//! 在资源管理器崩溃重启后重建图标；图标需按 DPI 提供 16/20/24/32px 多尺寸。

/// 托盘菜单命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    /// 键盘激活／菜单「快速启动」：呼出 / 隐藏
    Toggle,
    /// The pointer's left click. The host decides which window to show.
    LeftClick,
    Presence(bool),
    Workbench, Controller, Host, Power, Wheel, Refresh,
    OpenSettings,
    OpenDataFolder,
    Notes,
    HideNotes,
    Restart,
    Quit,
}

impl TrayCommand {
    /// 右键菜单项（PRD §5.3.3：设置 / 打开数据目录 / 重启 / 退出）。
    pub const MENU: &'static [TrayCommand] = &[
        TrayCommand::Workbench, TrayCommand::Toggle, TrayCommand::Controller, TrayCommand::Host,
        TrayCommand::Power, TrayCommand::Wheel, TrayCommand::OpenSettings,
        TrayCommand::OpenDataFolder,
        TrayCommand::Notes, TrayCommand::HideNotes,
        TrayCommand::Restart,
        TrayCommand::Quit,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TrayCommand::Presence(_) => "托盘状态",
            TrayCommand::Workbench => "显示工作台",
            TrayCommand::Toggle => "快速启动",
            TrayCommand::LeftClick => "托盘左键单击",
            TrayCommand::Controller => "远程浮窗 · 显示 / 隐藏",
            TrayCommand::Host => "返回本机桌面",
            TrayCommand::Power => "保持唤醒 · 继续 / 暂停",
            TrayCommand::Wheel => "罗技设备",
            TrayCommand::Refresh => "刷新工作区",
            TrayCommand::OpenSettings => "设置",
            TrayCommand::OpenDataFolder => "打开数据目录",
            TrayCommand::Notes => "便签 · 显示",
            TrayCommand::HideNotes => "便签 · 隐藏全部（含固定）",
            TrayCommand::Restart => "重启",
            TrayCommand::Quit => "退出",
        }
    }
}

/// 托盘图标需要提供的尺寸档位（按 DPI 选取）。
pub const TRAY_ICON_SIZES: &[u32] = &[16, 20, 24, 32];

/// 按 DPI 缩放挑一个托盘图标尺寸。
pub fn tray_icon_size(scale: f32) -> u32 {
    let want = (16.0 * scale.max(1.0)).round() as u32;
    TRAY_ICON_SIZES
        .iter()
        .copied()
        .find(|s| *s >= want)
        .unwrap_or(32)
}

/// Dispatchability, not the contents of private profiles or saved devices.
#[derive(Clone,Copy,Debug,Default)]
pub struct Availability{pub launcher:bool,pub remote:bool,pub controller:bool,pub wheel:bool,pub power:bool}
impl Availability{
    pub fn menu(self,command:TrayCommand)->(String,bool){
        let enabled=match command{
            TrayCommand::Toggle|TrayCommand::OpenDataFolder=>self.launcher,
            TrayCommand::Controller|TrayCommand::Host=>self.remote,
            TrayCommand::Power=>self.power,
            TrayCommand::Wheel=>self.wheel,
            _=>true,
        };
        let label=if command==TrayCommand::Controller{
            if self.controller{"隐藏远程浮窗"}else{"显示远程浮窗"}
        }else{command.label()};
        if enabled{(label.to_owned(),true)}else{(format!("{label} · 未启用"),false)}
    }
}
#[doc(hidden)]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum TrayProtocol { Legacy=1, Version4=4 }

#[doc(hidden)]
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct TrayRegistration {
    pub hwnd:u64,
    pub protocol:TrayProtocol,
}

/// 托盘图标。
pub trait TrayIcon: Send {
    #[doc(hidden)]
    fn shell_registration(&self)->Option<TrayRegistration>{None}
    fn set_availability(&self,_state:Availability){}
    /// 安装 / 重建托盘图标。资源管理器重启后需再次调用。
    fn install(&mut self) -> anyhow::Result<()>;
    fn remove(&mut self);
    /// 气泡提示（异常兜底用，不弹崩溃对话框，PRD §6 稳定性）。
    fn notify(&self, title: &str, body: &str);
    /// 取出待处理的托盘命令。
    fn poll_commands(&mut self) -> Vec<TrayCommand>;
}

/// 空实现。
#[derive(Debug, Default)]
pub struct NoopTray {
    pub installed: bool,
    pending: Vec<TrayCommand>,
    pub notifications: Vec<(String, String)>,
}

impl NoopTray {
    pub fn simulate(&mut self, command: TrayCommand) {
        self.pending.push(command);
    }
}

impl TrayIcon for NoopTray {
    fn install(&mut self) -> anyhow::Result<()> {
        self.installed = true;
        Ok(())
    }

    fn remove(&mut self) {
        self.installed = false;
    }

    fn notify(&self, _title: &str, _body: &str) {}

    fn poll_commands(&mut self) -> Vec<TrayCommand> {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gated_modules_keep_a_path_to_settings(){
        let state=Availability::default();
        assert!(!state.menu(TrayCommand::Power).1);
        assert!(!state.menu(TrayCommand::Host).1);
        assert!(state.menu(TrayCommand::OpenSettings).1);
        assert!(state.menu(TrayCommand::Workbench).1);
        assert_eq!(Availability{remote:true,controller:true,..state}.menu(TrayCommand::Controller),("隐藏远程浮窗".to_owned(),true));
    }
    #[test]
    fn menu_matches_prd() {
        let labels: Vec<&str> = TrayCommand::MENU.iter().map(|c| c.label()).collect();
        assert_eq!(labels, vec!["显示工作台","快速启动","远程浮窗 · 显示 / 隐藏","返回本机桌面","保持唤醒 · 继续 / 暂停","罗技设备","设置", "打开数据目录", "便签 · 显示", "便签 · 隐藏全部（含固定）", "重启", "退出"]);
    }

    #[test]
    fn tray_icon_size_follows_dpi() {
        assert_eq!(tray_icon_size(1.0), 16);
        assert_eq!(tray_icon_size(1.25), 20);
        assert_eq!(tray_icon_size(1.5), 24);
        assert_eq!(tray_icon_size(2.0), 32);
        assert_eq!(tray_icon_size(3.0), 32);
    }

    #[test]
    fn install_then_rebuild_after_taskbar_restart() {
        let mut tray = NoopTray::default();
        tray.install().unwrap();
        assert!(tray.installed);
        // 模拟资源管理器崩溃：图标消失后需重建
        tray.remove();
        assert!(!tray.installed);
        tray.install().unwrap();
        assert!(tray.installed);
    }

    #[test]
    fn commands_are_drained() {
        let mut tray = NoopTray::default();
        tray.simulate(TrayCommand::Toggle);
        tray.simulate(TrayCommand::Quit);
        assert_eq!(
            tray.poll_commands(),
            vec![TrayCommand::Toggle, TrayCommand::Quit]
        );
        assert!(tray.poll_commands().is_empty());
    }
}
