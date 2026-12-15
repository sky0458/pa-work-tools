//! Connection metadata only; Windows owns interactive credentials, including remembered passwords.
use crate::launcher::clean;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub host: String,
    #[serde(default = "rdp_port")]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default)]
    pub multimon: bool,
    #[serde(default)]
    pub admin: bool,
}
fn rdp_port() -> u16 {
    3389
}

impl Profile {
    fn validate(&self) -> Result<()> {
        ensure!(clean(&self.name, 80), "请输入连接名称");
        ensure!(self.port != 0, "无效端口");
        ensure!(
            self.username.is_empty() || clean(&self.username, 256),
            "用户名无效"
        );
        let dns = self.host.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b == b'-' || b.is_ascii_alphanumeric())
        });
        ensure!(
            self.host.len() <= 253 && (dns || self.host.parse::<std::net::IpAddr>().is_ok()),
            "主机需为 DNS 名称或 IP 地址，端口请单独填写"
        );
        Ok(())
    }
    fn document(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let screen = if self.fullscreen || self.multimon {
            2
        } else {
            1
        };
        let mut s = format!("\u{feff}full address:s:{host}:{}\r\nscreen mode id:i:{screen}\r\nuse multimon:i:{}\r\n",
            self.port, u8::from(self.multimon));
        if !self.username.is_empty() {
            s.push_str(&format!("username:s:{}\r\n", self.username));
        }
        s.push_str("authentication level:i:2\r\nenablecredsspsupport:i:1\r\n");
        Ok(s.encode_utf16().flat_map(u16::to_le_bytes).collect())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Profiles {
    pub connections: Vec<Profile>,
}

impl Profiles {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.connections.len() <= 250, "最多 250 个远程连接");
        let mut seen = std::collections::HashSet::new();
        for p in &self.connections {
            p.validate()?;
            ensure!(seen.insert(p.name.trim().to_lowercase()), "连接名重复");
        }
        Ok(())
    }
    pub fn decode(data: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Envelope {
            format_version: u32,
            connections: Vec<Profile>,
        }
        // v1 mstsc-mgr payloads may contain legacy passwords and arguments.
        // Deserialize *only* the connection fields above; never surface the old secrets.
        let value: Envelope = serde_json::from_slice(data)?;
        ensure!(value.format_version == 1, "不支持的连接库版本");
        let profiles = Self {
            connections: value.connections,
        };
        profiles.validate()?;
        Ok(profiles)
    }
}

#[cfg(windows)]
pub mod native {
    use super::*;
    use crate::{crypto, store};
    use anyhow::{bail, Context};
    use std::{io::Write, path::Path, process::Command};
    use windows::{
        core::{BOOL, PWSTR},
        Win32::{
            Foundation::{CloseHandle, HWND, LPARAM},
            System::{
                SystemInformation::GetSystemDirectoryW,
                Threading::{
                    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                    PROCESS_QUERY_LIMITED_INFORMATION,
                },
            },
            UI::WindowsAndMessaging::{
                EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
                GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow,
                SW_MINIMIZE, SW_RESTORE,
            },
        },
    };

    pub fn load(path: &Path) -> Result<Profiles> {
        let clear =
            crypto::unprotect(&store::read(path)?).context("无法解密，需使用原 Windows 账户")?;
        Profiles::decode(&clear)
    }

    pub fn save(path: &Path, p: &Profiles) -> Result<()> {
        p.validate()?;
        let data = serde_json::to_vec(&serde_json::json!({
            "format_version": 1, "connections": &p.connections
        }))?;
        store::atomic(path, &crypto::protect(&data)?)
    }

    pub fn launch(root: &Path, profile: &Profile) -> Result<()> {
        let bytes = profile.document()?;
        let mut dir = vec![0u16; 32768];
        // SAFETY: the supplied buffer is live and its capacity is known to the binding.
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
        ensure!(len > 0 && len < dir.len(), "无法定位系统 MSTSC");
        let exe = Path::new(&String::from_utf16(&dir[..len])?).join("mstsc.exe");
        std::fs::create_dir_all(root)?;
        let mut file = tempfile::Builder::new()
            .prefix("session-")
            .suffix(".rdp")
            .tempfile_in(root)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        let path = file.into_temp_path();
        let mut command = Command::new(exe);
        command.arg(&*path as &Path);
        if profile.admin {
            command.arg("/admin");
        }
        let mut child = command
            .spawn()
            .context("未找到或无法启动 Microsoft 远程桌面")?;
        std::thread::spawn(move || {
            let _ = child.wait();
            drop(path);
        });
        Ok(())
    }

    #[derive(Debug, Clone, Serialize)]
    pub struct MstscWindow {
        pub hwnd: isize,
        pub pid: u32,
        pub title: String,
    }

    // Window enumeration adapted from sky0458/mstsc-mgr under MIT (docs/MSTSC-MIT.txt).
    pub fn enumerate_mstsc_windows() -> Result<Vec<MstscWindow>> {
        let mut windows = Vec::<MstscWindow>::new();
        let state = LPARAM((&mut windows as *mut Vec<MstscWindow>) as isize);

        // SAFETY: LPARAM contains a valid mutable Vec pointer for the duration of synchronous
        // EnumWindows. The callback does not retain it.
        unsafe {
            EnumWindows(Some(enum_window_proc), state).context("EnumWindows failed")?;
        }
        Ok(windows)
    }

    unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: caller passes a valid pointer to Vec<MstscWindow> in enumerate_mstsc_windows.
        let windows = unsafe { &mut *(lparam.0 as *mut Vec<MstscWindow>) };
        // SAFETY: hwnd is supplied by EnumWindows and valid for the callback duration.
        if unsafe { !IsWindowVisible(hwnd).as_bool() } {
            return BOOL(1);
        }

        let mut pid = 0u32;
        // SAFETY: pid points to writable storage and hwnd comes from EnumWindows.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 || !process_is_mstsc(pid) {
            return BOOL(1);
        }

        let title = window_title(hwnd);
        windows.push(MstscWindow {
            hwnd: hwnd.0 as isize,
            pid,
            title: if title.trim().is_empty() {
                format!("mstsc.exe ({pid})")
            } else {
                title
            },
        });
        BOOL(1)
    }

    fn process_is_mstsc(pid: u32) -> bool {
        // SAFETY: pid came from GetWindowThreadProcessId; requested access only queries image name.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
        let Ok(process) = process else {
            return false;
        };

        let mut buffer = vec![0u16; 1024];
        let mut len = buffer.len() as u32;
        // SAFETY: buffer is writable for `len` UTF-16 code units and process is a valid handle.
        let result = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut len,
            )
        };
        // SAFETY: process was returned by OpenProcess and is no longer used after this point.
        unsafe {
            let _ = CloseHandle(process);
        }
        if result.is_err() {
            return false;
        }

        let image = String::from_utf16_lossy(&buffer[..len as usize]);
        Path::new(&image)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("mstsc.exe"))
    }

    fn window_title(hwnd: HWND) -> String {
        // SAFETY: hwnd is a live top-level window supplied by EnumWindows.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; len as usize + 1];
        // SAFETY: buffer has len+1 UTF-16 units, sufficient for terminating NUL.
        let copied = unsafe { GetWindowTextW(hwnd, &mut buffer) };
        String::from_utf16_lossy(&buffer[..copied as usize])
    }

    pub fn sessions() -> Result<Vec<MstscWindow>> {
        let mut list = enumerate_mstsc_windows()?;
        list.sort_by_key(|w| (w.pid, w.hwnd));
        Ok(list)
    }

    pub fn activate(which: &str) -> Result<()> {
        use std::sync::atomic::{AtomicIsize, Ordering};
        static LAST: AtomicIsize = AtomicIsize::new(0);
        let list = sessions()?;
        if which == "host" {
            for w in list {
                unsafe {
                    let _ = ShowWindow(HWND(w.hwnd as *mut _), SW_MINIMIZE);
                }
            }
            unsafe {
                let shell = windows::Win32::UI::WindowsAndMessaging::GetShellWindow();
                ensure!(!shell.0.is_null() && SetForegroundWindow(shell).as_bool(), "已最小化会话，系统未允许切换桌面焦点");
            }
            return Ok(());
        }
        ensure!(!list.is_empty(), "当前没有可切换的 MSTSC 窗口");
        let current = unsafe { GetForegroundWindow() }.0 as isize;
        // The floating picker and the main window temporarily take foreground focus.
        let at = list
            .iter()
            .position(|w| w.hwnd == current)
            .or_else(|| {
                list.iter()
                    .position(|w| w.hwnd == LAST.load(Ordering::Relaxed))
            });
        let n = list.len();
        let target = match which {
            "next" => &list[at.map_or(0, |i| (i + 1) % n)],
            "previous" => &list[at.map_or(n - 1, |i| (i + n - 1) % n)],
            key if key.starts_with("slot:") => {
                let i = key[5..].parse::<usize>()?;
                list.get(i.checked_sub(1).context("无效编号")?)
                    .context("此编号暂无会话")?
            }
            _ => list
                .iter()
                .find(|w| format!("{}:{}", w.pid, w.hwnd) == which)
                .context("会话已关闭，请刷新")?,
        };
        let hwnd = HWND(target.hwnd as *mut _);
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            ensure!(
                pid == target.pid && process_is_mstsc(pid),
                "会话已变更，请刷新"
            );
            let _ = ShowWindow(hwnd, SW_RESTORE);
            if !SetForegroundWindow(hwnd).as_bool() {
                bail!("Windows 未允许切换到前台，请点选任务栏")
            }
        }
        LAST.store(target.hwnd, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Profile {
        Profile {
            name: "local".into(),
            host: "example.invalid".into(),
            port: 3389,
            username: String::new(),
            fullscreen: true,
            multimon: false,
            admin: false,
        }
    }
    #[test]
    fn no_extra_rdp_directives() {
        for host in [
            "x\r\nusername:s:other",
            "--help",
            "user@host",
            "x/drive",
            "x:123",
            "",
        ] {
            let mut p = sample();
            p.host = host.into();
            assert!(p.document().is_err());
        }
        let mut p = sample();
        p.username = "x\nother".into();
        assert!(p.document().is_err());
        p.username.clear();
        p.host = "::1".into();
        let s = p.document().unwrap();
        assert_eq!(&s[..2], &[0xff, 0xfe]);
        let text = String::from_utf16(
            &s.chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(text.contains("[::1]:3389\r\n"));
    }

    #[test]
    fn old_vault_metadata_drops_legacy_fields() {
        let p = Profiles::decode(br#"{"format_version":1,"connections":[
            {"id":1,"name":"a","host":"example.invalid","password":"discard-me","mstsc_args":["/v:ignored"]}
        ]}"#).unwrap();
        let raw = serde_json::to_string(&p).unwrap();
        assert!(
            !raw.contains("password") && !raw.contains("discard-me") && !raw.contains("ignored")
        );
    }
    #[cfg(windows)]
    #[test]
    fn windows_vault_is_user_protected() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.dat");
        let p = Profiles {
            connections: vec![sample()],
        };
        native::save(&path, &p).unwrap();
        assert!(
            !String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("example.invalid")
        );
        assert_eq!(p, native::load(&path).unwrap());
    }
}
