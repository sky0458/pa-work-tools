//! PRD §5.4.2 / §1.4 验收：拼音语料门禁。
//!
//! - “macOS 版 `CoreTests` 中的全部拼音断言必须在 Windows 端同样通过”
//!   （含“音乐→yinyue”、“重庆→chongqing”这类多音字用例）；
//! - “拼音首字母命中率 ≥ 95%”。
//!
//! 语料按真实中文软件名 / 文件夹名组织，覆盖多音字、中英混排、全大写缩写、
//! 数字与标点。**未通过不合并**（PRD §11 风险表）。

use rolan_core::model::{Database, Item, ItemKind};
use rolan_core::search::{MatchKind, PinyinIndex, SearchEngine};

/// PRD §1.4 的命中率门槛。
const MIN_HIT_RATE: f64 = 0.95;

/// `(名称, 期望的首字母查询, 期望的全拼查询)`。
///
/// 全拼为 `None` 表示该条目只检查首字母（纯英文名）。
const CORPUS: &[(&str, &str, Option<&str>)] = &[
    // ---- 多音字（macOS 版语料的核心部分）----
    ("音乐", "yy", Some("yinyue")),
    ("重庆", "cq", Some("chongqing")),
    ("银行", "yh", Some("yinhang")),
    ("行程", "xc", Some("xingcheng")),
    ("长城", "cc", Some("changcheng")),
    ("会计", "kj", Some("kuaiji")),
    ("差别", "cb", Some("chabie")),
    ("大夫", "df", Some("daifu")),
    ("的确", "dq", Some("dique")),
    ("处理", "cl", Some("chuli")),
    ("发型", "fx", Some("faxing")),
    ("干净", "gj", Some("ganjing")),
    ("重新加载", "cxjz", Some("chongxinjiazai")),
    ("音乐播放器", "yybfq", Some("yinyuebofangqi")),
    // ---- 常用应用 ----
    ("微信", "wx", Some("weixin")),
    ("腾讯会议", "txhy", Some("tengxunhuiyi")),
    ("钉钉", "dd", Some("dingding")),
    ("支付宝", "zfb", Some("zhifubao")),
    ("网易云音乐", "wyyyy", Some("wangyiyunyinyue")),
    ("百度网盘", "bdwp", Some("baiduwangpan")),
    ("向日葵远程", "xrkyc", Some("xiangrikuiyuancheng")),
    ("火绒安全", "hraq", Some("huoronganquan")),
    ("福昕阅读器", "fxydq", Some("fuxinyueduqi")),
    ("剪映专业版", "jyzyb", Some("jianyingzhuanyeban")),
    ("迅雷", "xl", Some("xunlei")),
    ("酷狗音乐", "kgyy", Some("kugouyinyue")),
    ("有道词典", "ydcd", Some("youdaocidian")),
    ("印象笔记", "yxbj", Some("yinxiangbiji")),
    ("石墨文档", "smwd", Some("shimowendang")),
    ("飞书", "fs", Some("feishu")),
    ("企业微信", "qywx", Some("qiyeweixin")),
    ("屏幕录制", "pmlz", Some("pingmuluzhi")),
    ("画图工具", "htgj", Some("huatugongju")),
    ("记事本", "jsb", Some("jishiben")),
    ("计算器", "jsq", Some("jisuanqi")),
    ("控制面板", "kzmb", Some("kongzhimianban")),
    ("任务管理器", "rwglq", Some("renwuguanliqi")),
    ("设备管理器", "sbglq", Some("shebeiguanliqi")),
    ("资源管理器", "zyglq", Some("ziyuanguanliqi")),
    ("命令提示符", "mltsf", Some("minglingtishifu")),
    ("远程桌面", "yczm", Some("yuanchengzhuomian")),
    // ---- 文件夹 / 文档 ----
    ("项目文档", "xmwd", Some("xiangmuwendang")),
    ("我的图片", "wdtp", Some("wodetupian")),
    ("下载", "xz", Some("xiazai")),
    ("桌面", "zm", Some("zhuomian")),
    ("备份数据", "bfsj", Some("beifenshuju")),
    ("财务报表", "cwbb", Some("caiwubaobiao")),
    ("会议记录", "hyjl", Some("huiyijilu")),
    // ---- 中英混排 ----
    ("Office 办公", "obg", Some("officebangong")),
    ("Steam 游戏库", "syxk", Some("steamyouxiku")),
    ("VS Code 项目", "vcxm", None),
    ("QQ音乐", "qqyy", Some("qqyinyue")),
    ("腾讯QQ", "txqq", Some("tengxunqq")),
    ("WPS 表格", "wbg", Some("wpsbiaoge")),
    // ---- 纯英文 ----
    ("Visual Studio Code", "vsc", None),
    ("Windows Terminal", "wt", None),
    ("Google Chrome", "gc", None),
    ("Microsoft Edge", "me", None),
    ("IntelliJ IDEA", "ii", None),
    ("Docker Desktop", "dd", None),
    ("PowerToys", "p", None),
    ("QQ", "qq", None),
    ("Notepad++", "n", None),
];

fn index(name: &str) -> PinyinIndex {
    PinyinIndex::build(name)
}

#[test]
fn heteronym_assertions_from_macos_core_tests() {
    // 这些是 PRD 明确点名的用例，任何一条失败都不允许合并
    let must_pass: &[(&str, &str)] = &[
        ("音乐", "yinyue"),
        ("重庆", "chongqing"),
        ("银行", "yinhang"),
        ("会计", "kuaiji"),
        ("长城", "changcheng"),
    ];
    for (name, full) in must_pass {
        let idx = index(name);
        assert!(
            idx.fulls.iter().any(|v| v == full),
            "{name} 的全拼变体缺少 {full}：{:?}",
            idx.fulls
        );
    }
}

#[test]
fn every_corpus_entry_has_expected_initials() {
    let mut misses = Vec::new();
    for (name, initials, _) in CORPUS {
        let idx = index(name);
        if !idx.initials.iter().any(|v| v.starts_with(initials)) {
            misses.push((*name, *initials, idx.initials.clone()));
        }
    }
    let total = CORPUS.len();
    let hit_rate = (total - misses.len()) as f64 / total as f64;
    println!(
        "[验收] 拼音首字母命中率 = {:.1}%（{}/{}，门槛 {:.0}%）",
        hit_rate * 100.0,
        total - misses.len(),
        total,
        MIN_HIT_RATE * 100.0
    );
    for (name, want, got) in &misses {
        println!("  未命中：{name} 期望首字母 {want}，实际 {got:?}");
    }
    assert!(
        hit_rate >= MIN_HIT_RATE,
        "首字母命中率 {:.1}% 低于门槛 {:.0}%",
        hit_rate * 100.0,
        MIN_HIT_RATE * 100.0
    );
}

#[test]
fn every_corpus_entry_has_expected_full_pinyin() {
    let mut misses = Vec::new();
    let mut checked = 0usize;
    for (name, _, full) in CORPUS {
        let Some(full) = full else { continue };
        checked += 1;
        let idx = index(name);
        if !idx.fulls.iter().any(|v| v.starts_with(full)) {
            misses.push((*name, *full, idx.fulls.clone()));
        }
    }
    let hit_rate = (checked - misses.len()) as f64 / checked as f64;
    println!(
        "[验收] 全拼命中率 = {:.1}%（{}/{}）",
        hit_rate * 100.0,
        checked - misses.len(),
        checked
    );
    for (name, want, got) in &misses {
        println!("  未命中：{name} 期望全拼 {want}，实际 {got:?}");
    }
    assert!(
        hit_rate >= MIN_HIT_RATE,
        "全拼命中率 {:.1}% 低于门槛 {:.0}%",
        hit_rate * 100.0,
        MIN_HIT_RATE * 100.0
    );
}

#[test]
fn end_to_end_search_finds_every_corpus_entry_by_initials() {
    // 不只是索引层，整条搜索链路（匹配 + 排序 + 截断）都要能命中
    let mut db = Database::first_run();
    let group = db.groups[0].id.clone();
    for (name, _, _) in CORPUS {
        db.group_mut(&group)
            .unwrap()
            .items
            .push(Item::new(*name, ItemKind::App, format!(r"C:\{name}.exe")));
    }
    let mut engine = SearchEngine::default();
    engine.rebuild(&db);

    let mut misses = Vec::new();
    for (name, initials, _) in CORPUS {
        let hits = engine.search(initials, 0);
        if !hits.iter().any(|h| h.name == *name) {
            misses.push((*name, *initials));
        }
    }
    let total = CORPUS.len();
    let hit_rate = (total - misses.len()) as f64 / total as f64;
    println!(
        "[验收] 端到端首字母搜索命中率 = {:.1}%（{}/{}）",
        hit_rate * 100.0,
        total - misses.len(),
        total
    );
    for (name, initials) in &misses {
        println!("  未命中：搜索 {initials} 找不到 {name}");
    }
    assert!(
        hit_rate >= MIN_HIT_RATE,
        "端到端命中率 {:.1}% 低于门槛 {:.0}%",
        hit_rate * 100.0,
        MIN_HIT_RATE * 100.0
    );
}

#[test]
fn prd_scenario_s4_exact_expectations() {
    // PRD S4：输入 `wx` 搜到“微信”，输入 `vsc` 搜到 Visual Studio Code
    let mut db = Database::first_run();
    let group = db.groups[0].id.clone();
    for name in ["微信", "Visual Studio Code", "网易云音乐", "微软商店"] {
        db.group_mut(&group)
            .unwrap()
            .items
            .push(Item::new(name, ItemKind::App, format!(r"C:\{name}.exe")));
    }
    let mut engine = SearchEngine::default();
    engine.rebuild(&db);

    let wx = engine.search("wx", 10);
    assert_eq!(wx[0].name, "微信", "{wx:?}");
    assert_eq!(wx[0].match_kind, MatchKind::InitialsPrefix);

    let vsc = engine.search("vsc", 10);
    assert_eq!(vsc[0].name, "Visual Studio Code", "{vsc:?}");
}

#[test]
fn variant_explosion_is_bounded_across_the_whole_corpus() {
    // PRD §5.4.2：多变体索引必须有上限，防组合爆炸
    for (name, _, _) in CORPUS {
        let idx = PinyinIndex::build_with_limit(name, 64);
        assert!(
            idx.fulls.len() <= 64,
            "{name} 的全拼变体 {} 超过上限",
            idx.fulls.len()
        );
        assert!(idx.initials.len() <= 64, "{name} 的首字母变体超过上限");
    }
}

#[test]
fn corpus_is_large_enough_to_be_meaningful() {
    // 语料太小时命中率没有统计意义
    assert!(
        CORPUS.len() >= 60,
        "语料只有 {} 条，至少应有 60 条",
        CORPUS.len()
    );
    let chinese = CORPUS
        .iter()
        .filter(|(name, _, _)| name.chars().any(|c| !c.is_ascii()))
        .count();
    assert!(chinese >= 45, "含中文的条目只有 {chinese} 条");
}
