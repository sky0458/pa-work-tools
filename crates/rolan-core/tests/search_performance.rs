//! PRD §1.4 / §5.4 验收：**1000 项目规模键入到出结果 ≤ 50ms**。
//!
//! 说明：这是算法层的验收（索引已建好，只测一次查询）。
//! Debug 构建下 Rust 的迭代器与字符串操作会慢好几倍，因此这里给出两档门槛：
//! - release：严格按 PRD 的 50ms；
//! - debug：放宽到 250ms，只用来防止量级性回退。
//!
//! 用 `cargo test --release --test search_performance` 跑严格档。

use std::time::Instant;

use rolan_core::model::{Database, Item, ItemKind};
use rolan_core::search::SearchEngine;

/// PRD §1.4 的硬指标（微秒）。
const BUDGET_RELEASE_US: u128 = 50_000;
/// Debug 构建的放宽门槛（微秒）。
const BUDGET_DEBUG_US: u128 = 250_000;

fn budget_us() -> u128 {
    if cfg!(debug_assertions) {
        BUDGET_DEBUG_US
    } else {
        BUDGET_RELEASE_US
    }
}

/// 造 1000 个项目，混合中文（含多音字）、英文、路径，贴近真实使用。
fn build_database(count: usize) -> Database {
    let chinese = [
        "微信", "音乐", "重庆地图", "网易云音乐", "腾讯会议", "钉钉", "支付宝", "银行助手",
        "长城资料", "会计报表", "行程安排", "文档中心", "图片管理", "视频剪辑", "系统设置",
    ];
    let english = [
        "Visual Studio Code",
        "Windows Terminal",
        "Notepad++",
        "Google Chrome",
        "Microsoft Edge",
        "IntelliJ IDEA",
        "Docker Desktop",
        "PowerToys",
        "Everything",
        "QQ",
    ];

    let mut db = Database::first_run();
    let group_ids: Vec<_> = {
        let mut ids = vec![db.groups[0].id.clone()];
        for n in 1..8 {
            let group = rolan_core::model::Group::new(format!("分组{n}"));
            ids.push(group.id.clone());
            db.groups.push(group);
        }
        ids
    };

    for i in 0..count {
        let name = if i % 2 == 0 {
            format!("{} {}", chinese[i % chinese.len()], i)
        } else {
            format!("{} {}", english[i % english.len()], i)
        };
        let mut item = Item::new(
            name,
            if i % 3 == 0 {
                ItemKind::App
            } else if i % 3 == 1 {
                ItemKind::File
            } else {
                ItemKind::Folder
            },
            format!(r"C:\Program Files\Vendor{i}\app{i}.exe"),
        );
        item.usage.launch_count = (i % 17) as u32;
        let group = &group_ids[i % group_ids.len()];
        db.group_mut(group).unwrap().items.push(item);
    }
    db
}

fn engine_for(count: usize) -> SearchEngine {
    let db = build_database(count);
    assert_eq!(db.total_items(), count);
    let mut engine = SearchEngine::default();
    engine.rebuild(&db);
    assert_eq!(engine.len(), count);
    engine
}

/// 多测几次取最坏值，避免单次抖动导致假绿。
fn worst_query_us(engine: &SearchEngine, queries: &[&str]) -> (u128, String) {
    let mut worst = 0u128;
    let mut label = String::new();
    for query in queries {
        // 预热一次，让分支预测与缓存进入稳定状态
        let _ = engine.search(query, 60);
        let start = Instant::now();
        let hits = engine.search(query, 60);
        let elapsed = start.elapsed().as_micros();
        // 结果集必须真的被算出来，防止被优化掉
        assert!(hits.len() <= 60);
        if elapsed > worst {
            worst = elapsed;
            label = (*query).to_string();
        }
    }
    (worst, label)
}

#[test]
fn search_1000_items_within_budget() {
    let engine = engine_for(1000);
    let queries = [
        "w",          // 单字母，命中面最广
        "wx",         // 拼音首字母
        "yinyue",     // 全拼
        "chongqing",  // 多音字全拼
        "vsc",        // 英文词首缩写
        "code",       // 英文子串
        "程序",       // 中文子串
        "vendor",     // 路径子串（最差路径：几乎全表命中）
        "zzzzzz",     // 无命中
    ];
    let (worst, label) = worst_query_us(&engine, &queries);
    println!(
        "[验收] 1000 项目最坏查询 {label:?} = {worst}µs（预算 {}µs = {}ms，{} 构建）",
        budget_us(),
        budget_us() / 1000,
        if cfg!(debug_assertions) { "debug" } else { "release" }
    );
    assert!(
        worst <= budget_us(),
        "1000 项目规模下查询 {label:?} 耗时 {worst}µs，超过预算 {}µs",
        budget_us()
    );
}

#[test]
fn index_rebuild_1000_items_is_fast_enough() {
    // 每次数据变更都会重建索引，因此重建本身也必须够快
    let db = build_database(1000);
    let mut engine = SearchEngine::default();
    let start = Instant::now();
    engine.rebuild(&db);
    let elapsed = start.elapsed().as_micros();
    let budget: u128 = if cfg!(debug_assertions) { 3_000_000 } else { 500_000 };
    println!("[验收] 1000 项目索引重建 = {elapsed}µs（预算 {}ms）", budget / 1000);
    assert!(
        elapsed <= budget,
        "1000 项目索引重建耗时 {elapsed}µs，超过预算 {budget}µs"
    );
}

#[test]
fn results_are_ranked_not_just_filtered() {
    // 性能不能靠“少算”换来：验证排序确实生效
    let engine = engine_for(1000);
    let hits = engine.search("wx", 20);
    assert!(!hits.is_empty());
    for pair in hits.windows(2) {
        assert!(
            pair[0].score >= pair[1].score,
            "结果未按分数降序：{:?} -> {:?}",
            pair[0],
            pair[1]
        );
    }
}

#[test]
fn limit_is_respected_at_scale() {
    let engine = engine_for(1000);
    assert!(engine.search("w", 10).len() <= 10);
    assert!(engine.search("w", 60).len() <= 60);
    // limit 0 表示不限，1000 项里“w”应该能命中很多
    assert!(engine.search("w", 0).len() > 10);
}

#[test]
fn soft_capacity_limit_is_reported_at_scale() {
    // PRD §5.1.6：全局软上限 1000，超出仅提示不阻止
    let db = build_database(1001);
    assert!(db.over_soft_limit());
    let ok = build_database(1000);
    assert!(!ok.over_soft_limit());
}
