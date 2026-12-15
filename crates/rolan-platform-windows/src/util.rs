//! Windows 互操作小工具：宽字符串、COM 初始化、环境变量展开。

use std::ffi::OsStr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use windows::Win32::Foundation::MAX_PATH;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::core::PCWSTR;

/// 以 NUL 结尾的宽字符串缓冲，配合 [`PCWSTR`] 使用。
pub struct WideString(Vec<u16>);

impl WideString {
    pub fn new(text: impl AsRef<OsStr>) -> Self {
        let mut buf: Vec<u16> = text.as_ref().encode_wide().collect();
        buf.push(0);
        WideString(buf)
    }

    /// 空字符串（仅一个 NUL），用于可选参数。
    pub fn empty() -> Self {
        WideString(vec![0])
    }

    pub fn as_pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }

    pub fn as_slice(&self) -> &[u16] {
        &self.0
    }
}

/// 由 `Option<&str>` 构造宽字符串；`None` / 空串返回 `None`，便于传空指针。
pub fn optional_wide(text: Option<&str>) -> Option<WideString> {
    match text {
        Some(t) if !t.is_empty() => Some(WideString::new(t)),
        _ => None,
    }
}

/// 从以 NUL 结尾的宽字符缓冲读出 `String`。
pub fn wide_to_string(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    std::ffi::OsString::from_wide(&buffer[..end])
        .to_string_lossy()
        .into_owned()
}

/// 展开 `%USERPROFILE%` 之类的环境变量（PRD §5.2.2e）。
///
/// 失败时原样返回。
pub fn expand_env(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let input = WideString::new(text);
    let mut buffer = vec![0u16; MAX_PATH as usize * 2];
    // SAFETY: 传入的是有效的 NUL 结尾宽字符串与足够大的输出缓冲
    let len = unsafe { ExpandEnvironmentStringsW(input.as_pcwstr(), Some(&mut buffer)) };
    if len == 0 || len as usize > buffer.len() {
        return text.to_owned();
    }
    wide_to_string(&buffer)
}

/// 判断某个可执行文件是否能在 PATH 中找到。
pub fn tool_on_path(program: &str) -> bool {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.join(program).is_file() {
                return true;
            }
        }
    }
    // 部分工具（wt.exe）在 WindowsApps 里，直接探测已知位置
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let candidate = PathBuf::from(local)
            .join("Microsoft")
            .join("WindowsApps")
            .join(program);
        if candidate.exists() {
            return true;
        }
    }
    false
}

/// 当前线程的 COM 生命周期守卫（STA，禁用 OLE1 DDE）。
pub struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    /// 初始化 COM。已初始化时不视为错误。
    pub fn new() -> Self {
        // SAFETY: 仅在本线程初始化 COM，Drop 时配对反初始化
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        ComGuard {
            initialized: hr.is_ok(),
        }
    }
}

impl Default for ComGuard {
    fn default() -> Self {
        ComGuard::new()
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: 与 new 中成功的 CoInitializeEx 配对
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_string_is_nul_terminated() {
        let w = WideString::new("abc");
        assert_eq!(w.as_slice(), &[97, 98, 99, 0]);
        assert_eq!(WideString::empty().as_slice(), &[0]);
    }

    #[test]
    fn wide_round_trip_handles_chinese() {
        let w = WideString::new("中文 路径");
        assert_eq!(wide_to_string(w.as_slice()), "中文 路径");
    }

    #[test]
    fn optional_wide_treats_empty_as_none() {
        assert!(optional_wide(None).is_none());
        assert!(optional_wide(Some("")).is_none());
        assert!(optional_wide(Some("x")).is_some());
    }

    #[test]
    fn expand_env_leaves_plain_text_alone() {
        assert_eq!(expand_env(r"C:\plain\path"), r"C:\plain\path");
    }

    #[test]
    fn expand_env_resolves_known_variable() {
        let expanded = expand_env(r"%WINDIR%\notepad.exe");
        assert!(!expanded.contains('%'), "{expanded}");
        assert!(expanded.to_lowercase().ends_with("notepad.exe"));
    }
}
