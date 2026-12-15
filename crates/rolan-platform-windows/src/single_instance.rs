// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 单实例（PRD §5.11.4）：命名 Mutex + 广播唤醒消息。
//!
//! 不做这个的直接后果是第二个实例的热键注册全部失败。

use rolan_platform::single_instance::{InstanceGuard, MUTEX_NAME, SingleInstance, WAKE_MESSAGE};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, PostMessageW, RegisterWindowMessageW,
};

use crate::util::WideString;

/// 持有命名 Mutex 的守卫，Drop 时释放。
struct MutexHandle(HANDLE);

// SAFETY: HANDLE 只在 Drop 时被使用一次，且不跨线程并发访问
unsafe impl Send for MutexHandle {}

impl Drop for MutexHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: 句柄由 CreateMutexW 创建，仅在此处关闭一次
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Windows 单实例实现。
#[derive(Debug, Default)]
pub struct WindowsSingleInstance;

impl SingleInstance for WindowsSingleInstance {
    fn acquire(&self)->InstanceGuard {self.acquire_inner(true)}
}
impl WindowsSingleInstance{
    /// A diagnostic must never wake a regular profile or claim a false pass.
    pub fn acquire_for_check(&self)->InstanceGuard {self.acquire_inner(false)}
    fn acquire_inner(&self,notify:bool)->InstanceGuard{
        let name = WideString::new(MUTEX_NAME);
        // SAFETY: name 是合法宽字符串；失败时返回无效句柄
        let handle = unsafe { CreateMutexW(None, false, name.as_pcwstr()) };
        let handle = match handle {
            Ok(h) => h,
            Err(err) => {
                tracing::error!(error = %err, "创建单实例 Mutex 失败，禁止重复启动");
                return InstanceGuard::AlreadyRunning { woke_existing:false };
            }
        };
        // SAFETY: 紧跟在 CreateMutexW 之后读取错误码
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already {
            // SAFETY: 句柄有效，本进程不再需要它
            unsafe {
                let _ = CloseHandle(handle);
            }
            let woke = notify && wake_existing();
            return InstanceGuard::AlreadyRunning {
                woke_existing: woke,
            };
        }
        InstanceGuard::Primary(Box::new(MutexHandle(handle)))
    }
}

/// 广播唤醒消息，让已有实例把面板显示出来。
pub fn wake_existing() -> bool {
    let Some(message) = wake_message_id() else {
        return false;
    };
    // SAFETY: 只广播一个注册过的自定义消息，无附加数据
    unsafe {
        PostMessageW(
            Some(HWND_BROADCAST),
            message,
            windows::Win32::Foundation::WPARAM(0),
            windows::Win32::Foundation::LPARAM(0),
        )
        .is_ok()
    }
}

/// 取（或注册）唤醒消息的系统级 id。
pub fn wake_message_id() -> Option<u32> {
    let name = WideString::new(WAKE_MESSAGE);
    // SAFETY: name 是合法宽字符串
    let id = unsafe { RegisterWindowMessageW(name.as_pcwstr()) };
    (id != 0).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_acquire_is_primary_second_is_secondary() {
        let svc = WindowsSingleInstance;
        let first = svc.acquire();
        assert!(first.is_primary(), "首个实例应拿到守卫");
        assert!(matches!(svc.acquire_for_check(),InstanceGuard::AlreadyRunning{woke_existing:false}));
        let second = svc.acquire();
        assert!(!second.is_primary(), "第二个实例必须被挡住");
        drop(first);
        // 释放后又能重新抢到
        let again = svc.acquire();
        assert!(again.is_primary());
    }

    #[test]
    fn wake_message_is_registrable() {
        assert!(wake_message_id().is_some());
    }
}
