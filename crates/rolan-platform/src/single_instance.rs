// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 单实例（PRD §5.11.4，Windows 新增必做项）。
//!
//! 命名 Mutex 抢占；第二次启动时通过 `WM_COPYDATA` / 命名管道唤醒已有实例后自行退出。
//! 不做这个的直接后果是热键会重复注册失败。

/// 命名 Mutex 的名字。
pub const MUTEX_NAME: &str = "Local\\PaWorkTools.Gpui.Mutex";
/// 唤醒已有实例时使用的自定义消息标识。
pub const WAKE_MESSAGE: &str = "PaWorkTools.Gpui.Wake";

/// 抢占结果。
#[derive(Debug)]
pub enum InstanceGuard {
    /// 本进程是首个实例，持有守卫
    Primary(Box<dyn std::any::Any + Send>),
    /// 已有实例在运行；已尝试唤醒它，本进程应立即退出
    AlreadyRunning { woke_existing: bool },
}

impl InstanceGuard {
    pub fn is_primary(&self) -> bool {
        matches!(self, InstanceGuard::Primary(_))
    }
}

/// 单实例服务。
pub trait SingleInstance {
    /// 尝试成为唯一实例。
    fn acquire(&self) -> InstanceGuard;
}

/// 始终成功的实现（测试与非 Windows 平台）。
#[derive(Debug, Default)]
pub struct AlwaysPrimary;

impl SingleInstance for AlwaysPrimary {
    fn acquire(&self) -> InstanceGuard {
        InstanceGuard::Primary(Box::new(()))
    }
}

/// 模拟“已有实例在跑”的实现。
#[derive(Debug, Default)]
pub struct AlwaysSecondary {
    pub wake_succeeds: bool,
}

impl SingleInstance for AlwaysSecondary {
    fn acquire(&self) -> InstanceGuard {
        InstanceGuard::AlreadyRunning {
            woke_existing: self.wake_succeeds,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_guard_is_recognised() {
        assert!(AlwaysPrimary.acquire().is_primary());
    }

    #[test]
    fn secondary_reports_wake_result() {
        let guard = AlwaysSecondary { wake_succeeds: true }.acquire();
        assert!(!guard.is_primary());
        match guard {
            InstanceGuard::AlreadyRunning { woke_existing } => assert!(woke_existing),
            _ => panic!("expected AlreadyRunning"),
        }
    }

    #[test]
    fn names_are_stable() {
        assert!(MUTEX_NAME.starts_with("Local\\"));
        assert_eq!(WAKE_MESSAGE, "PaWorkTools.Gpui.Wake");
    }
}
