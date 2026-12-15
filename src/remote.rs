//! Typed connection data; credentials remain DPAPI-protected and never enter UI projections.
use crate::{crypto, launcher::clean, store};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};
use zeroize::{Zeroize, Zeroizing};

const MAX_PROFILES: usize = 250;
const MAX_PASSWORD_UTF16: usize = 256;
const MAX_PROTECTED_PASSWORD: usize = 4096;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Authentication {
    #[default]
    Standard,
    Prompt,
    RestrictedAdmin,
    RemoteGuard,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub span: bool,
    pub public: bool,
    pub width: Option<u16>,
    pub height: Option<u16>,
    pub authentication: Authentication,
    pub review_required: bool,
}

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
    #[serde(default)]
    pub options: Options,
}
fn rdp_port() -> u16 { 3389 }

impl Profile {
    fn validate(&self) -> Result<()> {
        ensure!(clean(&self.name, 80), "请输入有效的连接名称");
        ensure!(self.port != 0, "无效端口");
        ensure!(self.username.is_empty() || clean(&self.username, 256), "用户名无效");
        let dns = self.host.trim_end_matches('.').split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-') && !part.ends_with('-')
                && part.bytes().all(|b| b == b'-' || b.is_ascii_alphanumeric())
        }) && !self.host.ends_with("..");
        ensure!(
            self.host.len() <= 253 && (dns || self.host.parse::<std::net::IpAddr>().is_ok()),
            "主机需为 DNS 名称或 IP 地址，端口请单独填写"
        );
        for value in [self.options.width, self.options.height].into_iter().flatten() {
            ensure!((200..=8192).contains(&value), "桌面尺寸应在 200–8192 之间");
        }
        ensure!(self.options.review_required || !(self.options.span && self.multimon),
            "跨屏 /span 与多屏 /multimon 不能同时启用");
        Ok(())
    }

    fn identity_eq(&self, other: &Self) -> bool {
        self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port && self.username == other.username
    }

    pub fn endpoint(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        format!("{host}:{}", self.port)
    }

    pub fn accepts_password(&self) -> bool {
        !self.username.trim().is_empty() && !self.options.review_required && !self.options.public
            && self.options.authentication == Authentication::Standard
    }

    fn document(&self, use_vault: bool) -> Result<Vec<u8>> {
        self.validate()?;
        ensure!(!self.options.review_required, "连接含未迁移或冲突的旧选项；请先核对并编辑");
        let screen = if self.fullscreen || self.multimon || self.options.span { 2 } else { 1 };
        let prompt = !use_vault
            && matches!(self.options.authentication, Authentication::Standard | Authentication::Prompt);
        let mut s = format!(
            "\u{feff}full address:s:{}\r\nscreen mode id:i:{screen}\r\nuse multimon:i:{}\r\nprompt for credentials:i:{}\r\n",
            self.endpoint(), u8::from(self.multimon), u8::from(prompt)
        );
        if !self.username.is_empty() { s.push_str(&format!("username:s:{}\r\n", self.username)); }
        for (name, value) in [("desktopwidth", self.options.width), ("desktopheight", self.options.height)] {
            if let Some(value) = value { s.push_str(&format!("{name}:i:{value}\r\n")); }
        }
        s.push_str("authentication level:i:2\r\nenablecredsspsupport:i:1\r\n");
        Ok(s.encode_utf16().flat_map(u16::to_le_bytes).collect())
    }

    fn args(&self) -> Vec<&'static str> {
        let mut args = Vec::with_capacity(4);
        if self.admin { args.push("/admin"); }
        if self.options.span { args.push("/span"); }
        if self.options.public { args.push("/public"); }
        match self.options.authentication {
            Authentication::Standard => {}
            Authentication::Prompt => args.push("/prompt"),
            Authentication::RestrictedAdmin => args.push("/restrictedAdmin"),
            Authentication::RemoteGuard => args.push("/remoteGuard"),
        }
        args
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Profiles {
    pub connections: Vec<Profile>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub profiles: Profiles,
    pub bound: BTreeSet<String>,
}

fn key(name: &str) -> String { name.trim().to_lowercase() }

impl Profiles {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.connections.len() <= MAX_PROFILES, "最多 {MAX_PROFILES} 个远程连接");
        let mut names = BTreeSet::new();
        for (index, connection) in self.connections.iter().enumerate() {
            connection.validate().with_context(|| format!("第 {} 条连接资料无效", index + 1))?;
            ensure!(names.insert(key(&connection.name)), "连接名重复");
        }
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Entry {
    #[serde(flatten)]
    profile: Profile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    credential: Option<Vec<u8>>, // Inner current-user DPAPI; never projected to GPUI.
}

/// No Debug implementation (or UI-level Serialize projection) for a vault containing secrets.
#[derive(Clone, Deserialize, Serialize)]
pub struct Vault {
    format_version: u32,
    connections: Vec<Entry>,
}
impl Default for Vault {
    fn default() -> Self { Self { format_version: 2, connections: vec![] } }
}

#[derive(Deserialize, Default)]
#[serde(transparent)]
struct WipedText(String);
impl Drop for WipedText { fn drop(&mut self) { self.0.zeroize(); } }

#[derive(Deserialize)]
struct LegacyEntry {
    #[serde(flatten)]
    profile: Profile,
    #[serde(default)]
    password: WipedText,
    #[serde(default)]
    mstsc_args: Vec<WipedText>,
}
#[derive(Deserialize)]
struct LegacyVault { connections: Vec<LegacyEntry> }

fn migrate_option(profile: &mut Profile, raw: &str) {
    let arg = Zeroizing::new(raw.trim().to_ascii_lowercase());
    if matches!(arg.as_str(), "" | "/f" | "/fullscreen" | "/multimon" | "/admin" | "/span" | "/public") {
        match arg.as_str() {
            "/f" | "/fullscreen" => profile.fullscreen = true,
            "/multimon" => profile.multimon = true,
            "/admin" => profile.admin = true,
            "/span" => profile.options.span = true,
            "/public" => profile.options.public = true,
            _ => {}
        }
        return;
    }
    let auth = match arg.as_str() {
        "/prompt" => Some(Authentication::Prompt),
        "/restrictedadmin" => Some(Authentication::RestrictedAdmin),
        "/remoteguard" => Some(Authentication::RemoteGuard),
        _ => None,
    };
    if let Some(auth) = auth {
        if !matches!(profile.options.authentication, Authentication::Standard) && profile.options.authentication != auth {
            profile.options.review_required = true;
        } else {
            profile.options.authentication = auth;
        }
        return;
    }
    if let Some((flag, n)) = arg.split_once(':') {
        if let ("/w" | "/h", Some(n)) = (flag, n.parse::<u16>().ok().filter(|n| (200..=8192).contains(n))) {
            let target = if flag == "/w" { &mut profile.options.width } else { &mut profile.options.height };
            if target.is_some_and(|old| old != n) { profile.options.review_required = true; }
            *target = Some(n);
            return;
        }
    }
    // Do not retain a raw argument: it might contain secrets or redirect the target.
    profile.options.review_required = true;
}

fn valid_password(password: &str) -> bool {
    !password.is_empty() && !password.contains('\0') && password.encode_utf16().count() <= MAX_PASSWORD_UTF16
}
fn encode_password(password: &str) -> Result<Vec<u8>> {
    ensure!(valid_password(password), "密码长度或格式不受支持");
    crypto::protect(password.as_bytes()).context("无法在本机保护凭据")
}

impl Vault {
    fn decode(clear: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Header { format_version: u32 }
        let header = serde_json::from_slice::<Header>(clear).map_err(|_| anyhow::anyhow!("加密连接库内容已损坏或不是 MSTSC Vault"))?;
        let vault = match header.format_version {
            1 => {
                // mstsc-mgr 77d4fa0 and PA #11 metadata exports share this v1 envelope.
                let legacy = serde_json::from_slice::<LegacyVault>(clear).map_err(|_| anyhow::anyhow!("旧版 Vault 结构无效"))?;
                ensure!(legacy.connections.len() <= MAX_PROFILES, "最多导入 {MAX_PROFILES} 条连接");
                let mut vault = Self::default();
                let mut names = BTreeSet::new();
                for row in legacy.connections {
                    let mut profile = row.profile;
                    profile.name = profile.name.trim().to_owned();
                    profile.host = profile.host.trim().to_owned();
                    if let Some(host) = profile.host.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
                        .filter(|s| s.parse::<std::net::Ipv6Addr>().is_ok()) {
                        profile.host = host.to_owned();
                    }
                    if profile.name.is_empty() { profile.name = profile.host.clone(); }
                    let base = profile.name.clone();
                    let mut suffix = 2;
                    while !names.insert(key(&profile.name)) {
                        let mut title = base.clone();
                        while title.len() > 71 { title.pop(); }
                        profile.name = format!("{title} ({suffix})");
                        suffix += 1;
                    }
                    for arg in &row.mstsc_args { migrate_option(&mut profile, &arg.0); }
                    if profile.options.span && profile.multimon { profile.options.review_required = true; }
                    let compatible = profile.accepts_password() && valid_password(&row.password.0);
                    let credential = if compatible { Some(encode_password(&row.password.0)?) } else { None };
                    vault.connections.push(Entry { profile, credential });
                }
                vault
            }
            2 => serde_json::from_slice::<Self>(clear).map_err(|_| anyhow::anyhow!("Vault 结构无效"))?,
            _ => bail!("不支持的 Vault 版本"),
        };
        vault.validate()?;
        Ok(vault)
    }

    fn validate(&self) -> Result<()> {
        self.snapshot().profiles.validate()?;
        for entry in &self.connections {
            if let Some(protected) = &entry.credential {
                ensure!(entry.profile.accepts_password()
                    && (1..=MAX_PROTECTED_PASSWORD).contains(&protected.len()), "Vault 的凭据记录无效");
            }
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            profiles: Profiles { connections: self.connections.iter().map(|e| e.profile.clone()).collect() },
            bound: self.connections.iter().filter(|e| e.credential.is_some()).map(|e|e.profile.name.clone()).collect(),
        }
    }

    pub fn review_count(&self) -> usize {
        self.connections.iter().filter(|e| e.profile.options.review_required).count()
    }

    pub fn load(path: &Path) -> Result<Self> {
        let encrypted = store::read(path).context("无法读取 Vault 文件")?;
        let clear = Zeroizing::new(crypto::unprotect(&encrypted).map_err(|_| anyhow::anyhow!(
            "Vault 无法由当前 Windows 用户解密。请在原 Windows 用户环境导入；更换用户或系统时，请重新添加连接并在 Vault 绑定凭据。文件也可能损坏。"
        ))?);
        Self::decode(&clear)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let data = Zeroizing::new(serde_json::to_vec(self)?);
        store::atomic(path, &crypto::protect(&data)?).context("无法原子写入本机加密 Vault")
    }

    pub fn load_local(path: &Path) -> Result<Self> {
        if path.try_exists()? { Self::load(path) } else { Ok(Self::default()) }
    }

    pub fn export_metadata(&self, path: &Path) -> Result<()> {
        let metadata = Self { format_version: 2, connections: self.connections.iter()
            .map(|entry| Entry { profile: entry.profile.clone(), credential: None }).collect() };
        let data = serde_json::to_vec(&metadata)?;
        store::atomic_new(path, &crypto::protect(&data)?)
    }

    /// Merge only. Equal names never acquire the incoming credential.
    pub fn merge(&mut self, mut imported: Self, with_passwords: bool) -> Result<(usize, usize, usize)> {
        let mut names: BTreeSet<_> = self.connections.iter().map(|e| key(&e.profile.name)).collect();
        let (mut added, mut skipped, mut credentials) = (0, 0, 0);
        for mut entry in imported.connections.drain(..) {
            if !names.insert(key(&entry.profile.name)) { skipped += 1; continue; }
            if !with_passwords { entry.credential = None; }
            credentials += usize::from(entry.credential.is_some());
            self.connections.push(entry);
            added += 1;
        }
        self.validate()?;
        Ok((added, skipped, credentials))
    }

    fn matching(&self, profile: &Profile) -> Result<usize> {
        self.connections.iter().position(|entry| entry.profile == *profile).context("连接已变化，请刷新后重试")
    }

    pub fn edit(&mut self, old: Option<&Profile>, profile: Profile) -> Result<()> {
        if let Some(old) = old {
            let i = self.matching(old)?;
            let entry = &mut self.connections[i];
            if !entry.profile.identity_eq(&profile) || !profile.accepts_password() { entry.credential = None; }
            entry.profile = profile;
        } else {
            self.connections.push(Entry { profile, credential: None });
        }
        self.validate()
    }
    pub fn remove(&mut self, old: &Profile) -> Result<()> {
        let i=self.matching(old)?;
        self.connections.remove(i);
        Ok(())
    }
    pub fn bind(&mut self, profile: &Profile, protected: Option<Vec<u8>>) -> Result<()> {
        let i = self.matching(profile)?;
        ensure!(protected.is_none() || profile.accepts_password(), "此连接选项或用户名不允许保存凭据");
        self.connections[i].credential = protected;
        self.validate()
    }
    pub fn launch(&self, root: &Path, profile: &Profile, use_vault: bool) -> Result<()> {
        let i = self.matching(profile)?;
        let entry = &self.connections[i];
        let credential = if use_vault {
            Some(entry.credential.as_deref().context("未绑定凭据，请先在 Vault 中设置")?)
        } else { None };
        native::launch(root, &entry.profile, credential)
    }
}

#[cfg(windows)]
pub mod native {
    use super::*;
    use std::{io::Write, process::Command};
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

    use windows_sys::Win32::{Foundation::{ERROR_CANCELLED, HWND as RawHwnd},
        Security::Credentials::{CredUIPromptForCredentialsW, CredWriteW, CREDENTIALW, CREDUI_INFOW,
            CREDUI_FLAGS_ALWAYS_SHOW_UI, CREDUI_FLAGS_DO_NOT_PERSIST,
            CREDUI_FLAGS_GENERIC_CREDENTIALS, CREDUI_FLAGS_KEEP_USERNAME, CRED_PERSIST_SESSION, CRED_TYPE_GENERIC}};

    fn wide(value: &str) -> Vec<u16> { value.encode_utf16().chain(std::iter::once(0)).collect() }

    /// System-owned masked dialog; never give GPUI a saved or newly typed password.
    pub fn prompt_password(owner: usize, profile: &Profile) -> Result<Option<Vec<u8>>> {
        profile.validate()?;
        ensure!(profile.accepts_password(), "请先填用户名，且连接不能强制交互、公共或使用远程凭据保护");
        let target = wide("PA Work Tools Vault");
        let title = wide("绑定远程桌面凭据");
        let prompt = wide(&format!("{} · {}\n凭据只加密保存到当前 Windows 用户的 Vault。", profile.endpoint(), profile.username));
        let mut user = [0u16; 514];
        for (dst, src) in user.iter_mut().zip(profile.username.encode_utf16()) { *dst = src; }
        let mut password = Zeroizing::new(vec![0u16; MAX_PASSWORD_UTF16 + 1]);
        let mut save = 0;
        let info = CREDUI_INFOW {
            cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32,
            hwndParent: owner as RawHwnd,
            pszCaptionText: title.as_ptr(), pszMessageText: prompt.as_ptr(), ..Default::default()
        };
        // SAFETY: bounded, writable buffers and live terminated caption/target strings.
        let status = unsafe {
            CredUIPromptForCredentialsW(&info, target.as_ptr(), std::ptr::null(), 0,
                user.as_mut_ptr(), user.len() as u32, password.as_mut_ptr(), password.len() as u32,
                &mut save, CREDUI_FLAGS_ALWAYS_SHOW_UI | CREDUI_FLAGS_DO_NOT_PERSIST
                    | CREDUI_FLAGS_GENERIC_CREDENTIALS | CREDUI_FLAGS_KEEP_USERNAME)
        };
        if status == ERROR_CANCELLED { return Ok(None); }
        ensure!(status == 0, "Windows 凭据输入未完成（错误 {status}）");
        let user_end=user.iter().position(|c|*c==0).unwrap_or(user.len());
        ensure!(profile.username.encode_utf16().eq(user[..user_end].iter().copied()),"登录用户名已变化，请重新编辑连接后绑定");
        let length = password.iter().position(|c| *c == 0).unwrap_or(password.len());
        let text = Zeroizing::new(String::from_utf16(&password[..length]).map_err(|_| anyhow::anyhow!("密码格式无效"))?);
        Ok(Some(encode_password(&text)?))
    }

    fn rdp_credential_target(profile: &Profile) -> String {
        // Default host spelling is the old client's target. Keep a non-default
        // endpoint distinct; never credential a different port as a fallback.
        if profile.port == rdp_port() { format!("TERMSRV/{}", profile.host) }
        else { format!("TERMSRV/{}", profile.endpoint()) }
    }

    fn write_session_credential(profile: &Profile, protected: &[u8]) -> Result<()> {
        ensure!(profile.accepts_password(), "此连接的身份验证策略不允许使用 Vault 密码");
        let clear = Zeroizing::new(crypto::unprotect(protected).map_err(|_| anyhow::anyhow!("凭据无法解密，请在 Vault 中重新绑定"))?);
        let text = std::str::from_utf8(&clear).map_err(|_| anyhow::anyhow!("凭据无效，请重新绑定"))?;
        let mut password = Zeroizing::new(text.encode_utf16().collect::<Vec<_>>());
        ensure!(!password.is_empty() && password.len() <= MAX_PASSWORD_UTF16 && !password.contains(&0), "凭据无效，请重新绑定");
        let mut target = wide(&rdp_credential_target(profile));
        let mut user = wide(&profile.username);
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlob: password.as_mut_ptr().cast(),
            CredentialBlobSize: (password.len() * std::mem::size_of::<u16>()) as u32,
            Persist: CRED_PERSIST_SESSION,
            UserName: user.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: Windows copies these live buffers during this synchronous
        // call. No credential deletion, argv parameters, or password in .rdp.
        ensure!(unsafe { CredWriteW(&credential, 0) } != 0, "Windows 不允许写入会话凭据；请通过远程桌面登录");
        Ok(())
    }

    pub(super) fn launch(root: &Path, profile: &Profile, protected: Option<&[u8]>) -> Result<()> {
        let bytes = profile.document(protected.is_some())?;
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
        let mut command = Command::new(&exe);
        command.arg(&*path as &Path);
        command.args(profile.args());
        if let Some(protected) = protected {
            ensure!(exe.is_file(), "未找到系统 Microsoft 远程桌面");
            write_session_credential(profile, protected)?;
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
    // Synthetic v1 Windows export data shaped like old mstsc-mgr (non-routable host).
    const OLD: &[u8] = br#"{"format_version":1,"connections":[
        {"id":8,"name":"lab","host":"example.invalid","port":3391,"username":"DEMO\\user","password":"fixture-only","mstsc_args":["/f","/multimon","/admin","/w:1920","/h:1080"]},
        {"id":9,"name":"guard","host":"example.invalid","username":"user","password":"fixture-only","mstsc_args":["/RemoteGuard"]},
        {"id":10,"name":"unsafe","host":"example.invalid","username":"user","password":"fixture-only","mstsc_args":["/v:unexpected.invalid","/shadow:2"]},
        {"id":11,"name":"lab","host":"other.invalid","mstsc_args":["/restrictedAdmin","/prompt"]}
    ]}"#;

    fn sample() -> Profile {
        Profile { name: "local".into(), host: "example.invalid".into(), port: rdp_port(),
            username: String::new(), fullscreen: true, multimon: false, admin: false, options: Options::default() }
    }

    fn rdp(profile: &Profile, saved: bool) -> Result<String> {
        let bytes = profile.document(saved)?;
        assert_eq!(&bytes[..2], &[0xff, 0xfe]);
        Ok(String::from_utf16(&bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0],b[1]])).collect::<Vec<_>>())?)
    }

    #[test]
    fn no_extra_rdp_directives() {
        for host in ["x\r\nusername:s:other", "--help", "user@host", "x/drive", "x:123", ""] {
            let mut p = sample();
            p.host = host.into();
            assert!(rdp(&p, false).is_err());
        }
        let mut p = sample();
        p.username = "x\nother".into();
        assert!(rdp(&p, false).is_err());
        p.username.clear();
        p.host = "::1".into();
        assert!(rdp(&p, false).unwrap().contains("[::1]:3389\r\n"));
    }

    #[test]
    fn old_current_user_dpapi_export_preserves_options_and_explicitly_migrates_password() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.dpapi");
        let cipher = crypto::protect(OLD).unwrap();
        std::fs::write(&path, &cipher).unwrap();
        let old = Vault::load(&path).unwrap();
        let snap = old.snapshot();
        assert_eq!(snap.bound, BTreeSet::from(["lab".to_owned()]));
        assert_eq!(old.review_count(), 2);
        assert_eq!(snap.profiles.connections[3].name, "lab (2)");
        let lab = &snap.profiles.connections[0];
        assert_eq!(lab.port,3391);
        assert_eq!(lab.args(), ["/admin"]);
        let doc = rdp(lab, true).unwrap();
        for line in ["screen mode id:i:2", "use multimon:i:1", "desktopwidth:i:1920",
            "desktopheight:i:1080", "prompt for credentials:i:0", "authentication level:i:2"] {
            assert!(doc.contains(line), "{line}");
        }
        assert!(!doc.contains("fixture-only"));
        let guard = &snap.profiles.connections[1];
        assert_eq!(guard.args(), ["/remoteGuard"]);
        assert!(!guard.accepts_password());
        assert!(rdp(&snap.profiles.connections[2], false).is_err());
        assert!(rdp(&snap.profiles.connections[3], false).is_err());
        assert!(!format!("{snap:?}").contains("fixture-only"));

        let mut metadata = Vault::default();
        assert_eq!(metadata.merge(old.clone(), false).unwrap(), (4, 0, 0));
        assert!(metadata.snapshot().bound.is_empty());
        assert_eq!(metadata.merge(old.clone(), true).unwrap(), (0, 4, 0));
        assert!(metadata.snapshot().bound.is_empty()); // no grafting to an existing name
        let mut restored = Vault::default();
        assert_eq!(restored.merge(old, true).unwrap(), (4, 0, 1));
        let saved = dir.path().join("current.dat");
        restored.save(&saved).unwrap();
        let saved_bytes = store::read(&saved).unwrap();
        let data = Zeroizing::new(crypto::unprotect(&saved_bytes).unwrap());
        assert!(!String::from_utf8_lossy(&data).contains("fixture-only"));
        assert_eq!(Vault::load(&saved).unwrap().snapshot(), snap);
        let exported = dir.path().join("connections-only.dpapi");
        restored.export_metadata(&exported).unwrap();
        assert!(Vault::load(&exported).unwrap().snapshot().bound.is_empty());
        assert!(restored.export_metadata(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), cipher);
    }

    #[test]
    fn changed_identity_unbinds_and_incompatible_auth_cannot_write_credentials() {
        let mut vault = Vault::decode(OLD).unwrap();
        let before = vault.snapshot().profiles.connections[0].clone();
        let mut update = before.clone();
        update.name = "renamed".into();
        vault.edit(Some(&before), update.clone()).unwrap();
        assert!(vault.snapshot().bound.contains("renamed"));
        let before = update.clone();
        update.port += 1;
        vault.edit(Some(&before), update).unwrap();
        assert!(vault.snapshot().bound.is_empty());
        let profile = vault.snapshot().profiles.connections[1].clone();
        assert!(vault.bind(&profile, Some(vec![1])).is_err());
    }

    #[test]
    fn unreadable_vault_does_not_look_empty_or_echo_raw_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unreadable.dpapi");
        std::fs::write(&path, b"not-a-dpapi-fixture").unwrap();
        let Err(err) = Vault::load_local(&path) else { panic!("corrupt vault must not default"); };
        assert!(err.to_string().contains("原 Windows 用户"));
        assert!(!err.to_string().contains("not-a-dpapi"));
        assert_eq!(std::fs::read(&path).unwrap(), b"not-a-dpapi-fixture");
    }
}
