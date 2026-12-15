// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 隐藏时锁定的用户验证（PRD §5.7.4）。
//!
//! Windows 侧走 WinRT `UserConsentVerifier.RequestVerificationAsync`
//! （Windows Hello / PIN）。无 Hello / 无 PIN 的账户保持锁定并提示。

/// 验证结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerificationOutcome {
    /// 验证通过
    Verified,
    /// 用户取消或验证失败
    Denied,
    /// 设备不具备验证能力 → 按 PRD 保持锁定并提示
    Unavailable { reason: String },
}

impl VerificationOutcome {
    /// 是否应该解锁面板。
    ///
    /// PRD §5.7.4：无 Hello / 无 PIN 的账户保持锁定。
    pub fn should_unlock(&self) -> bool {
        matches!(
            self,
            VerificationOutcome::Verified
        )
    }

    /// 需要给用户看的提示（None 表示无需提示）。
    pub fn user_message(&self) -> Option<String> {
        match self {
            VerificationOutcome::Verified => None,
            VerificationOutcome::Denied => Some("验证未通过，面板保持锁定".into()),
            VerificationOutcome::Unavailable { reason } => {
                Some(format!("此账户无法使用 Windows Hello / PIN 验证（{reason}），保持锁定"))
            }
        }
    }
}

/// 用户验证器。
pub trait UserVerifier: Send {
    /// 当前设备是否可用。
    fn is_available(&self) -> bool;
    /// 发起一次验证（同步阻塞，调用方负责在 UI 上给出等待态）。
    fn verify(&self, reason: &str) -> VerificationOutcome;
}

/// 空实现：报告不可用 → 保持锁定。
#[derive(Debug)]
pub struct NoopVerifier;

impl UserVerifier for NoopVerifier {
    fn is_available(&self) -> bool {
        false
    }

    fn verify(&self, _reason: &str) -> VerificationOutcome {
        VerificationOutcome::Unavailable {
            reason: "当前平台未实现".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_denies_and_notifies() {
        let v = NoopVerifier;
        assert!(!v.is_available());
        let out = v.verify("解锁 Rolan");
        assert!(!out.should_unlock(), "PRD §5.7.4：无 Hello/PIN 保持锁定");
        assert!(out.user_message().unwrap().contains("保持锁定"));
    }

    #[test]
    fn denied_keeps_panel_locked() {
        let out = VerificationOutcome::Denied;
        assert!(!out.should_unlock());
        assert!(out.user_message().unwrap().contains("保持锁定"));
    }

    #[test]
    fn verified_needs_no_message() {
        let out = VerificationOutcome::Verified;
        assert!(out.should_unlock());
        assert!(out.user_message().is_none());
    }
}
