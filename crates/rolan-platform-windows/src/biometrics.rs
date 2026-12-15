// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! Windows Hello / PIN 验证（PRD §5.7.4）。
//!
//! WinRT `UserConsentVerifier.RequestVerificationAsync`。
//! 无 Hello / 无 PIN 的账户按 PRD 保持锁定并提示。
//!
//! 这里不引入 async 运行时：验证是一次模态交互，直接轮询 `IAsyncOperation` 状态即可。

use std::time::{Duration, Instant};

use rolan_platform::{UserVerifier, VerificationOutcome};
use windows_future::{AsyncStatus, IAsyncOperation};
use windows::Security::Credentials::UI::{
    UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
};
use windows::core::{HSTRING, RuntimeType};

/// 等待验证的最长时间：用户可能盯着 Hello 弹窗发呆。
const JOIN_TIMEOUT: Duration = Duration::from_secs(120);

/// 阻塞等待一个 WinRT 异步操作完成。
fn join<T>(operation: IAsyncOperation<T>, timeout: Duration) -> windows::core::Result<T>
where
    T: RuntimeType + 'static,
{
    let deadline = Instant::now() + timeout;
    loop {
        match operation.Status()? {
            AsyncStatus::Started => {
                if Instant::now() >= deadline {
                    return Err(windows::core::Error::new(
                        windows::Win32::Foundation::ERROR_TIMEOUT.to_hresult(),
                        "等待验证超时",
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => return operation.GetResults(),
        }
    }
}

/// 设备是否具备 Hello / PIN 验证能力。
pub fn verifier_available() -> bool {
    let operation = match UserConsentVerifier::CheckAvailabilityAsync() {
        Ok(op) => op,
        Err(err) => {
            tracing::warn!(error = %err, "调用 UserConsentVerifier 失败");
            return false;
        }
    };
    match join(operation, Duration::from_secs(5)) {
        Ok(UserConsentVerifierAvailability::Available) => true,
        Ok(other) => {
            tracing::info!(status = other.0, "Windows Hello / PIN 不可用");
            false
        }
        Err(err) => {
            tracing::warn!(error = %err, "查询 Windows Hello 可用性失败");
            false
        }
    }
}

/// Windows 验证器。
#[derive(Debug)]
pub struct WindowsVerifier;

impl UserVerifier for WindowsVerifier {
    fn is_available(&self) -> bool {
        verifier_available()
    }

    fn verify(&self, reason: &str) -> VerificationOutcome {
        let message = HSTRING::from(reason);
        let operation = match UserConsentVerifier::RequestVerificationAsync(&message) {
            Ok(op) => op,
            Err(err) => {
                return VerificationOutcome::Unavailable {
                    reason: format!("{err}"),
                };
            }
        };
        match join(operation, JOIN_TIMEOUT) {
            Ok(UserConsentVerificationResult::Verified) => VerificationOutcome::Verified,
            Ok(result)
                if result == UserConsentVerificationResult::DeviceNotPresent
                    || result == UserConsentVerificationResult::NotConfiguredForUser
                    || result == UserConsentVerificationResult::DisabledByPolicy =>
            {
                VerificationOutcome::Unavailable {
                    reason: "此账户未配置 Windows Hello 或 PIN".into(),
                }
            }
            Ok(_) => VerificationOutcome::Denied,
            Err(err) => VerificationOutcome::Unavailable {
                reason: format!("{err}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_query_does_not_panic() {
        // 具体结果依赖机器配置，这里只要求不 panic 且与 trait 实现一致
        let v = WindowsVerifier;
        assert_eq!(v.is_available(), verifier_available());
    }

    #[test]
    fn unavailable_outcome_never_unlocks() {
        // PRD §5.7.4：无 Hello / 无 PIN 的账户保持锁定
        let outcome = VerificationOutcome::Unavailable {
            reason: "test".into(),
        };
        assert!(!outcome.should_unlock());
    }
}
