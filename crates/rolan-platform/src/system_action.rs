//! 内置系统操作（PRD §5.6）。
//!
//! 全部为官方或长期稳定的 Win32/COM API，**不需要任何权限授权弹窗**
//! （macOS 版的自动化权限引导与 `PermissionGuide` 在此全部删除）。
//!
//! 三条规则：
//! - §5.6.1 破坏性操作保留系统自带确认，不绕过；
//! - §5.6.2 非公开实现（切换深浅色）失败时静默降级 + 写日志，不弹错误框；
//! - §5.6.3 需要提权的操作在非提权模式下失败时，提示“需以管理员身份运行”。

use rolan_core::model::SystemAction;

/// 执行失败原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SystemActionError {
    /// PRD §5.6.3：引导用户去开提权模式
    #[error("此操作需以管理员身份运行")]
    NeedsElevation,
    /// PRD §5.6.2：非公开 API 失效，静默降级
    #[error("系统接口不可用（已记录日志）：{0}")]
    Unavailable(String),
    #[error("当前平台不支持：{0}")]
    Unsupported(String),
    #[error("执行失败：{0}")]
    Other(String),
}

impl SystemActionError {
    /// 是否应该弹提示给用户看。非公开 API 失效只写日志（§5.6.2）。
    pub fn should_notify_user(&self) -> bool {
        !matches!(self, SystemActionError::Unavailable(_))
    }
}

/// 系统操作执行器。
pub trait SystemActions: Send {
    fn perform(&self, action: SystemAction) -> Result<(), SystemActionError>;

    /// 该操作在当前系统 / 当前权限下是否可用（用于设置页灰显）。
    fn is_supported(&self, action: SystemAction) -> bool;
}

/// 记录调用而不真正执行。
#[derive(Debug, Default)]
pub struct NoopSystemActions {
    pub performed: std::sync::Mutex<Vec<SystemAction>>,
    /// 模拟不支持的操作
    pub unsupported: Vec<SystemAction>,
    /// 模拟需要提权的操作
    pub needs_elevation: Vec<SystemAction>,
}

impl NoopSystemActions {
    pub fn recorded(&self) -> Vec<SystemAction> {
        self.performed.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

impl SystemActions for NoopSystemActions {
    fn perform(&self, action: SystemAction) -> Result<(), SystemActionError> {
        if self.needs_elevation.contains(&action) {
            return Err(SystemActionError::NeedsElevation);
        }
        if self.unsupported.contains(&action) {
            return Err(SystemActionError::Unsupported(
                action.display_name().to_string(),
            ));
        }
        if let Ok(mut v) = self.performed.lock() {
            v.push(action);
        }
        Ok(())
    }

    fn is_supported(&self, action: SystemAction) -> bool {
        !self.unsupported.contains(&action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undocumented_failure_is_silent() {
        // PRD §5.6.2：切换深浅色失败只写日志，不弹错误框
        let err = SystemActionError::Unavailable("AppsUseLightTheme 写入失败".into());
        assert!(!err.should_notify_user());
        assert!(SystemActionError::NeedsElevation.should_notify_user());
        assert!(SystemActionError::Other("x".into()).should_notify_user());
    }

    #[test]
    fn elevation_required_actions_report_clearly() {
        // PRD §5.6.3
        let svc = NoopSystemActions {
            needs_elevation: vec![SystemAction::Restart],
            ..Default::default()
        };
        let err = svc.perform(SystemAction::Restart).unwrap_err();
        assert_eq!(err, SystemActionError::NeedsElevation);
        assert_eq!(err.to_string(), "此操作需以管理员身份运行");
    }

    #[test]
    fn supported_actions_are_recorded() {
        let svc = NoopSystemActions::default();
        svc.perform(SystemAction::LockScreen).unwrap();
        svc.perform(SystemAction::ToggleMute).unwrap();
        assert_eq!(
            svc.recorded(),
            vec![SystemAction::LockScreen, SystemAction::ToggleMute]
        );
    }

    #[test]
    fn unsupported_actions_are_greyed_out() {
        let svc = NoopSystemActions {
            unsupported: vec![SystemAction::Hibernate],
            ..Default::default()
        };
        assert!(!svc.is_supported(SystemAction::Hibernate));
        assert!(svc.is_supported(SystemAction::Sleep));
        assert!(svc.perform(SystemAction::Hibernate).is_err());
    }

    #[test]
    fn all_prd_actions_are_addressable() {
        let svc = NoopSystemActions::default();
        for action in SystemAction::ALL {
            svc.perform(*action).unwrap();
        }
        assert_eq!(svc.recorded().len(), SystemAction::ALL.len());
    }
}
