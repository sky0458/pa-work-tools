// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 搜索引擎（PRD §5.4）。
//!
//! - 名称模糊匹配 + 拼音全拼 / 首字母（任一变体命中即算命中）
//! - 结果按“使用频率 + 最近使用”加权
//! - `>` 前缀进入命令模式（PRD §5.4.4）
//! - 可选把“已安装应用”并入结果（PRD §5.4.3）

use std::collections::HashSet;

use crate::model::{Id, Item, ItemKind, Usage};
use crate::search::pinyin_index::PinyinIndex;

/// 查询模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryMode {
    /// 空查询：面板展示当前分组
    Empty,
    /// 普通文本搜索
    Text(String),
    /// `>` 命令模式，内容为去掉 `>` 并 trim 后的命令行
    Command(String),
}

impl QueryMode {
    /// 解析输入框内容。
    pub fn parse(raw: &str) -> QueryMode {
        if let Some(rest) = raw.strip_prefix('>') {
            return QueryMode::Command(rest.trim().to_string());
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            QueryMode::Empty
        } else {
            QueryMode::Text(trimmed.to_string())
        }
    }
}

/// 命中来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitSource {
    /// 面板内已添加的项目
    Panel,
    /// 系统已安装应用（开始菜单 + AppsFolder），未添加到面板
    InstalledApp,
}

/// 命中方式，用于排序与调试。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchKind {
    /// 名称完全相等
    NameExact,
    /// 名称前缀
    NamePrefix,
    /// 名称子串
    NameSubstring,
    /// 首字母前缀（wx → 微信）
    InitialsPrefix,
    /// 全拼前缀（yinyue → 音乐）
    FullPinyinPrefix,
    /// 首字母子串
    InitialsSubstring,
    /// 全拼子串
    FullPinyinSubstring,
    /// 目标路径 / URL 子串
    TargetSubstring,
}

impl MatchKind {
    fn base_score(self) -> i64 {
        match self {
            MatchKind::NameExact => 1000,
            MatchKind::NamePrefix => 900,
            MatchKind::NameSubstring => 700,
            MatchKind::InitialsPrefix => 640,
            MatchKind::FullPinyinPrefix => 620,
            MatchKind::InitialsSubstring => 420,
            MatchKind::FullPinyinSubstring => 400,
            MatchKind::TargetSubstring => 200,
        }
    }
}

/// 一条搜索结果。
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub item_id: Id,
    /// 面板项目所属分组；已安装应用为 None
    pub group_id: Option<Id>,
    pub name: String,
    pub subtitle: String,
    pub kind: ItemKind,
    pub source: HitSource,
    pub match_kind: MatchKind,
    pub score: i64,
}

/// 索引中的一条记录。
#[derive(Debug, Clone)]
struct Entry {
    item_id: Id,
    group_id: Option<Id>,
    name: String,
    lowered_target: String,
    subtitle: String,
    kind: ItemKind,
    source: HitSource,
    index: PinyinIndex,
    usage: Usage,
}

/// 搜索引擎。索引在数据变更时重建（1000 项规模下重建 < 数十毫秒）。
#[derive(Debug, Clone)]
pub struct SearchEngine {
    entries: Vec<Entry>,
    pinyin_enabled: bool,
    max_variants: usize,
    /// 当前已收录的面板项目名（小写），用于已安装应用去重
    panel_names: HashSet<(String,String)>,
}

impl Default for SearchEngine {
    fn default() -> Self {
        SearchEngine {
            entries: Vec::new(),
            pinyin_enabled: true,
            max_variants: crate::search::pinyin_index::DEFAULT_MAX_VARIANTS,
            panel_names: HashSet::new(),
        }
    }
}

impl SearchEngine {
    pub fn new(pinyin_enabled: bool, max_variants: usize) -> Self {
        SearchEngine {
            pinyin_enabled,
            max_variants,
            ..Default::default()
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.panel_names.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 收录一个面板项目。
    pub fn index_item(&mut self, group_id: &Id, item: &Item) {
        if item.launch.is_default(){self.panel_names.insert((item.name.to_lowercase(),item.target.to_lowercase()));}
        self.entries.push(Entry {
            item_id: item.id.clone(),
            group_id: Some(group_id.clone()),
            name: item.name.clone(),
            lowered_target: item.target.to_lowercase(),
            subtitle: item.subtitle().to_string(),
            kind: item.kind,
            source: HitSource::Panel,
            index: self.build_index(&item.name),
            usage: item.usage.clone(),
        });
    }

    /// 收录一个未添加的已安装应用（PRD §5.4.3，仅索引应用名）。
    pub fn index_installed_app(&mut self, id: Id, name: &str, target: &str, kind: ItemKind) {
        if self.panel_names.contains(&(name.to_lowercase(),target.to_lowercase())) {
            return; // 与面板项目去重
        }
        self.entries.push(Entry {
            item_id: id,
            group_id: None,
            name: name.to_string(),
            lowered_target: String::new(),
            subtitle: target.to_string(),
            kind,
            source: HitSource::InstalledApp,
            index: self.build_index(name),
            usage: Usage::default(),
        });
    }

    /// 用数据库全量重建索引。
    pub fn rebuild(&mut self, db: &crate::model::Database) {
        self.clear();
        self.pinyin_enabled = db.settings.search.pinyin_enabled;
        self.max_variants = db.settings.search.max_pinyin_variants.max(1);
        for group in &db.groups {
            for item in &group.items {
                self.index_item(&group.id, item);
            }
        }
    }

    fn build_index(&self, name: &str) -> PinyinIndex {
        if self.pinyin_enabled {
            PinyinIndex::build_with_limit(name, self.max_variants)
        } else {
            PinyinIndex {
                lowered: name.to_lowercase(),
                ..PinyinIndex::default()
            }
        }
    }

    /// 执行搜索。`limit` 为 0 表示不限。
    pub fn search(&self, raw_query: &str, limit: usize) -> Vec<SearchHit> {
        let query = match QueryMode::parse(raw_query) {
            QueryMode::Empty | QueryMode::Command(_) => return Vec::new(),
            QueryMode::Text(q) => q.to_lowercase(),
        };
        // Rank references, not cloned strings. In a broad 2,000-item prefix
        // search only the visible result cap should allocate names/subtitles.
        let ascii=query.bytes().all(|c|c.is_ascii_alphanumeric());
        let now=crate::now_unix();
        let mut ranks=Vec::with_capacity(self.entries.len().min(2048));
        for (index,entry) in self.entries.iter().enumerate() {
            if let Some(kind)=match_entry(entry,&query,ascii){
                let mut score=kind.base_score()+usage_bonus(&entry.usage,now);
                if entry.source==HitSource::InstalledApp {score-=150;}
                score-=entry.name.chars().take(40).count() as i64/2;
                ranks.push((index,score,kind));
            }
        }
        type Rank=(usize,i64,MatchKind);
        let by_rank=|a:&Rank,b:&Rank|{
            b.1.cmp(&a.1).then_with(||a.2.cmp(&b.2))
                .then_with(||self.entries[a.0].name.cmp(&self.entries[b.0].name))
                .then_with(||a.0.cmp(&b.0))
        };
        if limit>0 && ranks.len()>limit{
            ranks.select_nth_unstable_by(limit,by_rank);
            ranks.truncate(limit);
        }
        ranks.sort_unstable_by(by_rank);
        ranks.into_iter().map(|(index,score,match_kind)|{
            let entry=&self.entries[index];
            SearchHit{item_id:entry.item_id.clone(),group_id:entry.group_id.clone(),
                name:entry.name.clone(),subtitle:entry.subtitle.clone(),kind:entry.kind,
                source:entry.source,match_kind,score}
        }).collect()
    }

    pub(crate) fn update_usage(&mut self,item:&Item){
        if let Some(entry)=self.entries.iter_mut().find(|e|e.source==HitSource::Panel && e.item_id==item.id){
            entry.usage=item.usage.clone();
        }
    }
}

fn match_entry(entry: &Entry, query: &str, ascii:bool) -> Option<MatchKind> {
    let name = &entry.index.lowered;
    if name == query {
        return Some(MatchKind::NameExact);
    }
    if name.starts_with(query) {
        return Some(MatchKind::NamePrefix);
    }
    if name.contains(query) {
        return Some(MatchKind::NameSubstring);
    }
    // 拼音只在查询是纯 ASCII 字母数字时才有意义
    if ascii {
        if entry.index.initials.iter().any(|s| s.starts_with(query)) {
            return Some(MatchKind::InitialsPrefix);
        }
        if entry.index.fulls.iter().any(|s| s.starts_with(query)) {
            return Some(MatchKind::FullPinyinPrefix);
        }
        if entry.index.initials.iter().any(|s| s.contains(query)) {
            return Some(MatchKind::InitialsSubstring);
        }
        if entry.index.fulls.iter().any(|s| s.contains(query)) {
            return Some(MatchKind::FullPinyinSubstring);
        }
    }
    if !entry.lowered_target.is_empty() && entry.lowered_target.contains(query) {
        return Some(MatchKind::TargetSubstring);
    }
    None
}

/// “使用频率 + 最近使用”加权（PRD §5.4.2）。
fn usage_bonus(usage: &Usage,now:i64) -> i64 {
    let freq = (usage.launch_count.min(50) as i64) * 4;
    let recency = match usage.last_launched_at {
        None => 0,
        Some(ts) => {
            let age = now.saturating_sub(ts).max(0);
            match age {
                0..=3_600 => 120,          // 1 小时内
                3_601..=86_400 => 80,      // 1 天内
                86_401..=604_800 => 40,    // 7 天内
                604_801..=2_592_000 => 15, // 30 天内
                _ => 0,
            }
        }
    };
    freq + recency
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Database, Group, Item, ItemKind};

    fn engine_with(names: &[(&str, ItemKind, &str)]) -> (SearchEngine, Vec<Id>) {
        let mut db = Database::first_run();
        let gid = db.groups[0].id.clone();
        let mut ids = Vec::new();
        for (name, kind, target) in names {
            let item = Item::new(*name, *kind, *target);
            ids.push(item.id.clone());
            db.group_mut(&gid).unwrap().items.push(item);
        }
        let mut engine = SearchEngine::default();
        engine.rebuild(&db);
        (engine, ids)
    }

    #[test]
    fn ranked_search_2000_items_keeps_stable_order_and_latency(){
        let mut engine=SearchEngine::default();
        let names=["音乐","重庆","Visual Studio Code","QQ"];
        for index in 0..2000 {
            let name=names[index%names.len()];
            let mut item=Item::new(name,ItemKind::App,format!(r"C:\Samples\{index}.exe"));
            item.id=Id::from_raw(format!("synthetic-{index}"));
            engine.index_item(&Id::from_raw(format!("g-{}",index%7)),&item);
        }
        let queries=["yinyue","chongqing","vsc","qq"];
        let mut timings=Vec::new();
        for _ in 0..15{
            for q in queries{
                let start=std::time::Instant::now();
                let hits=engine.search(q,60);
                timings.push(start.elapsed().as_micros());
                assert_eq!(hits.len(),60);
                let full=engine.search(q,0);
                assert_eq!(hits.as_slice(),&full[..60],"top-k must equal stable full search");
            }
        }
        timings.sort_unstable();
        let p95=timings[(timings.len()*95).div_ceil(100)-1];
        println!("rolan_index_search items=2000 samples={} p50_us={} p95_us={} max_us={} (index only, not presentation)",timings.len(),timings[timings.len()/2],p95,timings.last().unwrap());
        if !cfg!(debug_assertions){assert!(p95<=50_000,"index alone exceeded 50ms");}
    }
    #[test]
    fn query_mode_parsing() {
        assert_eq!(QueryMode::parse(""), QueryMode::Empty);
        assert_eq!(QueryMode::parse("   "), QueryMode::Empty);
        assert_eq!(QueryMode::parse("wx"), QueryMode::Text("wx".into()));
        assert_eq!(
            QueryMode::parse(">ipconfig /all"),
            QueryMode::Command("ipconfig /all".into())
        );
        assert_eq!(QueryMode::parse(">"), QueryMode::Command(String::new()));
    }

    #[test]
    fn wx_finds_wechat() {
        // PRD S4
        let (engine, _) = engine_with(&[
            ("微信", ItemKind::App, r"C:\WeChat\WeChat.exe"),
            ("网易云音乐", ItemKind::App, r"C:\Netease\cloudmusic.exe"),
        ]);
        let hits = engine.search("wx", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "微信");
        assert_eq!(hits[0].match_kind, MatchKind::InitialsPrefix);
    }

    #[test]
    fn vsc_finds_visual_studio_code() {
        // PRD S4
        let (engine, _) = engine_with(&[
            ("Visual Studio Code", ItemKind::App, r"C:\Code\Code.exe"),
            ("Visual Studio", ItemKind::App, r"C:\VS\devenv.exe"),
        ]);
        let hits = engine.search("vsc", 10);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].name, "Visual Studio Code");
    }

    #[test]
    fn full_pinyin_and_heteronym_hit() {
        let (engine, _) = engine_with(&[
            ("音乐", ItemKind::Folder, r"D:\Music"),
            ("重庆行程", ItemKind::File, r"D:\doc.txt"),
        ]);
        assert_eq!(engine.search("yinyue", 10)[0].name, "音乐");
        assert_eq!(engine.search("chongqing", 10)[0].name, "重庆行程");
    }

    #[test]
    fn command_mode_returns_no_item_hits() {
        let (engine, _) = engine_with(&[("微信", ItemKind::App, "x")]);
        assert!(engine.search(">ipconfig", 10).is_empty());
    }

    #[test]
    fn usage_weight_ranks_frequent_items_first() {
        let mut db = Database::first_run();
        let gid = db.groups[0].id.clone();
        let mut a = Item::new("Notepad", ItemKind::App, r"C:\notepad.exe");
        let mut b = Item::new("Notepad++", ItemKind::App, r"C:\npp.exe");
        for _ in 0..20 {
            b.record_launch();
        }
        a.usage.launch_count = 0;
        let b_id = b.id.clone();
        db.group_mut(&gid).unwrap().items.push(a);
        db.group_mut(&gid).unwrap().items.push(b);

        let mut engine = SearchEngine::default();
        engine.rebuild(&db);
        let hits = engine.search("notepad", 10);
        assert_eq!(hits[0].item_id, b_id, "高频项应排前：{hits:?}");
    }

    #[test]
    fn installed_apps_rank_below_panel_items_and_dedup() {
        let (mut engine, _) = engine_with(&[("微信", ItemKind::App, r"C:\WeChat\WeChat.exe")]);
        // 同名、同路径、无参数才是重复应用
        engine.index_installed_app(Id::new(), "微信", r"C:\WeChat\WeChat.exe", ItemKind::App);
        engine.index_installed_app(Id::new(), "微信开发者工具", r"C:\devtools.exe", ItemKind::App);
        let hits = engine.search("wx", 10);
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0].name, "微信");
        assert_eq!(hits[0].source, HitSource::Panel);
        assert_eq!(hits[1].source, HitSource::InstalledApp);
    }

    #[test]
    fn target_path_substring_is_lowest_priority() {
        let (engine, _) = engine_with(&[("报告", ItemKind::File, r"D:\project-alpha\report.docx")]);
        let hits = engine.search("alpha", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].match_kind, MatchKind::TargetSubstring);
    }

    #[test]
    fn disabling_pinyin_drops_pinyin_hits() {
        let mut db = Database::first_run();
        db.settings.search.pinyin_enabled = false;
        let gid = db.groups[0].id.clone();
        db.group_mut(&gid)
            .unwrap()
            .items
            .push(Item::new("微信", ItemKind::App, "x"));
        let mut engine = SearchEngine::default();
        engine.rebuild(&db);
        assert!(engine.search("wx", 10).is_empty());
        assert_eq!(engine.search("微信", 10).len(), 1);
    }

    #[test]
    fn limit_truncates_results() {
        let names: Vec<(&str, ItemKind, &str)> = vec![
            ("Test A", ItemKind::File, "a"),
            ("Test B", ItemKind::File, "b"),
            ("Test C", ItemKind::File, "c"),
        ];
        let (engine, _) = engine_with(&names);
        assert_eq!(engine.search("test", 2).len(), 2);
        assert_eq!(engine.search("test", 0).len(), 3);
    }

    #[test]
    fn empty_query_returns_nothing() {
        let (engine, _) = engine_with(&[("微信", ItemKind::App, "x")]);
        assert!(engine.search("", 10).is_empty());
        assert!(engine.search("   ", 10).is_empty());
    }

    #[test]
    fn rebuild_from_multiple_groups_keeps_group_id() {
        let mut db = Database::first_run();
        let g1 = db.groups[0].id.clone();
        db.group_mut(&g1)
            .unwrap()
            .items
            .push(Item::new("甲", ItemKind::File, "a"));
        let mut g2 = Group::new("第二组");
        let g2id = g2.id.clone();
        g2.items.push(Item::new("乙", ItemKind::File, "b"));
        db.groups.push(g2);

        let mut engine = SearchEngine::default();
        engine.rebuild(&db);
        assert_eq!(engine.len(), 2);
        let hit = &engine.search("yi", 10)[0];
        assert_eq!(hit.group_id.as_ref(), Some(&g2id));
    }
}
