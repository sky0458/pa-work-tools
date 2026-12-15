//! 数据仓库：加载 / 保存 / 导入导出 / 外部更新检测（PRD §5.8）。

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{Database, Id, Platform};
use crate::persist::paths::DataPaths;
use crate::persist::{atomic, snapshot};

/// 加载时实际用到的来源，便于在设置页/日志里说明发生了降级。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadSource {
    /// 正常读取 `data.json`
    DataFile,
    /// `data.json` 损坏，回退 `.bak`
    Backup,
    /// `.bak` 也不可用，回退某份快照
    Snapshot(String),
    /// 全部不可用，按首次运行初始化
    FirstRun,
}

/// 加载结果。
#[derive(Debug, Clone)]
pub struct LoadResult {
    pub database: Database,
    pub source: LoadSource,
    /// 读取过程中遇到的可恢复错误描述（写日志用）
    pub warnings: Vec<String>,
}

/// 导入模式（PRD §5.8.3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    /// 合并：同名分组合并，项目追加
    Merge,
    /// 覆盖：整体替换
    Overwrite,
}

/// 导入结果统计。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub groups_added: usize,
    pub groups_merged: usize,
    pub items_added: usize,
    /// 因跨平台不可迁移而标记断链的项目数（附录 B）
    pub items_marked_broken: usize,
    /// 因跨平台不可迁移而丢弃的字段数
    pub fields_dropped: usize,
}

/// 外部更新检测结果（PRD §5.8.5 同步盘冲突）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalChange {
    /// 磁盘内容与内存一致
    InSync,
    /// 磁盘上有更新的写入（另一台机器）
    DiskIsNewer { disk_last_write_at: i64 },
    /// 磁盘文件不存在
    Missing,
}

/// 文件仓库。
#[derive(Debug, Clone)]
pub struct Repository {
    pub paths: DataPaths,
}

/// 导出/导入用的信封。
///
/// `schemaVersion` / `platform` 由内嵌的 [`Database`] 提供（flatten），
/// 这里只额外记录导出时间，避免与 `Database` 的同名字段重复。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    pub exported_at: i64,
    #[serde(flatten)]
    pub database: Database,
}

impl Repository {
    pub fn new(paths: DataPaths) -> Self {
        Repository { paths }
    }

    /// 按 `data.json` → `.bak` → 最新快照 → 首次运行的顺序加载（PRD §5.8 验收）。
    pub fn load(&self) -> LoadResult {
        let mut warnings = Vec::new();

        if let Some(db) = self.try_read(&self.paths.data_file, &mut warnings) {
            return LoadResult {
                database: db,
                source: LoadSource::DataFile,
                warnings,
            };
        }
        if let Some(db) = self.try_read(&self.paths.backup_file, &mut warnings) {
            return LoadResult {
                database: db,
                source: LoadSource::Backup,
                warnings,
            };
        }
        if let Ok(snapshots) = snapshot::list(&self.paths.snapshots_dir) {
            for snap in snapshots {
                if let Some(db) = self.try_read(&snap.path, &mut warnings) {
                    return LoadResult {
                        database: db,
                        source: LoadSource::Snapshot(snap.date),
                        warnings,
                    };
                }
            }
        }
        LoadResult {
            database: Database::first_run(),
            source: LoadSource::FirstRun,
            warnings,
        }
    }

    fn try_read(&self, path: &Path, warnings: &mut Vec<String>) -> Option<Database> {
        if !path.exists() {
            return None;
        }
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(err) => {
                warnings.push(format!("读取 {} 失败：{err}", path.display()));
                return None;
            }
        };
        match serde_json::from_str::<Database>(&text) {
            Ok(mut db) => {
                db.migrate();
                Some(db)
            }
            Err(err) => {
                warnings.push(format!("解析 {} 失败：{err}", path.display()));
                None
            }
        }
    }

    /// 原子保存，并在每天首次变更时建立快照。
    pub fn save(&self, db: &mut Database) -> anyhow::Result<()> {
        self.paths.ensure_dirs()?;
        // 快照存的是“变更前”的内容，因此先快照再写
        if !snapshot::has_today(&self.paths.snapshots_dir) {
            if let Ok(previous) = fs::read(&self.paths.data_file) {
                if let Err(err) = snapshot::snapshot_if_needed(&self.paths.snapshots_dir, &previous)
                {
                    tracing::warn!(error = %err, "每日快照失败，继续保存");
                }
            }
        }
        db.last_write_at = crate::now_unix();
        db.platform = Platform::current();
        db.schema_version = crate::model::SCHEMA_VERSION;
        let json = serde_json::to_string_pretty(db)?;
        atomic::write_atomic_str(
            &self.paths.data_file,
            &json,
            Some(&self.paths.backup_file),
        )?;
        Ok(())
    }

    /// 与磁盘比对，检测另一台机器是否写过（PRD §5.8.5）。
    pub fn detect_external_change(&self, in_memory: &Database) -> ExternalChange {
        if !self.paths.data_file.exists() {
            return ExternalChange::Missing;
        }
        let Ok(text) = fs::read_to_string(&self.paths.data_file) else {
            return ExternalChange::Missing;
        };
        let Ok(disk) = serde_json::from_str::<Database>(&text) else {
            return ExternalChange::Missing;
        };
        if disk.last_write_at > in_memory.last_write_at {
            ExternalChange::DiskIsNewer {
                disk_last_write_at: disk.last_write_at,
            }
        } else {
            ExternalChange::InSync
        }
    }

    /// 导出为单个 JSON（PRD §5.8.3）。
    pub fn export(&self, db: &Database, target: &Path) -> anyhow::Result<()> {
        let mut database = db.clone();
        database.schema_version = crate::model::SCHEMA_VERSION;
        database.platform = Platform::current();
        let envelope = Envelope {
            exported_at: crate::now_unix(),
            database,
        };
        let json = serde_json::to_string_pretty(&envelope)?;
        atomic::write_atomic_str(target, &json, None)?;
        Ok(())
    }
}

/// 从 JSON 文本导入（PRD §5.8.3 + 附录 B 跨平台处理）。
pub fn import_from_str(
    current: &mut Database,
    text: &str,
    mode: ImportMode,
) -> anyhow::Result<ImportReport> {
    let mut incoming: Database = serde_json::from_str(text)?;
    incoming.migrate();
    let mut report = ImportReport::default();
    let cross_platform = incoming.platform != Platform::current();

    if cross_platform {
        sanitize_cross_platform(&mut incoming, &mut report);
    }

    match mode {
        ImportMode::Overwrite => {
            report.groups_added = incoming.groups.len();
            report.items_added = incoming.total_items();
            let selected = incoming.groups.first().map(|g| g.id.clone());
            current.groups = incoming.groups;
            current.settings = incoming.settings;
            current.selected_group = selected;
        }
        ImportMode::Merge => {
            for group in incoming.groups {
                let existing_idx = current
                    .groups
                    .iter()
                    .position(|g| g.name == group.name)
                    .or_else(|| current.group_index(&group.id));
                match existing_idx {
                    Some(idx) => {
                        report.groups_merged += 1;
                        for mut item in group.items {
                            // 重新分配 id，避免与本机项目冲突
                            if current.find_item(&item.id).is_some() {
                                item.id = Id::new();
                            }
                            current.groups[idx].items.push(item);
                            report.items_added += 1;
                        }
                    }
                    None => {
                        report.groups_added += 1;
                        report.items_added += group.items.len();
                        current.groups.push(group);
                    }
                }
            }
        }
    }
    current.migrate();
    Ok(report)
}

/// 附录 B：只承诺“分组结构 + 网址项目 + 外观设置”可跨平台迁移，
/// 其余条目走断链重定位流程。
fn sanitize_cross_platform(incoming: &mut Database, report: &mut ImportReport) {
    use crate::model::{ItemKind, LinkState};
    for group in &mut incoming.groups {
        for item in &mut group.items {
            // 路径语义不通用 → 标记断链
            if item.kind.is_filesystem() || item.kind == ItemKind::UwpApp {
                item.link_state = LinkState::Broken;
                report.items_marked_broken += 1;
            }
            // 平台私有字段一律丢弃
            if item.file_id.take().is_some() {
                report.fields_dropped += 1;
            }
            if item.hotkey.take().is_some() {
                report.fields_dropped += 1; // Carbon VK ≠ Windows VK
            }
            if item.launch.open_with_path.take().is_some() {
                report.fields_dropped += 1; // bundleID ≠ exe 路径
            }
            if item.launch.browser_path.take().is_some() {
                report.fields_dropped += 1;
            }
        }
    }
    // 呼出热键同理不可迁移，退回默认
    incoming.settings.summon.hotkey = crate::model::Hotkey::default_summon();
    incoming.settings.summon.search_hotkey = None;
    incoming.platform = Platform::current();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Group, Item, ItemKind, LinkState, ThemeId};

    fn repo() -> (tempfile::TempDir, Repository) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataPaths::with_root(tmp.path().join("Rolan"));
        paths.ensure_dirs().unwrap();
        (tmp, Repository::new(paths))
    }

    #[test]
    fn load_on_empty_dir_is_first_run() {
        let (_tmp, repo) = repo();
        let r = repo.load();
        assert_eq!(r.source, LoadSource::FirstRun);
        assert_eq!(r.database.groups.len(), 1);
        assert_eq!(r.database.groups[0].name, "常用");
    }

    #[test]
    fn save_then_load_round_trips_100_percent() {
        let (_tmp, repo) = repo();
        let mut db = Database::first_run();
        let gid = db.groups[0].id.clone();
        db.group_mut(&gid)
            .unwrap()
            .items
            .push(Item::new("微信", ItemKind::App, r"C:\WeChat\WeChat.exe"));
        db.settings.appearance.theme = ThemeId::Indigo;
        repo.save(&mut db).unwrap();

        let r = repo.load();
        assert_eq!(r.source, LoadSource::DataFile);
        assert_eq!(r.database.groups, db.groups);
        assert_eq!(r.database.settings, db.settings);
        assert!(r.database.last_write_at > 0);
    }

    #[test]
    fn corrupted_data_file_falls_back_to_backup() {
        // PRD §5.8 验收：强杀进程后配置文件可正常读取（或从 .bak/快照恢复）
        let (_tmp, repo) = repo();
        let mut db = Database::first_run();
        db.group_mut(&db.groups[0].id.clone())
            .unwrap()
            .items
            .push(Item::new("A", ItemKind::File, "a"));
        repo.save(&mut db).unwrap();
        // 第二次保存产生 .bak
        db.group_mut(&db.groups[0].id.clone())
            .unwrap()
            .items
            .push(Item::new("B", ItemKind::File, "b"));
        repo.save(&mut db).unwrap();
        assert!(repo.paths.backup_file.exists());

        // 模拟断电写坏
        fs::write(&repo.paths.data_file, b"{ this is not json").unwrap();
        let r = repo.load();
        assert_eq!(r.source, LoadSource::Backup);
        assert_eq!(r.database.total_items(), 1, "bak 里是上一版（只有 A）");
        assert!(!r.warnings.is_empty());
    }

    #[test]
    fn corrupted_data_and_backup_fall_back_to_snapshot() {
        let (_tmp, repo) = repo();
        let mut db = Database::first_run();
        db.group_mut(&db.groups[0].id.clone())
            .unwrap()
            .items
            .push(Item::new("Snap", ItemKind::File, "s"));
        repo.save(&mut db).unwrap();
        // 造一份快照（内容为当前 data.json）
        let body = fs::read(&repo.paths.data_file).unwrap();
        snapshot::snapshot_force(&repo.paths.snapshots_dir, &body).unwrap();

        fs::write(&repo.paths.data_file, b"broken").unwrap();
        fs::write(&repo.paths.backup_file, b"also broken").unwrap();
        let r = repo.load();
        assert!(matches!(r.source, LoadSource::Snapshot(_)), "{:?}", r.source);
        assert_eq!(r.database.total_items(), 1);
    }

    #[test]
    fn daily_snapshot_created_on_first_save_after_existing_file() {
        let (_tmp, repo) = repo();
        let mut db = Database::first_run();
        repo.save(&mut db).unwrap();
        assert!(
            snapshot::list(&repo.paths.snapshots_dir).unwrap().is_empty(),
            "首次保存时没有旧文件，不该有快照"
        );
        repo.save(&mut db).unwrap();
        assert_eq!(snapshot::list(&repo.paths.snapshots_dir).unwrap().len(), 1);
        repo.save(&mut db).unwrap();
        assert_eq!(
            snapshot::list(&repo.paths.snapshots_dir).unwrap().len(),
            1,
            "同一天只快照一次"
        );
    }

    #[test]
    fn export_then_import_overwrite_restores_everything() {
        // PRD §5.8 验收：导出再导入还原率 100%
        let (tmp, repo) = repo();
        let mut db = Database::first_run();
        let gid = db.groups[0].id.clone();
        db.group_mut(&gid)
            .unwrap()
            .items
            .push(Item::new("微信", ItemKind::App, r"C:\WeChat\WeChat.exe"));
        let mut g2 = Group::new("开发").with_emoji("🛠");
        g2.items
            .push(Item::new("VS Code", ItemKind::App, r"C:\Code\Code.exe"));
        db.groups.push(g2);
        db.settings.appearance.theme = ThemeId::Bamboo;

        let out = tmp.path().join("export.json");
        repo.export(&db, &out).unwrap();

        let text = fs::read_to_string(&out).unwrap();
        let mut fresh = Database::first_run();
        let report = import_from_str(&mut fresh, &text, ImportMode::Overwrite).unwrap();
        assert_eq!(report.items_added, 2);
        assert_eq!(fresh.groups, db.groups);
        assert_eq!(fresh.settings, db.settings);
    }

    #[test]
    fn import_merge_appends_into_same_named_group() {
        let mut current = Database::first_run();
        let gid = current.groups[0].id.clone();
        current
            .group_mut(&gid)
            .unwrap()
            .items
            .push(Item::new("已有", ItemKind::File, "x"));

        let mut incoming = Database::first_run(); // 也有“常用”组
        let igid = incoming.groups[0].id.clone();
        incoming
            .group_mut(&igid)
            .unwrap()
            .items
            .push(Item::new("导入的", ItemKind::File, "y"));
        incoming.groups.push({
            let mut g = Group::new("新组");
            g.items.push(Item::new("新项", ItemKind::File, "z"));
            g
        });
        let text = serde_json::to_string(&incoming).unwrap();

        let report = import_from_str(&mut current, &text, ImportMode::Merge).unwrap();
        assert_eq!(report.groups_merged, 1);
        assert_eq!(report.groups_added, 1);
        assert_eq!(report.items_added, 2);
        assert_eq!(current.groups.len(), 2);
        assert_eq!(current.groups[0].items.len(), 2);
    }

    /// 与当前构建平台不同的另一个平台，让跨平台测试在任意宿主上都成立。
    fn foreign_platform() -> Platform {
        if Platform::current() == Platform::Macos {
            Platform::Windows
        } else {
            Platform::Macos
        }
    }

    #[test]
    fn cross_platform_import_marks_paths_broken_and_drops_private_fields() {
        // 附录 B：只承诺分组结构 + 网址项目 + 外观设置可迁移
        let mut incoming = Database::first_run();
        incoming.platform = foreign_platform();
        let gid = incoming.groups[0].id.clone();
        let mut app = Item::new("Safari", ItemKind::App, "/Applications/Safari.app");
        app.hotkey = Some(crate::model::Hotkey::parse("Alt+2").unwrap());
        app.launch.open_with_path = Some("com.apple.Safari".into());
        app.file_id = Some(crate::model::FileTrack {
            volume_guid: "mac".into(),
            file_id: "abc".into(),
        });
        let url = Item::new("GitHub", ItemKind::Url, "https://github.com");
        incoming.group_mut(&gid).unwrap().items.push(app);
        incoming.group_mut(&gid).unwrap().items.push(url);
        incoming.settings.appearance.theme = ThemeId::Dune;
        let text = serde_json::to_string(&incoming).unwrap();

        let mut current = Database::first_run();
        let report = import_from_str(&mut current, &text, ImportMode::Overwrite).unwrap();
        assert_eq!(report.items_marked_broken, 1, "只有 app 被标断链");
        assert_eq!(report.fields_dropped, 3);

        let items = &current.groups[0].items;
        let app = items.iter().find(|i| i.name == "Safari").unwrap();
        assert_eq!(app.link_state, LinkState::Broken);
        assert!(app.hotkey.is_none());
        assert!(app.file_id.is_none());
        assert!(app.launch.open_with_path.is_none());

        let url = items.iter().find(|i| i.name == "GitHub").unwrap();
        assert_eq!(url.link_state, LinkState::Ok, "网址项目可迁移");

        // 外观设置可迁移；呼出热键退回默认
        assert_eq!(current.settings.appearance.theme, ThemeId::Dune);
        assert_eq!(
            current.settings.summon.hotkey,
            crate::model::Hotkey::default_summon()
        );
    }

    #[test]
    fn external_change_detection() {
        let (_tmp, repo) = repo();
        let mut db = Database::first_run();
        assert_eq!(repo.detect_external_change(&db), ExternalChange::Missing);
        repo.save(&mut db).unwrap();
        assert_eq!(repo.detect_external_change(&db), ExternalChange::InSync);

        // 模拟另一台机器写入更新的时间戳
        let mut newer = db.clone();
        newer.last_write_at = db.last_write_at + 100;
        let json = serde_json::to_string(&newer).unwrap();
        fs::write(&repo.paths.data_file, json).unwrap();
        assert_eq!(
            repo.detect_external_change(&db),
            ExternalChange::DiskIsNewer {
                disk_last_write_at: db.last_write_at + 100
            }
        );
    }

    #[test]
    fn import_merge_reassigns_conflicting_ids() {
        let mut current = Database::first_run();
        let gid = current.groups[0].id.clone();
        let shared = Item::new("同一个", ItemKind::File, "x");
        current.group_mut(&gid).unwrap().items.push(shared.clone());

        let mut incoming = Database::first_run();
        let igid = incoming.groups[0].id.clone();
        incoming.group_mut(&igid).unwrap().items.push(shared);
        let text = serde_json::to_string(&incoming).unwrap();

        import_from_str(&mut current, &text, ImportMode::Merge).unwrap();
        let ids: Vec<&Id> = current.groups[0].items.iter().map(|i| &i.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1], "冲突 id 必须重新分配");
    }
}
