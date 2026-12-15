//! 数据目录解析（PRD §5.8.1）。
//!
//! - Windows：`%APPDATA%\Rolan\`
//! - macOS：`~/Library/Application Support/Rolan/`
//! - 便携模式：程序目录旁存在 `portable.flag` 时改用程序目录（便于放 U 盘 / 同步盘）

use std::path::{Path, PathBuf};

/// 便携模式标志文件名。
pub const PORTABLE_FLAG: &str = "portable.flag";

/// 数据目录下的固定布局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPaths {
    pub root: PathBuf,
    /// `data.json`
    pub data_file: PathBuf,
    /// `data.json.bak`
    pub backup_file: PathBuf,
    /// `Icons/`
    pub icons_dir: PathBuf,
    /// `Snapshots/`
    pub snapshots_dir: PathBuf,
    /// `log.txt`
    pub log_file: PathBuf,
}

impl DataPaths {
    /// 以给定根目录构造布局（不落盘）。
    pub fn with_root(root: impl Into<PathBuf>) -> DataPaths {
        let root: PathBuf = root.into();
        DataPaths {
            data_file: root.join("data.json"),
            backup_file: root.join("data.json.bak"),
            icons_dir: root.join("Icons"),
            snapshots_dir: root.join("Snapshots"),
            log_file: root.join("log.txt"),
            root,
        }
    }

    /// 按 PRD §5.8.1 规则解析真实数据目录。
    ///
    /// `exe_dir` 传当前可执行文件所在目录，用于便携模式判定。
    pub fn resolve(exe_dir: Option<&Path>) -> DataPaths {
        if let Some(dir) = exe_dir {
            if dir.join(PORTABLE_FLAG).exists() {
                return DataPaths::with_root(dir);
            }
        }
        DataPaths::with_root(default_root())
    }

    /// 创建全部必需目录。
    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        std::fs::create_dir_all(&self.icons_dir)?;
        std::fs::create_dir_all(&self.snapshots_dir)?;
        Ok(())
    }

    /// 自定义图标的完整路径。
    pub fn icon_path(&self, file_name: &str) -> PathBuf {
        self.icons_dir.join(file_name)
    }

    /// 是否处于便携模式（根目录下有标志文件）。
    pub fn is_portable(&self) -> bool {
        self.root.join(PORTABLE_FLAG).exists()
    }
}

fn default_root() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("Rolan");
        }
    }
    if let Some(dirs) = directories_fallback() {
        return dirs;
    }
    std::env::temp_dir().join("Rolan")
}

fn directories_fallback() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        return Some(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Rolan"),
        );
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return Some(PathBuf::from(xdg).join("rolan"));
        }
        let home = std::env::var_os("HOME")?;
        return Some(PathBuf::from(home).join(".config").join("rolan"));
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_relative_to_root() {
        let p = DataPaths::with_root("/tmp/rolan-test");
        assert_eq!(p.data_file, PathBuf::from("/tmp/rolan-test/data.json"));
        assert_eq!(p.backup_file, PathBuf::from("/tmp/rolan-test/data.json.bak"));
        assert_eq!(p.icons_dir, PathBuf::from("/tmp/rolan-test/Icons"));
        assert_eq!(p.snapshots_dir, PathBuf::from("/tmp/rolan-test/Snapshots"));
        assert_eq!(p.log_file, PathBuf::from("/tmp/rolan-test/log.txt"));
        assert_eq!(
            p.icon_path("abc.png"),
            PathBuf::from("/tmp/rolan-test/Icons/abc.png")
        );
    }

    #[test]
    fn ensure_dirs_creates_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let p = DataPaths::with_root(tmp.path().join("Rolan"));
        p.ensure_dirs().unwrap();
        assert!(p.root.is_dir());
        assert!(p.icons_dir.is_dir());
        assert!(p.snapshots_dir.is_dir());
    }

    #[test]
    fn portable_flag_switches_root_to_exe_dir() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(PORTABLE_FLAG), b"").unwrap();
        let p = DataPaths::resolve(Some(tmp.path()));
        assert_eq!(p.root, tmp.path());
        assert!(p.is_portable());
    }

    #[test]
    fn without_flag_uses_platform_default() {
        let tmp = tempfile::tempdir().unwrap();
        let p = DataPaths::resolve(Some(tmp.path()));
        assert_ne!(p.root, tmp.path());
        assert!(p.root.ends_with("Rolan") || p.root.ends_with("rolan"));
    }
}
