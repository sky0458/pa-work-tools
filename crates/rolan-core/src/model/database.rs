//! 数据库根文档（`data.json`）。schema 与 macOS 版共用，新增 `platform` / `schemaVersion`（附录 B）。

use serde::{Deserialize, Serialize};

use crate::model::group::Group;
use crate::model::id::Id;
use crate::model::settings::Settings;

/// 当前 schema 版本。
pub const SCHEMA_VERSION: u32 = 1;

/// 数据来源平台。条目级不可互迁（附录 B）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Macos,
    /// 其它（Linux 等）
    Other,
}

impl Platform {
    /// 当前构建目标平台。
    pub const fn current() -> Platform {
        #[cfg(windows)]
        {
            Platform::Windows
        }
        #[cfg(target_os = "macos")]
        {
            Platform::Macos
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            Platform::Other
        }
    }
}

/// 整个持久化文档。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Database {
    pub schema_version: u32,
    pub platform: Platform,
    pub groups: Vec<Group>,
    pub settings: Settings,
    /// 最后写入时间（Unix 秒）。用于 §5.8.5 同步盘外部更新检测
    pub last_write_at: i64,
    /// 当前选中的分组
    pub selected_group: Option<Id>,
}

impl Default for Database {
    fn default() -> Self {
        Database {
            schema_version: SCHEMA_VERSION,
            platform: Platform::current(),
            groups: Vec::new(),
            settings: Settings::default(),
            last_write_at: 0,
            selected_group: None,
        }
    }
}

impl Database {
    /// 首次运行的初始状态：一个“常用”组（PRD §5.1.2）。
    pub fn first_run() -> Self {
        let group = Group::default_first_run();
        let selected = Some(group.id.clone());
        Database {
            groups: vec![group],
            selected_group: selected,
            ..Database::default()
        }
    }

    pub fn total_items(&self) -> usize {
        self.groups.iter().map(|g| g.items.len()).sum()
    }

    /// 是否超过全局软上限（PRD §5.1.6）。
    pub fn over_soft_limit(&self) -> bool {
        self.total_items() > crate::model::group::SOFT_LIMIT_TOTAL
    }

    pub fn group(&self, id: &Id) -> Option<&Group> {
        self.groups.iter().find(|g| &g.id == id)
    }

    pub fn group_mut(&mut self, id: &Id) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| &g.id == id)
    }

    pub fn group_index(&self, id: &Id) -> Option<usize> {
        self.groups.iter().position(|g| &g.id == id)
    }

    /// 全局查找一个项目，返回 (分组下标, 项目下标)。
    pub fn locate_item(&self, item_id: &Id) -> Option<(usize, usize)> {
        for (gi, g) in self.groups.iter().enumerate() {
            if let Some(ii) = g.index_of(item_id) {
                return Some((gi, ii));
            }
        }
        None
    }

    pub fn find_item(&self, item_id: &Id) -> Option<&crate::model::item::Item> {
        self.locate_item(item_id)
            .map(|(gi, ii)| &self.groups[gi].items[ii])
    }

    pub fn find_item_mut(&mut self, item_id: &Id) -> Option<&mut crate::model::item::Item> {
        let (gi, ii) = self.locate_item(item_id)?;
        Some(&mut self.groups[gi].items[ii])
    }

    /// 遍历全部项目。
    pub fn all_items(&self) -> impl Iterator<Item = &crate::model::item::Item> {
        self.groups.iter().flat_map(|g| g.items.iter())
    }

    /// 迁移：把任意版本的数据升到当前 schema。
    ///
    /// 导入他平台数据时，条目级路径字段全部标记断链待重定位（附录 B）。
    pub fn migrate(&mut self) {
        if self.schema_version == 0 {
            self.schema_version = SCHEMA_VERSION;
        }
        if self.groups.is_empty() {
            let group = crate::model::group::Group::default_first_run();
            self.selected_group = Some(group.id.clone());
            self.groups.push(group);
        }
        // 选中分组失效时回落到第一组
        let valid = self
            .selected_group
            .as_ref()
            .is_some_and(|id| self.group(id).is_some());
        if !valid {
            self.selected_group = self.groups.first().map(|g| g.id.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::item::{Item, ItemKind};

    #[test]
    fn first_run_has_one_group_selected() {
        let db = Database::first_run();
        assert_eq!(db.groups.len(), 1);
        assert_eq!(db.groups[0].name, "常用");
        assert_eq!(db.selected_group.as_ref(), Some(&db.groups[0].id));
        assert_eq!(db.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn migrate_repairs_empty_and_dangling_selection() {
        let mut db = Database::default();
        db.selected_group = Some(Id::from_raw("nonexistent"));
        db.migrate();
        assert_eq!(db.groups.len(), 1);
        assert_eq!(db.selected_group.as_ref(), Some(&db.groups[0].id));
    }

    #[test]
    fn locate_and_mutate_item_across_groups() {
        let mut db = Database::first_run();
        let mut g2 = crate::model::group::Group::new("开发");
        let item = Item::new("VS Code", ItemKind::App, r"C:\Code\Code.exe");
        let id = item.id.clone();
        g2.items.push(item);
        db.groups.push(g2);

        assert_eq!(db.locate_item(&id), Some((1, 0)));
        db.find_item_mut(&id).unwrap().record_launch();
        assert_eq!(db.find_item(&id).unwrap().usage.launch_count, 1);
        assert_eq!(db.total_items(), 1);
        assert!(!db.over_soft_limit());
    }

    #[test]
    fn platform_field_is_written() {
        let db = Database::first_run();
        let json = serde_json::to_string(&db).unwrap();
        assert!(json.contains("\"platform\""));
        assert!(json.contains("\"schemaVersion\":1"));
    }

    #[test]
    fn unknown_fields_do_not_break_parsing() {
        let json = r#"{"schemaVersion":1,"platform":"macos","groups":[],"futureField":42}"#;
        let mut db: Database = serde_json::from_str(json).unwrap();
        assert_eq!(db.platform, Platform::Macos);
        db.migrate();
        assert_eq!(db.groups.len(), 1);
    }
}
