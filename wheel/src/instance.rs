// From Logi+; preserve the existing per-session instance key during migration.
use crate::protocol::Result;
use std::ptr::null;
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE},
    System::Threading::CreateMutexW,
};
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub struct Instance(HANDLE);
impl Instance {
    pub fn acquire() -> Result<Option<Self>> {
        // The Local namespace limits this singleton to the current Windows session.
        // Handles are closed on every path; no mutex ownership is needed for existence checks.
        unsafe {
            let h = CreateMutexW(null(), 0, wide("Local\\LogiPlus.HidWorker.v020").as_ptr());
            if h == 0 {
                return Err(format!("CreateMutexW: {}", GetLastError()));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(h);
                return Ok(None);
            }
            Ok(Some(Self(h)))
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
