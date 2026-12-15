// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 应用状态仓库（组合根 + Repository + Observer，沿用 macOS 版架构）。
//!
//! `AppStore` 持有唯一一份 [`Database`]，所有变更都经过它，从而保证：
//! - 变更即标脏 → 防抖合并写入（PRD §5.8.2）；
//! - 变更即重建搜索索引（PRD §5.4）；
//! - 数据写入与 UI 解耦，任何 UI 崩溃不损坏 `data.json`（PRD §6 稳定性）。

use std::time::Instant;

use crate::model::{
    Database, Group, Hotkey, Id, Item, ItemKind, LinkState, Settings, SystemAction,
};
use crate::persist::{Repository, WriteDebouncer};
use crate::reorder;
use crate::search::{SearchEngine, SearchHit};

/// 变更事件，供 UI 订阅（Observer）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreEvent {
    /// 分组集合发生变化（增删改序）
    GroupsChanged,
    /// 某个分组内的项目发生变化
    ItemsChanged(Id),
    /// 选中分组变化
    SelectionChanged,
    /// 设置变化
    SettingsChanged,
    /// 已落盘
    Saved,
    /// 落盘失败（写日志 + 托盘气泡，不弹崩溃框）
    SaveFailed(String),
}

/// 添加项目时的容量提示（PRD §5.1.6 超出仅提示不阻止）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacityWarning {
    None,
    GroupSoftLimit,
    TotalSoftLimit,
}

/// 应用状态仓库。
pub struct AppStore {
    db: Database,
    serial: u64,
    installed: Vec<(String,String,ItemKind)>,
    engine: SearchEngine,
    debouncer: WriteDebouncer,
    repo: Option<Repository>,
    events: Vec<StoreEvent>,
}

impl std::fmt::Debug for AppStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppStore")
            .field("groups", &self.db.groups.len())
            .field("items", &self.db.total_items())
            .field("indexed", &self.engine.len())
            .field("dirty", &self.debouncer.is_dirty())
            .finish()
    }
}

impl AppStore {
    /// 用给定数据库构造（不带持久化，测试用）。
    pub fn new(db: Database) -> Self {
        let mut store = AppStore {
            db,
            serial:0,
            installed:Vec::new(),
            engine: SearchEngine::default(),
            debouncer: WriteDebouncer::default(),
            repo: None,
            events: Vec::new(),
        };
        store.db.migrate();
        store.reindex();
        store
    }

    /// 从仓库加载。
    pub fn load(repo: Repository) -> (Self, crate::persist::LoadSource, Vec<String>) {
        let result = repo.load();
        let mut store = AppStore::new(result.database);
        store.repo = Some(repo);
        (store, result.source, result.warnings)
    }

    pub fn database(&self) -> &Database {
        &self.db
    }

    pub fn settings(&self) -> &Settings {
        &self.db.settings
    }

    pub fn groups(&self) -> &[Group] {
        &self.db.groups
    }

    pub fn engine(&self) -> &SearchEngine {
        &self.engine
    }

    pub fn is_dirty(&self) -> bool {
        self.debouncer.is_dirty()
    }

    /// 取走累积的事件。
    pub fn drain_events(&mut self) -> Vec<StoreEvent> {
        std::mem::take(&mut self.events)
    }

    fn emit(&mut self, event: StoreEvent) {
        if self.events.last() != Some(&event) {
            self.events.push(event);
        }
    }

    pub fn revision(&self) -> u64 { self.serial }

    fn mark_dirty(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.debouncer.mark_dirty();
    }

    fn reindex(&mut self) {
        self.engine.rebuild(&self.db);
        if self.db.settings.search.search_installed_apps {
            for (index,(name,target,kind)) in self.installed.iter().enumerate() {
                self.engine.index_installed_app(Id::from_raw(format!("catalog:{index}")), name,target,*kind);
            }
        }
    }

    // ---------------- 分组 ----------------

    pub fn selected_group(&self) -> Option<&Group> {
        self.db.selected_group.as_ref().and_then(|id| self.db.group(id))
    }

    pub fn selected_group_id(&self) -> Option<Id> {
        self.db.selected_group.clone()
    }

    pub fn select_group(&mut self, id: &Id) -> bool {
        if self.db.group(id).is_none() || self.db.selected_group.as_ref() == Some(id) {
            return false;
        }
        self.db.selected_group = Some(id.clone());
        self.mark_dirty();
        self.emit(StoreEvent::SelectionChanged);
        true
    }

    /// 选中相邻分组（滚轮 / 左右键切换标签，PRD §5.1.2）。
    pub fn select_relative_group(&mut self, delta: isize) -> bool {
        if self.db.groups.is_empty() {
            return false;
        }
        let current = self
            .db
            .selected_group
            .as_ref()
            .and_then(|id| self.db.group_index(id))
            .unwrap_or(0) as isize;
        let len = self.db.groups.len() as isize;
        let next = (current + delta).rem_euclid(len) as usize;
        let id = self.db.groups[next].id.clone();
        self.select_group(&id)
    }

    pub fn add_group(&mut self, name: impl Into<String>) -> Id {
        let group = Group::new(name);
        let id = group.id.clone();
        self.db.groups.push(group);
        self.db.selected_group = Some(id.clone());
        self.mark_dirty();
        self.emit(StoreEvent::GroupsChanged);
        self.emit(StoreEvent::SelectionChanged);
        id
    }

    pub fn rename_group(&mut self, id: &Id, name: impl Into<String>) -> bool {
        let name = name.into();
        let Some(group) = self.db.group_mut(id) else {
            return false;
        };
        if group.name == name {
            return false;
        }
        group.name = name;
        self.mark_dirty();
        self.emit(StoreEvent::GroupsChanged);
        true
    }

    pub fn set_group_emoji(&mut self, id: &Id, emoji: Option<String>) -> bool {
        let Some(group) = self.db.group_mut(id) else {
            return false;
        };
        if group.emoji == emoji {
            return false;
        }
        group.emoji = emoji;
        self.mark_dirty();
        self.emit(StoreEvent::GroupsChanged);
        true
    }

    /// 删除分组。最后一个分组不允许删除（面板至少要有一个标签）。
    pub fn remove_group(&mut self, id: &Id) -> bool {
        if self.db.groups.len() <= 1 {
            return false;
        }
        let Some(idx) = self.db.group_index(id) else {
            return false;
        };
        self.db.groups.remove(idx);
        if self.db.selected_group.as_ref() == Some(id) {
            let fallback = idx.min(self.db.groups.len() - 1);
            self.db.selected_group = Some(self.db.groups[fallback].id.clone());
            self.emit(StoreEvent::SelectionChanged);
        }
        self.mark_dirty();
        self.reindex();
        self.emit(StoreEvent::GroupsChanged);
        true
    }

    /// 拖拽调整分组顺序。
    pub fn move_group(&mut self, from: usize, to: usize) -> bool {
        if !reorder::apply_move(&mut self.db.groups, from, to) {
            return false;
        }
        self.mark_dirty();
        self.emit(StoreEvent::GroupsChanged);
        true
    }

    // ---------------- 项目 ----------------

    /// 往分组里追加一个项目，返回容量提示。
    pub fn add_item(&mut self, group_id: &Id, item: Item) -> Option<(Id, CapacityWarning)> {
        let item_id = item.id.clone();
        let group = self.db.group_mut(group_id)?;
        group.items.push(item);
        let group_over = group.over_soft_limit();
        self.mark_dirty();
        self.reindex();
        self.emit(StoreEvent::ItemsChanged(group_id.clone()));
        let warning = if self.db.over_soft_limit() {
            CapacityWarning::TotalSoftLimit
        } else if group_over {
            CapacityWarning::GroupSoftLimit
        } else {
            CapacityWarning::None
        };
        Some((item_id, warning))
    }

    /// 在指定位置插入（外部拖入时按落点插入）。
    pub fn insert_item(&mut self, group_id: &Id, index: usize, item: Item) -> Option<Id> {
        let item_id = item.id.clone();
        let group = self.db.group_mut(group_id)?;
        let index = index.min(group.items.len());
        group.items.insert(index, item);
        self.mark_dirty();
        self.reindex();
        self.emit(StoreEvent::ItemsChanged(group_id.clone()));
        Some(item_id)
    }

    pub fn remove_item(&mut self, item_id: &Id) -> bool {
        let Some((gi, ii)) = self.db.locate_item(item_id) else {
            return false;
        };
        self.db.groups[gi].items.remove(ii);
        let gid = self.db.groups[gi].id.clone();
        self.mark_dirty();
        self.reindex();
        self.emit(StoreEvent::ItemsChanged(gid));
        true
    }

    /// 批量删除（框选后 Delete，PRD §5.1.3c）。
    pub fn remove_items(&mut self, item_ids: &[Id]) -> usize {
        let ids:std::collections::HashSet<_>=item_ids.iter().collect();
        let mut removed=0;
        let mut changed=Vec::new();
        for group in &mut self.db.groups{
            let n=group.items.len();
            group.items.retain(|item|!ids.contains(&item.id));
            if group.items.len()!=n{removed+=n-group.items.len();changed.push(group.id.clone());}
        }
        if removed>0 {
            self.mark_dirty();self.reindex();
            for id in changed{self.emit(StoreEvent::ItemsChanged(id));}
        }
        removed
    }

    pub fn update_item<F>(&mut self, item_id: &Id, edit: F) -> bool
    where
        F: FnOnce(&mut Item),
    {
        let Some((gi, ii)) = self.db.locate_item(item_id) else {
            return false;
        };
        let before = self.db.groups[gi].items[ii].clone();
        edit(&mut self.db.groups[gi].items[ii]);
        if self.db.groups[gi].items[ii] == before {
            return false;
        }
        let gid = self.db.groups[gi].id.clone();
        self.mark_dirty();
        self.reindex();
        self.emit(StoreEvent::ItemsChanged(gid));
        true
    }

    /// 组内拖拽排序。
    pub fn move_item_within_group(&mut self, group_id: &Id, from: usize, to: usize) -> bool {
        let Some(group) = self.db.group_mut(group_id) else {
            return false;
        };
        if !reorder::apply_move(&mut group.items, from, to) {
            return false;
        }
        self.mark_dirty();
        self.emit(StoreEvent::ItemsChanged(group_id.clone()));
        true
    }

    /// 组内批量拖拽排序。
    pub fn move_items_within_group(
        &mut self,
        group_id: &Id,
        selection: &[usize],
        to: usize,
    ) -> bool {
        let Some(group) = self.db.group_mut(group_id) else {
            return false;
        };
        if !reorder::apply_move_many(&mut group.items, selection, to) {
            return false;
        }
        self.mark_dirty();
        self.emit(StoreEvent::ItemsChanged(group_id.clone()));
        true
    }

    /// 移动项目到另一个分组（右键“移动到分组”，PRD §5.1.3d）。
    pub fn move_item_to_group(&mut self, item_id: &Id, target_group: &Id) -> bool {
        let Some((gi, ii)) = self.db.locate_item(item_id) else {
            return false;
        };
        let source_gid = self.db.groups[gi].id.clone();
        if &source_gid == target_group {
            return false;
        }
        if self.db.group_index(target_group).is_none() {
            return false;
        }
        let item = self.db.groups[gi].items.remove(ii);
        self.db.group_mut(target_group).unwrap().items.push(item);
        self.mark_dirty();
        self.reindex();
        self.emit(StoreEvent::ItemsChanged(source_gid));
        self.emit(StoreEvent::ItemsChanged(target_group.clone()));
        true
    }

    /// 批量移动到目标分组（排序态拖到组签，保持传入顺序）。
    pub fn move_items_to_group(&mut self, item_ids: &[Id], target_group: &Id) -> usize {
        if self.db.group_index(target_group).is_none() {
            return 0;
        }
        let ids:std::collections::HashSet<_>=item_ids.iter().collect();
        let mut picked=std::collections::HashMap::new();
        let mut changed=Vec::new();
        for group in &mut self.db.groups{
            if &group.id==target_group || !group.items.iter().any(|i|ids.contains(&i.id)){continue;}
            changed.push(group.id.clone());
            let source=std::mem::take(&mut group.items);
            group.items.reserve(source.len());
            for item in source{
                if ids.contains(&item.id){picked.insert(item.id.clone(),item);}
                else{group.items.push(item);}
            }
        }
        let moved=picked.len();
        if moved>0{
            let target=self.db.group_mut(target_group).unwrap();
            target.items.extend(item_ids.iter().filter_map(|id|picked.remove(id)));
            self.mark_dirty();self.reindex();
            for id in changed{self.emit(StoreEvent::ItemsChanged(id));}
            self.emit(StoreEvent::ItemsChanged(target_group.clone()));
        }
        moved
    }

    /// 记录一次启动（更新使用频率，用于搜索排序）。
    pub fn record_launch(&mut self, item_id: &Id) -> bool {
        let Some((gi, ii)) = self.db.locate_item(item_id) else {
            return false;
        };
        self.db.groups[gi].items[ii].record_launch();
        self.engine.update_usage(&self.db.groups[gi].items[ii]);
        let gid = self.db.groups[gi].id.clone();
        self.mark_dirty();
        self.emit(StoreEvent::ItemsChanged(gid));
        true
    }

    /// 标记断链 / 恢复（PRD §5.2.5）。
    pub fn set_link_state(&mut self, item_id: &Id, state: LinkState) -> bool {
        self.update_item(item_id, |item| item.link_state = state)
    }

    /// 重新定位一个断链项目。
    pub fn relocate_item(&mut self, item_id: &Id, new_target: impl Into<String>) -> bool {
        let target = new_target.into();
        self.update_item(item_id, |item| {
            item.target = target;
            item.raw_target = None;
            item.file_id = None;
            item.link_state = LinkState::Ok;
        })
    }

    // ---------------- 热键 ----------------

    /// 应用内热键冲突检查（PRD §5.5.2：应用内冲突阻止保存）。
    ///
    /// 返回占用该组合的项目 id（若有）。
    pub fn hotkey_conflict(&self, hotkey: Hotkey, exclude: Option<&Id>) -> Option<Id> {
        if self.db.settings.summon.hotkey == hotkey
            || self.db.settings.summon.search_hotkey == Some(hotkey)
        {
            return Some(Id::from_raw("__summon__"));
        }
        self.db
            .all_items()
            .find(|i| i.hotkey == Some(hotkey) && Some(&i.id) != exclude)
            .map(|i| i.id.clone())
    }

    /// 给项目绑定热键。冲突或非法则返回 false。
    pub fn set_item_hotkey(&mut self, item_id: &Id, hotkey: Option<Hotkey>) -> bool {
        if let Some(hk) = hotkey {
            if hk.registration_error().is_some() || self.hotkey_conflict(hk, Some(item_id)).is_some() {
                return false;
            }
        }
        self.update_item(item_id, |item| item.hotkey = hotkey)
    }

    /// 全部已绑定的单项热键（供平台层批量注册）。
    pub fn item_hotkeys(&self) -> Vec<(Id, Hotkey)> {
        self.db
            .all_items()
            .filter_map(|i| i.hotkey.map(|hk| (i.id.clone(), hk)))
            .collect()
    }

    /// 一键清除全部单项热键（PRD §5.5.3）。
    pub fn clear_all_item_hotkeys(&mut self) -> usize {
        let ids: Vec<Id> = self
            .db
            .all_items()
            .filter(|i| i.hotkey.is_some())
            .map(|i| i.id.clone())
            .collect();
        let count = ids.len();
        for id in ids {
            self.update_item(&id, |item| item.hotkey = None);
        }
        count
    }

    // ---------------- 设置 ----------------

    pub fn update_settings<F>(&mut self, edit: F) -> bool
    where
        F: FnOnce(&mut Settings),
    {
        let before = self.db.settings.clone();
        edit(&mut self.db.settings);
        if self.db.settings == before {
            return false;
        }
        // 搜索相关设置变了要重建索引
        if self.db.settings.search != before.search {
            self.reindex();
        }
        self.mark_dirty();
        self.emit(StoreEvent::SettingsChanged);
        true
    }

    // ---------------- 搜索 ----------------

    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        self.engine.search(query, limit)
    }

    /// 把外部扫描到的已安装应用并入索引（PRD §5.4.3）。
    pub fn index_installed_apps(&mut self, apps: &[(String, String, ItemKind)]) {
        self.installed = apps.to_vec();
        self.reindex();
    }

    pub fn insert_batch(&mut self, group_id: &Id, at: Option<usize>, items: Vec<Item>) -> usize {
        let n=items.len();
        let Some(group)=self.db.group_mut(group_id) else {return 0};
        let at=at.unwrap_or(group.items.len()).min(group.items.len());
        if n != 0 {
            group.items.splice(at..at,items);
            self.mark_dirty();
            self.reindex();
            self.emit(StoreEvent::ItemsChanged(group_id.clone()));
        }
        n
    }

    // ---------------- 持久化 ----------------

    /// 若防抖窗口已到则落盘。返回是否真的写了。
    pub fn flush_if_needed(&mut self, now: Instant) -> bool {
        if !self.debouncer.should_flush(now) {
            return false;
        }
        self.save_now()
    }

    /// 立即落盘（退出前 / 设置页“保存”）。
    pub fn save_now(&mut self) -> bool {
        let Some(repo) = self.repo.clone() else {
            self.debouncer.clear();
            return false;
        };
        match repo.save(&mut self.db) {
            Ok(()) => {
                self.debouncer.clear();
                self.emit(StoreEvent::Saved);
                true
            }
            Err(err) => {
                tracing::error!(error = %err, "保存 data.json 失败");
                self.emit(StoreEvent::SaveFailed(err.to_string()));
                false
            }
        }
    }

    /// 用快照/导入结果整体替换数据。
    pub fn replace_database(&mut self, mut db: Database) {
        db.migrate();
        self.db = db;
        self.reindex();
        self.mark_dirty();
        self.emit(StoreEvent::GroupsChanged);
        self.emit(StoreEvent::SelectionChanged);
        self.emit(StoreEvent::SettingsChanged);
    }

    pub fn database_mut_for_import(&mut self) -> &mut Database {
        self.mark_dirty();
        &mut self.db
    }

    /// 数据目录布局（无持久化仓库时为 None）。
    pub fn paths(&self) -> Option<&crate::persist::DataPaths> {
        self.repo.as_ref().map(|r| &r.paths)
    }

    /// 导出到指定路径（PRD §5.8.3）。
    pub fn export_to(&self, target: &std::path::Path) -> anyhow::Result<()> {
        let repo = self
            .repo
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("当前未绑定数据仓库，无法导出"))?;
        repo.export(&self.db, target)
    }

    /// 从 JSON 文本导入（合并或覆盖，PRD §5.8.3）。
    pub fn import_from_text(
        &mut self,
        text: &str,
        mode: crate::persist::ImportMode,
    ) -> anyhow::Result<crate::persist::ImportReport> {
        // 导出信封带 `exportedAt`，serde 默认忽略未知字段，可直接当 Database 解析
        let mut db = self.db.clone();
        let report = crate::persist::import_from_str(&mut db, text, mode)?;
        self.replace_database(db);
        Ok(report)
    }

    /// 列出快照（最新在前，PRD §5.8.2）。
    pub fn list_snapshots(&self) -> Vec<crate::persist::Snapshot> {
        self.repo
            .as_ref()
            .and_then(|r| crate::persist::snapshot::list(&r.paths.snapshots_dir).ok())
            .unwrap_or_default()
    }

    /// 从某份快照恢复（恢复前强制保存当前为今日快照，PRD §5.8.2）。
    pub fn restore_snapshot(&mut self, path: &std::path::Path) -> anyhow::Result<()> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("读取快照失败：{e}"))?;
        let mut incoming: Database = serde_json::from_str(&text)
            .map_err(|e| anyhow::anyhow!("解析快照失败：{e}"))?;
        incoming.migrate();

        if let Some(repo) = self.repo.clone() {
            // 恢复前自保：把当前内存态强制写成今日快照
            let body = serde_json::to_vec_pretty(&self.db)?;
            if let Err(err) =
                crate::persist::snapshot::snapshot_force(&repo.paths.snapshots_dir, &body)
            {
                tracing::warn!(error = %err, "恢复前自保快照失败，继续恢复");
            }
        }

        self.replace_database(incoming);
        self.save_now();
        Ok(())
    }

    /// 按 id 查找项目（UI 编辑器用）。
    pub fn find_item(&self, id: &Id) -> Option<&Item> {
        self.db.find_item(id)
    }

    /// 首次运行时批量导入系统操作项目（PRD §5.6）。
    pub fn add_system_action_items(&mut self, group_id: &Id, actions: &[SystemAction]) -> usize {
        let mut added = 0;
        for action in actions {
            if self
                .add_item(group_id, Item::new_system_action(*action))
                .is_some()
            {
                added += 1;
            }
        }
        added
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemKind, ThemeId};

    fn store() -> AppStore {
        AppStore::new(Database::first_run())
    }

    fn add(store: &mut AppStore, name: &str) -> Id {
        let gid = store.selected_group_id().unwrap();
        store
            .add_item(&gid, Item::new(name, ItemKind::App, format!(r"C:\{name}.exe")))
            .unwrap()
            .0
    }

    #[test]
    fn new_store_starts_clean_with_default_group() {
        let mut s = store();
        assert_eq!(s.groups().len(), 1);
        assert_eq!(s.selected_group().unwrap().name, "常用");
        assert!(!s.is_dirty());
        assert!(s.drain_events().is_empty());
    }

    #[test]
    fn adding_item_marks_dirty_and_reindexes() {
        let mut s = store();
        let gid = s.selected_group_id().unwrap();
        let (_, warn) = s
            .add_item(&gid, Item::new("微信", ItemKind::App, r"C:\WeChat.exe"))
            .unwrap();
        assert_eq!(warn, CapacityWarning::None);
        assert!(s.is_dirty());
        assert_eq!(s.drain_events(), vec![StoreEvent::ItemsChanged(gid)]);
        assert_eq!(s.search("wx", 10).len(), 1);
    }

    #[test]
    fn group_soft_limit_warning_at_201() {
        let mut s = store();
        let gid = s.selected_group_id().unwrap();
        for i in 0..crate::model::SOFT_LIMIT_PER_GROUP {
            s.add_item(&gid, Item::new(format!("i{i}"), ItemKind::File, "x"));
        }
        let (_, warn) = s
            .add_item(&gid, Item::new("超了", ItemKind::File, "x"))
            .unwrap();
        assert_eq!(warn, CapacityWarning::GroupSoftLimit);
    }

    #[test]
    fn cannot_remove_last_group() {
        let mut s = store();
        let gid = s.selected_group_id().unwrap();
        assert!(!s.remove_group(&gid));
        assert_eq!(s.groups().len(), 1);
    }

    #[test]
    fn removing_selected_group_reselects_neighbour() {
        let mut s = store();
        let g1 = s.selected_group_id().unwrap();
        let g2 = s.add_group("第二组");
        let g3 = s.add_group("第三组");
        assert_eq!(s.selected_group_id(), Some(g3.clone()));
        assert!(s.remove_group(&g3));
        assert_eq!(s.selected_group_id(), Some(g2.clone()));
        assert!(s.remove_group(&g1));
        assert_eq!(s.selected_group_id(), Some(g2));
    }

    #[test]
    fn relative_group_selection_wraps_around() {
        let mut s = store();
        let g1 = s.selected_group_id().unwrap();
        let g2 = s.add_group("B");
        let g3 = s.add_group("C");
        s.select_group(&g1);
        assert!(s.select_relative_group(1));
        assert_eq!(s.selected_group_id(), Some(g2));
        assert!(s.select_relative_group(-1));
        assert_eq!(s.selected_group_id(), Some(g1.clone()));
        assert!(s.select_relative_group(-1));
        assert_eq!(s.selected_group_id(), Some(g3), "应回绕到最后一组");
    }

    #[test]
    fn move_item_between_groups() {
        let mut s = store();
        let g1 = s.selected_group_id().unwrap();
        let item = add(&mut s, "记事本");
        let g2 = s.add_group("工具");
        assert!(s.move_item_to_group(&item, &g2));
        assert_eq!(s.database().group(&g1).unwrap().items.len(), 0);
        assert_eq!(s.database().group(&g2).unwrap().items.len(), 1);
        assert!(!s.move_item_to_group(&item, &g2), "已在目标组，无需移动");
    }

    #[test]
    fn batch_move_items_to_group_keeps_order() {
        let mut s = store();
        let g1 = s.selected_group_id().unwrap();
        let a = add(&mut s, "A");
        let b = add(&mut s, "B");
        let c = add(&mut s, "C");
        let g2 = s.add_group("dev");
        assert_eq!(s.move_items_to_group(&[a.clone(), c.clone()], &g2), 2);
        assert_eq!(s.database().group(&g1).unwrap().items.len(), 1);
        assert_eq!(s.database().group(&g1).unwrap().items[0].id, b);
        let names: Vec<&str> = s
            .database()
            .group(&g2)
            .unwrap()
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, vec!["A", "C"]);
        assert_eq!(s.move_items_to_group(&[a], &g2), 0, "已在目标组");
    }

    #[test]
    fn reorder_within_group_persists_order() {
        let mut s = store();
        let gid = s.selected_group_id().unwrap();
        add(&mut s, "A");
        add(&mut s, "B");
        add(&mut s, "C");
        assert!(s.move_item_within_group(&gid, 0, 3));
        let names: Vec<&str> = s
            .database()
            .group(&gid)
            .unwrap()
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, vec!["B", "C", "A"]);
    }

    #[test]
    fn batch_reorder_within_group() {
        let mut s = store();
        let gid = s.selected_group_id().unwrap();
        for n in ["A", "B", "C", "D"] {
            add(&mut s, n);
        }
        assert!(s.move_items_within_group(&gid, &[0, 1], 4));
        let names: Vec<&str> = s
            .database()
            .group(&gid)
            .unwrap()
            .items
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, vec!["C", "D", "A", "B"]);
    }

    #[test]
    fn hotkey_conflict_blocks_duplicate_binding() {
        let mut s = store();
        let a = add(&mut s, "微信");
        let b = add(&mut s, "QQ");
        let hk = Hotkey::parse("Alt+1").unwrap();
        assert!(s.set_item_hotkey(&a, Some(hk)));
        assert!(!s.set_item_hotkey(&b, Some(hk)), "应用内冲突必须阻止保存");
        assert_eq!(s.hotkey_conflict(hk, None), Some(a.clone()));
        assert_eq!(s.hotkey_conflict(hk, Some(&a)), None);
        // 与呼出键冲突
        assert!(!s.set_item_hotkey(&b, Some(Hotkey::default_summon())));
        // 非法组合（无修饰键）
        assert!(!s.set_item_hotkey(&b, Some(Hotkey::new(0, crate::model::hotkey::vk::KEY_A))));
    }

    #[test]
    fn item_hotkeys_listing_and_clearing() {
        let mut s = store();
        let a = add(&mut s, "A");
        let b = add(&mut s, "B");
        s.set_item_hotkey(&a, Some(Hotkey::parse("Alt+1").unwrap()));
        s.set_item_hotkey(&b, Some(Hotkey::parse("Alt+2").unwrap()));
        assert_eq!(s.item_hotkeys().len(), 2);
        assert_eq!(s.clear_all_item_hotkeys(), 2);
        assert!(s.item_hotkeys().is_empty());
    }

    #[test]
    fn record_launch_affects_search_ranking() {
        let mut s = store();
        let a = add(&mut s, "Notepad");
        let _b = add(&mut s, "Notepad2");
        for _ in 0..10 {
            s.record_launch(&a);
        }
        let hits = s.search("notepad", 10);
        assert_eq!(hits[0].item_id, a);
    }

    #[test]
    fn relocate_clears_broken_flag() {
        let mut s = store();
        let id = add(&mut s, "报告");
        assert!(s.set_link_state(&id, LinkState::Broken));
        assert!(s.database().find_item(&id).unwrap().is_broken());
        assert!(s.relocate_item(&id, r"D:\新位置\报告.docx"));
        let item = s.database().find_item(&id).unwrap();
        assert_eq!(item.link_state, LinkState::Ok);
        assert_eq!(item.target, r"D:\新位置\报告.docx");
    }

    #[test]
    fn settings_update_emits_event_and_reindexes_when_needed() {
        let mut s = store();
        add(&mut s, "微信");
        assert!(s.update_settings(|st| st.appearance.theme = ThemeId::Glass));
        assert!(s.drain_events().contains(&StoreEvent::SettingsChanged));
        assert!(!s.update_settings(|st| st.appearance.theme = ThemeId::Glass), "无变化");

        assert!(s.update_settings(|st| st.search.pinyin_enabled = false));
        assert!(s.search("wx", 10).is_empty(), "关闭拼音后索引应重建");
    }

    #[test]
    fn save_and_reload_round_trip_through_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = crate::persist::DataPaths::with_root(tmp.path().join("Rolan"));
        paths.ensure_dirs().unwrap();
        let repo = Repository::new(paths.clone());

        let (mut s, source, warnings) = AppStore::load(repo.clone());
        assert_eq!(source, crate::persist::LoadSource::FirstRun);
        assert!(warnings.is_empty());
        let gid = s.selected_group_id().unwrap();
        s.add_item(&gid, Item::new("微信", ItemKind::App, r"C:\WeChat.exe"));
        s.update_settings(|st| st.appearance.theme = ThemeId::Indigo);
        assert!(s.save_now());
        assert!(!s.is_dirty());

        let (s2, source2, _) = AppStore::load(repo);
        assert_eq!(source2, crate::persist::LoadSource::DataFile);
        assert_eq!(s2.database().total_items(), 1);
        assert_eq!(s2.settings().appearance.theme, ThemeId::Indigo);
        assert_eq!(s2.search("wx", 5).len(), 1);
    }

    #[test]
    fn flush_respects_debounce_window() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = crate::persist::DataPaths::with_root(tmp.path().join("Rolan"));
        paths.ensure_dirs().unwrap();
        let (mut s, _, _) = AppStore::load(Repository::new(paths.clone()));
        let gid = s.selected_group_id().unwrap();
        s.add_item(&gid, Item::new("A", ItemKind::File, "a"));
        assert!(s.is_dirty());
        assert!(!s.flush_if_needed(Instant::now()), "刚变更不该立即写");
        assert!(!paths.data_file.exists());
        assert!(s.flush_if_needed(Instant::now() + std::time::Duration::from_secs(2)));
        assert!(paths.data_file.exists());
        assert!(!s.is_dirty());
    }

    #[test]
    fn system_action_items_can_be_bulk_added() {
        let mut s = store();
        let gid = s.selected_group_id().unwrap();
        let n = s.add_system_action_items(
            &gid,
            &[SystemAction::LockScreen, SystemAction::Sleep, SystemAction::ScreenClip],
        );
        assert_eq!(n, 3);
        let items = &s.database().group(&gid).unwrap().items;
        assert_eq!(items[0].kind, ItemKind::SystemAction);
        assert_eq!(items[0].system_action, Some(SystemAction::LockScreen));
        assert_eq!(items[0].name, "锁定屏幕");
    }

    #[test]
    fn installed_apps_are_only_indexed_when_enabled() {
        let mut s = store();
        s.update_settings(|st| st.search.search_installed_apps = false);
        s.index_installed_apps(&[("画图".into(), r"C:\mspaint.exe".into(), ItemKind::App)]);
        assert!(s.search("画图", 5).is_empty());

        s.update_settings(|st| st.search.search_installed_apps = true);
        s.index_installed_apps(&[("画图".into(), r"C:\mspaint.exe".into(), ItemKind::App)]);
        assert_eq!(s.search("画图", 5).len(), 1);
        assert_eq!(s.search("ht", 5).len(), 1, "拼音首字母也要能命中已安装应用");
    }

    #[test]
    fn export_import_and_snapshot_restore_through_store() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = crate::persist::DataPaths::with_root(tmp.path().join("Rolan"));
        paths.ensure_dirs().unwrap();
        let repo = crate::persist::Repository::new(paths.clone());
        let (mut s, _, _) = AppStore::load(repo);
        let gid = s.selected_group_id().unwrap();
        s.add_item(&gid, Item::new("微信", ItemKind::App, r"C:\WeChat\WeChat.exe"));
        s.save_now();

        let export_path = tmp.path().join("out.json");
        s.export_to(&export_path).unwrap();
        assert!(export_path.exists());

        // 覆盖导入空库再恢复
        s.replace_database(Database::first_run());
        assert_eq!(s.database().total_items(), 0);
        let text = std::fs::read_to_string(&export_path).unwrap();
        let report = s
            .import_from_text(&text, crate::persist::ImportMode::Overwrite)
            .unwrap();
        assert!(report.items_added >= 1);

        // 造一份快照再恢复
        s.save_now();
        let snaps = s.list_snapshots();
        // 可能还没有今日快照（首次 save 时若 data 不存在不会快照）；强制写一份
        if snaps.is_empty() {
            let body = serde_json::to_vec_pretty(s.database()).unwrap();
            crate::persist::snapshot::snapshot_force(&paths.snapshots_dir, &body).unwrap();
        }
        let snaps = s.list_snapshots();
        assert!(!snaps.is_empty());
        let snap_path = snaps[0].path.clone();
        s.replace_database(Database::first_run());
        s.restore_snapshot(&snap_path).unwrap();
        assert!(s.database().total_items() >= 1);
    }

    #[test]
    fn replace_database_swaps_everything() {
        let mut s = store();
        add(&mut s, "旧的");
        let mut fresh = Database::first_run();
        let gid = fresh.groups[0].id.clone();
        fresh
            .group_mut(&gid)
            .unwrap()
            .items
            .push(Item::new("新的", ItemKind::File, "n"));
        s.replace_database(fresh);
        assert_eq!(s.database().total_items(), 1);
        assert_eq!(s.search("新的", 5).len(), 1);
        assert!(s.search("旧的", 5).is_empty());
    }

    #[test]
    fn update_item_no_op_returns_false() {
        let mut s = store();
        let id = add(&mut s, "A");
        assert!(!s.update_item(&id, |_| {}));
        assert!(s.update_item(&id, |i| i.name = "B".into()));
        assert_eq!(s.database().find_item(&id).unwrap().name, "B");
    }
}
