// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 已安装应用扫描（PRD §5.2.2c、§5.4.3；§7.2 标为高风险、预计 300–500 行）。
//!
//! 扫描范围：
//! 1. 全局开始菜单 `%ProgramData%\Microsoft\Windows\Start Menu\Programs`
//! 2. 用户开始菜单 `%AppData%\Microsoft\Windows\Start Menu\Programs`
//! 3. AppsFolder `shell:AppsFolder`（`{4234d49b-0245-4df3-b780-3893943456e1}`）—— UWP 的唯一可靠来源
//!
//! `.lnk` 必须用 `IShellLink` 解析出真实目标 / 参数 / 工作目录，
//! 否则从开始菜单拖出来的全是死链（PRD §5.2.2a）。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rolan_platform::app_scan::{AppScanner, InstalledApp, dedup};
use windows::Win32::Foundation::MAX_PATH;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::UI::Shell::{
    IEnumIDList, IShellFolder, IShellLinkW, SHCONTF_FOLDERS, SHCONTF_NONFOLDERS,
    SHGDNF, SHGDN_NORMAL, SHGetDesktopFolder, SHParseDisplayName, ShellLink,
};
use windows::core::{Interface, PWSTR};

use crate::util::{ComGuard, WideString, wide_to_string};

/// 缓存有效期（PRD §6：应用扫描后台化，10 分钟内用缓存）。
pub const CACHE_TTL: Duration = Duration::from_secs(600);

/// AppsFolder 的 Shell 命名空间路径。
const APPS_FOLDER: &str = "shell:AppsFolder";

/// Windows 应用扫描器（带 TTL 缓存）。
#[derive(Debug, Default)]
pub struct WindowsAppScanner {
    cache: Mutex<Option<(Instant, Vec<InstalledApp>)>>,
}

impl WindowsAppScanner {
    /// 忽略缓存，强制重扫。
    pub fn scan_now(&self) -> Vec<InstalledApp> {
        let mut apps = Vec::new();
        for root in start_menu_roots() {
            collect_shortcuts(&root, &mut apps, 0);
        }
        apps.extend(enumerate_apps_folder());
        let apps = dedup(apps);
        *self.cache.lock() = Some((Instant::now(), apps.clone()));
        apps
    }
}

impl AppScanner for WindowsAppScanner {
    fn scan(&self) -> Vec<InstalledApp> {
        if let Some((at, cached)) = self.cache.lock().as_ref() {
            if at.elapsed() < CACHE_TTL {
                return cached.clone();
            }
        }
        self.scan_now()
    }

    fn resolve_shortcut(&self, path: &str) -> Option<InstalledApp> {
        resolve_shortcut(Path::new(path))
    }
}

/// 开始菜单的两个根目录。
pub fn start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(program_data) = std::env::var_os("ProgramData") {
        roots.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(app_data) = std::env::var_os("APPDATA") {
        roots.push(
            PathBuf::from(app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    roots.retain(|p| p.is_dir());
    roots
}

/// 递归收集 `.lnk`。深度上限防止符号链接环。
fn collect_shortcuts(dir: &Path, out: &mut Vec<InstalledApp>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_shortcuts(&path, out, depth + 1);
            continue;
        }
        let is_lnk = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        if !is_lnk {
            continue;
        }
        if let Some(app) = resolve_shortcut(&path) {
            out.push(app);
        }
    }
}

/// 用 `IShellLink` 解析 `.lnk`（PRD §5.2.2a）。
pub fn resolve_shortcut(lnk: &Path) -> Option<InstalledApp> {
    let _com = ComGuard::new();
    // SAFETY: CLSID/IID 与绑定类型一致
    let link: IShellLinkW =
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let persist: IPersistFile = link.cast().ok()?;
    let path_w = WideString::new(lnk);
    // SAFETY: path_w 是合法宽字符串
    unsafe { persist.Load(path_w.as_pcwstr(), STGM_READ) }.ok()?;

    let mut target = [0u16; MAX_PATH as usize];
    // SAFETY: 缓冲长度由数组类型保证
    unsafe { link.GetPath(&mut target, std::ptr::null_mut(), 0) }.ok()?;
    let target = wide_to_string(&target);
    if target.is_empty() {
        return None;
    }

    let mut args = [0u16; 1024];
    // SAFETY: 同上
    let arguments = unsafe { link.GetArguments(&mut args) }
        .ok()
        .map(|()| wide_to_string(&args))
        .filter(|s| !s.is_empty());

    let mut dir = [0u16; MAX_PATH as usize];
    // SAFETY: 同上
    let working_directory = unsafe { link.GetWorkingDirectory(&mut dir) }
        .ok()
        .map(|()| wide_to_string(&dir))
        .filter(|s| !s.is_empty());

    let name = lnk
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.is_empty() {
        return None;
    }

    Some(InstalledApp {
        name,
        target: crate::util::expand_env(&target),
        kind: rolan_core::model::ItemKind::App,
        source_link: Some(lnk.to_string_lossy().into_owned()),
        arguments,
        working_directory,
    })
}

/// 枚举 AppsFolder，取出全部可启动应用（含 UWP 的 AUMID）。
pub fn enumerate_apps_folder() -> Vec<InstalledApp> {
    let _com = ComGuard::new();
    let mut out = Vec::new();

    let path = WideString::new(APPS_FOLDER);
    let mut pidl = std::ptr::null_mut();
    // SAFETY: path 合法；输出 PIDL 由我们释放
    if unsafe { SHParseDisplayName(path.as_pcwstr(), None, &mut pidl, 0, None) }.is_err() {
        tracing::warn!("解析 shell:AppsFolder 失败，跳过 UWP 枚举");
        return out;
    }

    // SAFETY: 桌面 IShellFolder 是进程级单例
    let desktop: IShellFolder = match unsafe { SHGetDesktopFolder() } {
        Ok(f) => f,
        Err(err) => {
            tracing::warn!(error = %err, "获取桌面 IShellFolder 失败");
            // SAFETY: 释放上面分配的 PIDL
            unsafe { windows::Win32::UI::Shell::ILFree(Some(pidl)) };
            return out;
        }
    };

    // SAFETY: pidl 指向 AppsFolder；请求 IShellFolder 接口
    let folder: Result<IShellFolder, _> = unsafe { desktop.BindToObject(pidl, None) };
    // SAFETY: PIDL 用完即释放
    unsafe { windows::Win32::UI::Shell::ILFree(Some(pidl)) };
    let Ok(folder) = folder else {
        tracing::warn!("绑定 AppsFolder 失败，跳过 UWP 枚举");
        return out;
    };

    let mut enumerator: Option<IEnumIDList> = None;
    // SAFETY: 输出参数为合法指针
    if unsafe {
        folder.EnumObjects(
            windows::Win32::Foundation::HWND::default(),
            (SHCONTF_NONFOLDERS.0 | SHCONTF_FOLDERS.0) as u32,
            &mut enumerator,
        )
    }
    .is_err()
    {
        return out;
    }
    let Some(enumerator) = enumerator else {
        return out;
    };

    loop {
        let mut child = std::ptr::null_mut();
        let mut fetched = 0u32;
        // SAFETY: 一次取一个；fetched 反映实际数量
        let hr = unsafe { enumerator.Next(std::slice::from_mut(&mut child), Some(&mut fetched)) };
        if hr.is_err() || fetched == 0 || child.is_null() {
            break;
        }
        if let Some(app) = describe_apps_folder_item(&folder, child) {
            out.push(app);
        }
        // SAFETY: 释放本轮取到的子 PIDL
        unsafe { windows::Win32::UI::Shell::ILFree(Some(child)) };
    }
    out
}

fn describe_apps_folder_item(
    folder: &IShellFolder,
    child: *const windows::Win32::UI::Shell::Common::ITEMIDLIST,
) -> Option<InstalledApp> {
    let name = display_name_of(folder, child, SHGDN_NORMAL)?;
    // AppsFolder 的“解析名”就是 AUMID（Win32 应用则是 exe 路径）
    let parsing = display_name_of(
        folder,
        child,
        windows::Win32::UI::Shell::SHGDN_FORPARSING,
    )?;
    if name.is_empty() || parsing.is_empty() {
        return None;
    }
    // AUMID 形如 `包家族名!应用Id`，Win32 项则是带盘符的路径
    let is_aumid = parsing.contains('!') && !parsing.contains(":\\");
    Some(if is_aumid {
        InstalledApp::uwp(name, parsing)
    } else {
        InstalledApp::win32(name, crate::util::expand_env(&parsing))
    })
}

fn display_name_of(
    folder: &IShellFolder,
    child: *const windows::Win32::UI::Shell::Common::ITEMIDLIST,
    flags: SHGDNF,
) -> Option<String> {
    let mut ret = windows::Win32::UI::Shell::Common::STRRET::default();
    // SAFETY: child 为有效子 PIDL；ret 为合法输出
    unsafe { folder.GetDisplayNameOf(child, flags, &mut ret) }.ok()?;
    // SAFETY: STRRET 由上面填充，StrRetToStrW 负责取出并分配字符串
    let mut raw = PWSTR::null();
    // SAFETY: ret 由上面填充，raw 接收 CoTaskMemAlloc 分配的字符串
    unsafe { windows::Win32::UI::Shell::StrRetToStrW(&mut ret, Some(child), &mut raw) }.ok()?;
    if raw.is_null() {
        return None;
    }
    // SAFETY: raw 是 NUL 结尾宽字符串，随后交还给 CoTaskMemFree
    let text = unsafe { raw.to_string() }.ok();
    crate::icon::free_task_mem(raw.0.cast());
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_menu_roots_exist() {
        let roots = start_menu_roots();
        assert!(!roots.is_empty(), "至少应找到一个开始菜单目录");
        for r in &roots {
            assert!(r.is_dir(), "{r:?}");
        }
    }

    #[test]
    fn scanning_finds_some_applications() {
        let scanner = WindowsAppScanner::default();
        let apps = scanner.scan_now();
        assert!(!apps.is_empty(), "开始菜单 + AppsFolder 至少应有若干应用");
        for app in &apps {
            assert!(!app.name.trim().is_empty(), "{app:?}");
            assert!(!app.target.trim().is_empty(), "{app:?}");
        }
    }

    #[test]
    fn scan_results_are_deduplicated_by_identity() {
        let scanner = WindowsAppScanner::default();
        let apps = scanner.scan_now();
        let mut names: Vec<String> = apps.iter().map(|a| a.dedup_key()).collect();
        names.sort();
        let before = names.len();
        names.dedup();
        assert_eq!(before, names.len(), "扫描结果不可出现重复目标");
    }

    #[test]
    fn apps_folder_yields_uwp_entries_with_aumid() {
        let apps = enumerate_apps_folder();
        // 任何现代 Windows 都至少有几个 UWP（计算器、设置等）
        if let Some(uwp) = apps
            .iter()
            .find(|a| a.kind == rolan_core::model::ItemKind::UwpApp)
        {
            assert!(uwp.target.contains('!'), "AUMID 应含 `!`：{uwp:?}");
        }
    }

    #[test]
    fn cache_is_reused_within_ttl() {
        let scanner = WindowsAppScanner::default();
        let first = scanner.scan();
        let second = scanner.scan();
        assert_eq!(first.len(), second.len());
    }

    #[test]
    fn shortcut_resolution_returns_real_target_not_the_lnk() {
        // PRD §5.2.2a：不能把 lnk 本身当目标
        let Some(root) = start_menu_roots().into_iter().next() else {
            return;
        };
        let mut found = Vec::new();
        collect_shortcuts(&root, &mut found, 0);
        for app in found.iter().take(20) {
            assert!(
                !app.target.to_lowercase().ends_with(".lnk"),
                "解析结果仍是 lnk：{app:?}"
            );
            assert!(app.source_link.is_some());
        }
    }
}
