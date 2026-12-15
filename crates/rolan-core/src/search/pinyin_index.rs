//! 拼音索引（PRD §5.4.2，标为“重点风险项”）。
//!
//! Windows 无 `CFStringTransform(kCFStringTransformMandarinLatin)` 等价系统 API，
//! 因此使用**内置拼音词典**（`pinyin` crate 的 Unihan `kMandarin` 单字表 + 多音字表，
//! 随程序编入二进制，无运行时数据文件、无联网）。
//!
//! 策略沿用 macOS 版：
//! - 多音字候选 → 多变体索引 → **任一变体命中即算命中**；
//! - 变体数量设上限，防组合爆炸；
//! - ASCII 词同时产出多种首字母写法，覆盖用户的不同心理模型：
//!   `QQ` → `q` / `qq`，`VSCode` → `v` / `vsc`，`IntelliJ` → `i` / `ij`。

use pinyin::ToPinyinMulti;
use smallvec::SmallVec;

/// 默认变体上限（与 [`crate::model::SearchSettings::max_pinyin_variants`] 对应）。
pub const DEFAULT_MAX_VARIANTS: usize = 64;

/// 一段的候选写法。`fulls` 用于全拼，`initials` 用于首字母。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment {
    fulls: SmallVec<[String; 4]>,
    initials: SmallVec<[String; 4]>,
}

/// 一个名称的拼音索引。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PinyinIndex {
    /// 原名小写（用于直接子串匹配）
    pub lowered: String,
    /// 全拼变体（不含分隔符），如 `["yinyue", "yinle"]`
    pub fulls: Vec<String>,
    /// 首字母变体，如 `["yy", "yl"]`
    pub initials: Vec<String>,
    /// 名称是否含汉字
    pub has_han: bool,
    /// 生成变体时是否因上限而被截断
    pub truncated: bool,
}

impl PinyinIndex {
    /// 用默认变体上限构建。
    pub fn build(name: &str) -> PinyinIndex {
        PinyinIndex::build_with_limit(name, DEFAULT_MAX_VARIANTS)
    }

    /// 构建索引，`max_variants` 为全拼/首字母各自的变体上限。
    pub fn build_with_limit(name: &str, max_variants: usize) -> PinyinIndex {
        let max_variants = max_variants.max(1);
        let (segments, has_han) = segment(name);

        let mut fulls: Vec<String> = vec![String::new()];
        let mut initials: Vec<String> = vec![String::new()];
        let mut truncated = false;

        for seg in &segments {
            truncated |= extend(&mut fulls, &seg.fulls, max_variants);
            truncated |= extend(&mut initials, &seg.initials, max_variants);
        }

        dedup(&mut fulls);
        dedup(&mut initials);
        fulls.retain(|s| !s.is_empty());
        initials.retain(|s| !s.is_empty());
        fulls.truncate(max_variants);
        initials.truncate(max_variants);

        PinyinIndex {
            lowered: name.to_lowercase(),
            fulls,
            initials,
            has_han,
            truncated,
        }
    }

    /// 变体总数（全拼 + 首字母）。
    pub fn variant_count(&self) -> usize {
        self.fulls.len() + self.initials.len()
    }
}

/// 把 `base` 与 `options` 做笛卡尔积。超上限时只用首选项，返回是否发生了截断。
fn extend(base: &mut Vec<String>, options: &[String], max_variants: usize) -> bool {
    if options.is_empty() {
        return false;
    }
    let expand = options.len() > 1 && base.len() * options.len() <= max_variants;
    let used: &[String] = if expand { options } else { &options[..1] };
    let truncated = options.len() > 1 && !expand;

    let mut out = Vec::with_capacity(base.len() * used.len());
    for prefix in base.iter() {
        for option in used {
            let mut s = String::with_capacity(prefix.len() + option.len());
            s.push_str(prefix);
            s.push_str(option);
            out.push(s);
        }
    }
    *base = out;
    truncated
}

fn dedup(items: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    items.retain(|s| seen.insert(s.clone()));
}

/// 把名称切成汉字 / ASCII 词 / 分隔符，并给出每段的候选写法。
fn segment(name: &str) -> (Vec<Segment>, bool) {
    let mut out: Vec<Segment> = Vec::new();
    let mut has_han = false;
    let chars: Vec<char> = name.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i];
        if let Some(multi) = c.to_pinyin_multi() {
            let mut readings: SmallVec<[&'static str; 4]> = SmallVec::new();
            for p in multi.into_iter() {
                let plain = p.plain();
                if !readings.contains(&plain) {
                    readings.push(plain);
                }
            }
            if !readings.is_empty() {
                has_han = true;
                out.push(Segment {
                    fulls: readings.iter().map(|r| (*r).to_string()).collect(),
                    initials: readings
                        .iter()
                        .map(|r| r.chars().next().map(String::from).unwrap_or_default())
                        .collect(),
                });
                i += 1;
                continue;
            }
        }
        if c.is_ascii_alphanumeric() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            out.push(ascii_segment(&word));
            continue;
        }
        // 分隔符：不贡献任何字符
        i += 1;
    }
    (out, has_han)
}

/// 一个 ASCII 词的候选写法。
///
/// - 全拼：整词小写（`Visual` → `visual`）；
/// - 首字母：多种写法，覆盖不同输入习惯
///   - 词首字母（`Visual` → `v`）
///   - 驼峰各段首字母（`VSCode` → `vsc`、`IntelliJ` → `ij`）
///   - 全大写缩写逐字母（`QQ` → `qq`、`IDEA` → `idea`）
///   - 纯数字整体保留（`163` → `163`）
fn ascii_segment(word: &str) -> Segment {
    let lower = word.to_ascii_lowercase();
    let mut initials: SmallVec<[String; 4]> = SmallVec::new();

    if word.chars().all(|c| c.is_ascii_digit()) {
        initials.push(lower.clone());
        return Segment {
            fulls: SmallVec::from_iter([lower]),
            initials,
        };
    }

    // 1) 词首字母
    if let Some(first) = word.chars().next() {
        initials.push(first.to_ascii_lowercase().to_string());
    }
    // 2) 驼峰各段首字母
    let camel = camel_initials(word);
    if !camel.is_empty() && !initials.contains(&camel) {
        initials.push(camel);
    }
    // 3) 全大写缩写逐字母
    let letters: Vec<char> = word.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_ascii_uppercase()) && !initials.contains(&lower)
    {
        initials.push(lower.clone());
    }

    Segment {
        fulls: SmallVec::from_iter([lower]),
        initials,
    }
}

/// 驼峰各段首字母：`VSCode` → `vsc`，`IntelliJ` → `ij`，`Visual` → `v`。
///
/// 全大写连续段整段进入（`VS` → `vs`），因为它是缩写而不是一个词。
fn camel_initials(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out = String::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        let start = i;
        i += 1;
        // 连续大写视为一个缩写段，但要把“最后一个大写 + 后续小写”让给下一个词
        if chars[start].is_ascii_uppercase() {
            while i < chars.len() && chars[i].is_ascii_uppercase() {
                i += 1;
            }
            let upper_run = i - start;
            if upper_run > 1 && i < chars.len() && chars[i].is_ascii_lowercase() {
                i -= 1;
            }
            if i - start > 1 {
                for c in &chars[start..i] {
                    out.push(c.to_ascii_lowercase());
                }
                continue;
            }
        }
        // 普通词：取首字母，吃掉后续小写/数字
        out.push(chars[start].to_ascii_lowercase());
        while i < chars.len() && !chars[i].is_ascii_uppercase() {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fulls(name: &str) -> Vec<String> {
        PinyinIndex::build(name).fulls
    }

    fn initials(name: &str) -> Vec<String> {
        PinyinIndex::build(name).initials
    }

    // ---- macOS 版 CoreTests 拼音断言移植（PRD §5.4.2 验收基线）----

    #[test]
    fn heteronym_yinyue() {
        // “音乐” 的 乐 有 yue / le 两读，全拼变体必须含 yinyue
        let v = fulls("音乐");
        assert!(v.contains(&"yinyue".to_string()), "{v:?}");
    }

    #[test]
    fn heteronym_chongqing() {
        // “重庆” 的 重 有 zhong / chong 两读，必须含 chongqing
        let v = fulls("重庆");
        assert!(v.contains(&"chongqing".to_string()), "{v:?}");
        let i = initials("重庆");
        assert!(i.contains(&"cq".to_string()), "{i:?}");
    }

    #[test]
    fn initials_wx_for_wechat() {
        // PRD S4：输入 wx 搜到“微信”
        let i = initials("微信");
        assert!(i.contains(&"wx".to_string()), "{i:?}");
        assert!(fulls("微信").contains(&"weixin".to_string()));
    }

    #[test]
    fn initials_vsc_for_visual_studio_code() {
        // PRD S4：输入 vsc 搜到 Visual Studio Code
        let i = initials("Visual Studio Code");
        assert!(i.contains(&"vsc".to_string()), "{i:?}");
    }

    #[test]
    fn all_caps_abbreviation_offers_both_forms() {
        // QQ → 既能用 qq 也能用 q
        let i = initials("QQ");
        assert!(i.contains(&"qq".to_string()), "{i:?}");
        assert!(i.contains(&"q".to_string()), "{i:?}");
    }

    #[test]
    fn camel_case_word_offers_both_forms() {
        // VSCode → v / vsc
        let i = initials("VSCode");
        assert!(i.contains(&"vsc".to_string()), "{i:?}");
        assert!(i.contains(&"v".to_string()), "{i:?}");
    }

    #[test]
    fn trailing_capital_in_camel_word() {
        // IntelliJ → i / ij；配合 IDEA 后能命中 ii 与 ijidea
        let i = initials("IntelliJ");
        assert!(i.contains(&"ij".to_string()), "{i:?}");
        assert!(i.contains(&"i".to_string()), "{i:?}");

        let full = initials("IntelliJ IDEA");
        assert!(full.contains(&"ii".to_string()), "{full:?}");
        assert!(full.contains(&"ijidea".to_string()), "{full:?}");
    }

    #[test]
    fn mixed_han_and_ascii() {
        let idx = PinyinIndex::build("网易云音乐 2024");
        assert!(idx.has_han);
        assert!(
            idx.fulls.iter().any(|s| s.contains("wangyiyunyinyue")),
            "{:?}",
            idx.fulls
        );
        assert!(
            idx.initials.iter().any(|s| s.starts_with("wyyy")),
            "{:?}",
            idx.initials
        );
        assert!(
            idx.initials.iter().any(|s| s.ends_with("2024")),
            "{:?}",
            idx.initials
        );
    }

    #[test]
    fn ascii_word_with_uppercase_prefix_and_han() {
        // WPS 表格 → wbg / wpsbg 都要能命中
        let i = initials("WPS 表格");
        assert!(i.contains(&"wbg".to_string()), "{i:?}");
        assert!(i.contains(&"wpsbg".to_string()), "{i:?}");
    }

    #[test]
    fn pure_ascii_name_has_no_han() {
        let idx = PinyinIndex::build("notepad.exe");
        assert!(!idx.has_han);
        assert_eq!(idx.fulls, vec!["notepadexe".to_string()]);
        assert!(idx.initials.contains(&"ne".to_string()), "{:?}", idx.initials);
    }

    #[test]
    fn more_heteronym_corpus() {
        let cases: &[(&str, &str)] = &[
            ("银行", "yinhang"),
            ("行程", "xingcheng"),
            ("长城", "changcheng"),
            ("会计", "kuaiji"),
            ("差别", "chabie"),
            ("大夫", "daifu"),
            ("的确", "dique"),
            ("处理", "chuli"),
            ("发型", "faxing"),
            ("干净", "ganjing"),
        ];
        for (name, want) in cases {
            let v = fulls(name);
            assert!(
                v.iter().any(|s| s == want),
                "{name} 的变体里缺少 {want}: {v:?}"
            );
        }
    }

    #[test]
    fn variant_cap_prevents_explosion() {
        // 10 个多音字如果全展开会到几万种，必须被上限挡住
        let name = "重重重重重重重重重重";
        let idx = PinyinIndex::build_with_limit(name, 16);
        assert!(idx.fulls.len() <= 16, "全拼变体 {} 超上限", idx.fulls.len());
        assert!(idx.initials.len() <= 16);
        assert!(idx.truncated);
        // 上限内仍必须保留首选音的完整读法
        assert!(idx.fulls.iter().any(|s| s.starts_with("zhong")));
    }

    #[test]
    fn low_cap_still_produces_one_variant() {
        let idx = PinyinIndex::build_with_limit("音乐", 1);
        assert_eq!(idx.fulls.len(), 1);
        assert!(idx.truncated);
    }

    #[test]
    fn lowered_name_is_kept_for_direct_substring_match() {
        let idx = PinyinIndex::build("Microsoft Edge");
        assert_eq!(idx.lowered, "microsoft edge");
    }

    #[test]
    fn punctuation_is_a_word_break() {
        let i = initials("腾讯-QQ音乐");
        assert!(i.iter().any(|s| s.contains("qq")), "{i:?}");
    }

    #[test]
    fn camel_initials_unit_cases() {
        assert_eq!(camel_initials("VSCode"), "vsc");
        assert_eq!(camel_initials("IntelliJ"), "ij");
        assert_eq!(camel_initials("Visual"), "v");
        assert_eq!(camel_initials("IDEA"), "idea");
        assert_eq!(camel_initials("QQ"), "qq");
        assert_eq!(camel_initials("PowerToys"), "pt");
        assert_eq!(camel_initials("iPhone"), "ip");
        assert_eq!(camel_initials("HTTPServer"), "https");
    }

    #[test]
    fn digits_are_kept_whole() {
        let idx = PinyinIndex::build("163邮箱");
        assert!(idx.initials.iter().any(|s| s.starts_with("163")), "{:?}", idx.initials);
        assert!(idx.fulls.iter().any(|s| s.starts_with("163")), "{:?}", idx.fulls);
    }
}
