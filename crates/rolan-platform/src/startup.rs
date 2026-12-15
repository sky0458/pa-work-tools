// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 开机自启（PRD §5.11.3、§5.3.7）。
//!
//! - 默认写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//!   （能在“启动应用”里被看到和禁用，语义最接近 macOS 的 `SMAppService`）；
//! - 开启提权模式时改用**任务计划程序**创建“以最高权限运行”的登录触发任务
//!   （注册表 Run 项无法免 UAC 提权启动）。

/// 自启方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AutoStartMode {
    /// 不自启
    #[default]
    Disabled,
    /// `HKCU\...\Run`
    Registry,
    /// 任务计划程序 + 最高权限
    ElevatedTask,
}

impl AutoStartMode {
    /// 由设置推导应使用哪种方式。
    pub fn from_settings(launch_at_login: bool, elevated: bool) -> AutoStartMode {
        match (launch_at_login, elevated) {
            (false, _) => AutoStartMode::Disabled,
            (true, false) => AutoStartMode::Registry,
            (true, true) => AutoStartMode::ElevatedTask,
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            AutoStartMode::Disabled => "不随 Windows 启动",
            AutoStartMode::Registry => "随 Windows 启动（普通权限，可在“启动应用”中禁用）",
            AutoStartMode::ElevatedTask => {
                "以管理员身份随 Windows 启动（任务计划程序，热键可在提权窗口生效；\
                 代价：从非提权资源管理器拖入会被 UIPI 阻断）"
            }
        }
    }
}

/// 注册表 Run 键路径与值名。
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Run 键里的值名 / 计划任务名。
pub const AUTOSTART_NAME: &str = "PA Work Tools";

/// 自启服务。
pub trait AutoStartService: Send {
    /// 当前实际生效的方式（从系统读回，用于设置页显示真实状态）。
    fn current_mode(&self) -> AutoStartMode;
    /// 切换到目标方式，需要负责清理另一种方式的残留。
    fn apply(&mut self, mode: AutoStartMode) -> anyhow::Result<()>;
}

/// 内存实现。
#[derive(Debug, Default)]
pub struct NoopAutoStart {
    pub mode: AutoStartMode,
    pub history: Vec<AutoStartMode>,
}

impl AutoStartService for NoopAutoStart {
    fn current_mode(&self) -> AutoStartMode {
        self.mode
    }

    fn apply(&mut self, mode: AutoStartMode) -> anyhow::Result<()> {
        self.mode = mode;
        self.history.push(mode);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_derivation_matches_prd() {
        assert_eq!(
            AutoStartMode::from_settings(false, false),
            AutoStartMode::Disabled
        );
        assert_eq!(
            AutoStartMode::from_settings(false, true),
            AutoStartMode::Disabled,
            "关掉自启时提权开关无意义"
        );
        assert_eq!(
            AutoStartMode::from_settings(true, false),
            AutoStartMode::Registry
        );
        assert_eq!(
            AutoStartMode::from_settings(true, true),
            AutoStartMode::ElevatedTask
        );
    }

    #[test]
    fn elevated_description_warns_about_uipi() {
        // PRD §5.3.7：提权模式的真实代价必须在设置页写清楚
        let text = AutoStartMode::ElevatedTask.description();
        assert!(text.contains("UIPI"));
        assert!(text.contains("管理员"));
    }

    #[test]
    fn apply_records_transitions() {
        let mut svc = NoopAutoStart::default();
        assert_eq!(svc.current_mode(), AutoStartMode::Disabled);
        svc.apply(AutoStartMode::Registry).unwrap();
        svc.apply(AutoStartMode::ElevatedTask).unwrap();
        assert_eq!(svc.current_mode(), AutoStartMode::ElevatedTask);
        assert_eq!(
            svc.history,
            vec![AutoStartMode::Registry, AutoStartMode::ElevatedTask]
        );
    }

    #[test]
    fn run_key_path_is_hkcu_relative() {
        assert_eq!(RUN_KEY, r"Software\Microsoft\Windows\CurrentVersion\Run");
        assert_eq!(AUTOSTART_NAME, "PA Work Tools");
    }
}
