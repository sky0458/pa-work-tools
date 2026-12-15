//! 每日快照（PRD §5.8.2）。逻辑与 macOS 版 `SnapshotManager` 一致：
//! 每日首次变更时自动快照，保留最近 7 份，设置页可一键恢复。

use std::fs;
use std::path::{Path, PathBuf};

use time::OffsetDateTime;

/// 保留的快照份数。
pub const KEEP_SNAPSHOTS: usize = 7;

const PREFIX: &str = "data-";
const SUFFIX: &str = ".json";

/// 一份快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub path: PathBuf,
    /// `YYYY-MM-DD`
    pub date: String,
    pub size_bytes: u64,
}

/// 今天的日期串（本地时区，取不到偏移时退回 UTC）。
pub fn today_stamp() -> String {
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    )
}

fn snapshot_path(dir: &Path, stamp: &str) -> PathBuf {
    dir.join(format!("{PREFIX}{stamp}{SUFFIX}"))
}

/// 列出全部快照，按日期倒序（最新在前）。
pub fn list(dir: &Path) -> std::io::Result<Vec<Snapshot>> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(rest) = name.strip_prefix(PREFIX) else {
            continue;
        };
        let Some(date) = rest.strip_suffix(SUFFIX) else {
            continue;
        };
        if date.len() != 10 {
            continue;
        }
        let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        out.push(Snapshot {
            path: entry.path(),
            date: date.to_string(),
            size_bytes,
        });
    }
    // 日期串是定长的，字典序即时间序
    out.sort_by(|a, b| b.date.cmp(&a.date));
    Ok(out)
}

/// 今天是否已经有快照。
pub fn has_today(dir: &Path) -> bool {
    snapshot_path(dir, &today_stamp()).exists()
}

/// 若今天还没快照，则以 `contents` 建立一份并裁剪到 [`KEEP_SNAPSHOTS`] 份。
///
/// 返回新建的快照；今天已有则返回 `Ok(None)`。
pub fn snapshot_if_needed(dir: &Path, contents: &[u8]) -> std::io::Result<Option<Snapshot>> {
    fs::create_dir_all(dir)?;
    let stamp = today_stamp();
    let path = snapshot_path(dir, &stamp);
    if path.exists() {
        return Ok(None);
    }
    super::atomic::write_atomic(&path, contents, None)?;
    prune(dir)?;
    Ok(Some(Snapshot {
        path,
        date: stamp,
        size_bytes: contents.len() as u64,
    }))
}

/// 强制建立/覆盖今天的快照（用于“恢复前先自保”）。
pub fn snapshot_force(dir: &Path, contents: &[u8]) -> std::io::Result<Snapshot> {
    fs::create_dir_all(dir)?;
    let stamp = today_stamp();
    let path = snapshot_path(dir, &stamp);
    super::atomic::write_atomic(&path, contents, None)?;
    prune(dir)?;
    Ok(Snapshot {
        path,
        date: stamp,
        size_bytes: contents.len() as u64,
    })
}

/// 裁剪到最多 [`KEEP_SNAPSHOTS`] 份，返回删除数量。
pub fn prune(dir: &Path) -> std::io::Result<usize> {
    let all = list(dir)?;
    if all.len() <= KEEP_SNAPSHOTS {
        return Ok(0);
    }
    let mut removed = 0;
    for snap in all.into_iter().skip(KEEP_SNAPSHOTS) {
        if fs::remove_file(&snap.path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// 读取某份快照的内容。
pub fn read(snapshot: &Snapshot) -> std::io::Result<String> {
    fs::read_to_string(&snapshot.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_snapshot(dir: &Path, date: &str, body: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(format!("data-{date}.json")), body).unwrap();
    }

    #[test]
    fn today_stamp_is_iso_date() {
        let s = today_stamp();
        assert_eq!(s.len(), 10, "{s}");
        assert_eq!(s.as_bytes()[4], b'-');
        assert_eq!(s.as_bytes()[7], b'-');
        assert!(s[..4].parse::<u32>().unwrap() >= 2024);
    }

    #[test]
    fn first_call_creates_snapshot_second_is_noop() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Snapshots");
        assert!(!has_today(&dir));
        let created = snapshot_if_needed(&dir, b"{\"v\":1}").unwrap();
        assert!(created.is_some());
        assert!(has_today(&dir));
        // 同一天再次变更不应重复快照
        assert!(snapshot_if_needed(&dir, b"{\"v\":2}").unwrap().is_none());
        let all = list(&dir).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(read(&all[0]).unwrap(), "{\"v\":1}");
    }

    #[test]
    fn keeps_only_seven_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Snapshots");
        for day in 1..=12 {
            write_snapshot(&dir, &format!("2026-01-{day:02}"), "x");
        }
        assert_eq!(list(&dir).unwrap().len(), 12);
        let removed = prune(&dir).unwrap();
        assert_eq!(removed, 5);
        let kept = list(&dir).unwrap();
        assert_eq!(kept.len(), KEEP_SNAPSHOTS);
        assert_eq!(kept[0].date, "2026-01-12");
        assert_eq!(kept[6].date, "2026-01-06");
    }

    #[test]
    fn list_is_newest_first_and_ignores_foreign_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Snapshots");
        write_snapshot(&dir, "2026-03-01", "a");
        write_snapshot(&dir, "2026-02-01", "b");
        fs::write(dir.join("readme.txt"), "junk").unwrap();
        fs::write(dir.join("data-bad.json"), "junk").unwrap();
        let all = list(&dir).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].date, "2026-03-01");
        assert_eq!(all[1].date, "2026-02-01");
    }

    #[test]
    fn force_overwrites_today() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Snapshots");
        snapshot_if_needed(&dir, b"first").unwrap();
        snapshot_force(&dir, b"second").unwrap();
        let all = list(&dir).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(read(&all[0]).unwrap(), "second");
    }

    #[test]
    fn list_on_missing_dir_is_empty_not_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(list(&tmp.path().join("nope")).unwrap().is_empty());
    }
}
