//! 搜索：拼音索引 + 匹配排序（PRD §5.4）。

pub mod engine;
pub mod pinyin_index;

pub use engine::{HitSource, MatchKind, QueryMode, SearchEngine, SearchHit};
pub use pinyin_index::{DEFAULT_MAX_VARIANTS, PinyinIndex};
