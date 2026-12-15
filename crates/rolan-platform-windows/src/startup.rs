// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! Current-user login registration only. Never touch other tools or create scheduled tasks.
use rolan_platform::startup::{AUTOSTART_NAME, AutoStartMode, AutoStartService, RUN_KEY};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use crate::util::{WideString, wide_to_string};

/// Windows 自启服务。
#[derive(Debug, Default)]
pub struct WindowsAutoStart;

impl WindowsAutoStart {
    /// 自启命令行：可执行文件路径 + `--autostart` 标记。
    pub fn command_line() -> String {
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| AUTOSTART_NAME.to_string());
        format!("\"{exe}\" --autostart")
    }

    fn read_run_value() -> Option<String> {
        let key_name = WideString::new(RUN_KEY);
        let value_name = WideString::new(AUTOSTART_NAME);
        let mut key = HKEY::default();
        // SAFETY: 参数均为合法宽字符串与输出指针
        if unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                key_name.as_pcwstr(),
                None,
                KEY_READ,
                &mut key,
            )
        }
        .is_err()
        {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut size = std::mem::size_of_val(&buffer) as u32;
        // SAFETY: buffer/size 匹配，key 已成功打开
        let queried = unsafe {
            RegQueryValueExW(
                key,
                value_name.as_pcwstr(),
                None,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        // SAFETY: key 由上面打开
        unsafe {
            let _ = RegCloseKey(key);
        }
        queried.is_ok().then(|| wide_to_string(&buffer))
    }

    fn write_run_value(value: &str) -> anyhow::Result<()> {
        let key_name = WideString::new(RUN_KEY);
        let value_name = WideString::new(AUTOSTART_NAME);
        let data = WideString::new(value);
        let mut key = HKEY::default();
        // SAFETY: 参数合法；RegCreateKeyExW 在键已存在时直接打开
        let created = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                key_name.as_pcwstr(),
                None,
                None,
                Default::default(),
                KEY_WRITE,
                None,
                &mut key,
                None,
            )
        };
        if created.is_err() {
            anyhow::bail!("打开 Run 注册表键失败：{created:?}");
        }
        let bytes = unsafe {
            std::slice::from_raw_parts(
                data.as_slice().as_ptr().cast::<u8>(),
                std::mem::size_of_val(data.as_slice()),
            )
        };
        // SAFETY: bytes 指向 data 拥有的缓冲，长度正确
        let set = unsafe { RegSetValueExW(key, value_name.as_pcwstr(), None, REG_SZ, Some(bytes)) };
        // SAFETY: key 由上面创建/打开
        unsafe {
            let _ = RegCloseKey(key);
        }
        if set.is_err() {
            anyhow::bail!("写入 Run 注册表值失败：{set:?}");
        }
        Ok(())
    }

    fn delete_run_value() {
        let key_name = WideString::new(RUN_KEY);
        let value_name = WideString::new(AUTOSTART_NAME);
        let mut key = HKEY::default();
        // SAFETY: 参数合法
        if unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                key_name.as_pcwstr(),
                None,
                KEY_WRITE,
                &mut key,
            )
        }
        .is_ok()
        {
            // SAFETY: key 已打开；值不存在时返回错误，忽略即可
            unsafe {
                let _ = RegDeleteValueW(key, value_name.as_pcwstr());
                let _ = RegCloseKey(key);
            }
        }
    }

}

impl AutoStartService for WindowsAutoStart {
    fn current_mode(&self) -> AutoStartMode {
        if Self::read_run_value().as_deref() == Some(Self::command_line().as_str()) {
            AutoStartMode::Registry
        } else {
            AutoStartMode::Disabled
        }
    }

    fn apply(&mut self, mode: AutoStartMode) -> anyhow::Result<()> {
        match mode {
            AutoStartMode::Registry => Self::write_run_value(&Self::command_line())?,
            AutoStartMode::Disabled => Self::delete_run_value(),
            _ => anyhow::bail!("不支持提升整个工作台的权限"),
        }
        anyhow::ensure!(self.current_mode() == mode, "登录项未生效，请检查系统策略");
        Ok(())
    }
}
