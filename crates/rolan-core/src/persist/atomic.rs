//! 原子写（PRD §5.8.2）。
//!
//! 语义等价于 Windows 的 `ReplaceFile` / .NET `File.Replace`：
//! 先写 `*.tmp` 并 flush + fsync，再把旧文件复制成 `*.bak`，最后 rename 覆盖目标。
//! rename 在同卷内是原子操作（Windows 走 `MoveFileEx(MOVEFILE_REPLACE_EXISTING)`），
//! 因此“强杀进程 / 断电”不会留下半截文件（PRD §1.4 数据完整性）。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 原子写入的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtomicWrite {
    /// 实际写入的目标
    pub target: PathBuf,
    /// 本次是否生成了 `.bak`
    pub backup_written: bool,
}

/// 原子写入字节内容。
///
/// `backup` 为 None 时不保留备份。
pub fn write_atomic(
    target: &Path,
    contents: &[u8],
    backup: Option<&Path>,
) -> std::io::Result<AtomicWrite> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_sibling(target);

    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(contents)?;
        file.flush()?;
        file.sync_all()?;
    }

    let mut backup_written = false;
    if let Some(bak) = backup {
        if target.exists() {
            // 复制而非 rename：rename 会让目标短暂消失
            match fs::copy(target, bak) {
                Ok(_) => backup_written = true,
                Err(err) => {
                    tracing::warn!(error = %err, path = %bak.display(), "写备份失败，继续原子替换");
                }
            }
        }
    }

    match fs::rename(&tmp, target) {
        Ok(()) => {}
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    }

    // 目录项也 fsync，确保 rename 落盘
    #[cfg(unix)]
    if let Some(parent) = target.parent() {
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }

    Ok(AtomicWrite {
        target: target.to_path_buf(),
        backup_written,
    })
}

/// 原子写入 UTF-8 文本。
pub fn write_atomic_str(
    target: &Path,
    contents: &str,
    backup: Option<&Path>,
) -> std::io::Result<AtomicWrite> {
    write_atomic(target, contents.as_bytes(), backup)
}

fn temp_sibling(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("rolan"));
    name.push(format!(".{}.tmp", std::process::id()));
    match target.parent() {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// 清理遗留的 `*.tmp`（上次崩溃留下的）。
pub fn cleanup_stale_temps(dir: &Path) -> std::io::Result<usize> {
    let mut removed = 0usize;
    if !dir.is_dir() {
        return Ok(0);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".tmp") {
            if fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_content_and_leaves_no_temp() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("data.json");
        let bak = tmp.path().join("data.json.bak");

        let r = write_atomic_str(&target, "{\"a\":1}", Some(&bak)).unwrap();
        assert!(!r.backup_written, "首次写入无旧文件，不该有 bak");
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"a\":1}");
        assert!(!bak.exists());

        let leftovers: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "不应留下 tmp 文件");
    }

    #[test]
    fn second_write_produces_backup_of_previous_content() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("data.json");
        let bak = tmp.path().join("data.json.bak");

        write_atomic_str(&target, "v1", Some(&bak)).unwrap();
        let r = write_atomic_str(&target, "v2", Some(&bak)).unwrap();
        assert!(r.backup_written);
        assert_eq!(fs::read_to_string(&target).unwrap(), "v2");
        assert_eq!(fs::read_to_string(&bak).unwrap(), "v1");
    }

    #[test]
    fn creates_missing_parent_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("a/b/c/data.json");
        write_atomic_str(&target, "x", None).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "x");
    }

    #[test]
    fn cleanup_removes_stale_temp_files() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("data.json.999.tmp"), b"junk").unwrap();
        fs::write(tmp.path().join("data.json"), b"keep").unwrap();
        assert_eq!(cleanup_stale_temps(tmp.path()).unwrap(), 1);
        assert!(tmp.path().join("data.json").exists());
    }

    #[test]
    fn repeated_writes_keep_file_readable() {
        // 模拟频繁写入，目标文件任何时刻都必须是完整 JSON
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("data.json");
        let bak = tmp.path().join("data.json.bak");
        for i in 0..50 {
            let body = format!("{{\"n\":{i}}}");
            write_atomic_str(&target, &body, Some(&bak)).unwrap();
            let read = fs::read_to_string(&target).unwrap();
            let parsed: serde_json::Value = serde_json::from_str(&read).unwrap();
            assert_eq!(parsed["n"], i);
        }
    }
}
