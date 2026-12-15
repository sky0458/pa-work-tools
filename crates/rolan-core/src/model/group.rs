//! 分组（Group）数据模型（PRD §5.1.2）。

use serde::{Deserialize, Serialize};

use crate::model::id::Id;
use crate::model::item::Item;

/// 单组建议上限（PRD §5.1.6，超出仅提示不阻止）。
pub const SOFT_LIMIT_PER_GROUP: usize = 200;
/// 全局软上限（PRD §5.1.6）。
pub const SOFT_LIMIT_TOTAL: usize = 1000;

/// 一个分组，对应顶部一个胶囊标签页。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: Id,
    pub name: String,
    /// 标签 emoji（Segoe UI Emoji 直接可用）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    #[serde(default)]
    pub items: Vec<Item>,
}

impl Group {
    pub fn new(name: impl Into<String>) -> Self {
        Group {
            id: Id::new(),
            name: name.into(),
            emoji: None,
            items: Vec::new(),
        }
    }

    pub fn with_emoji(mut self, emoji: impl Into<String>) -> Self {
        self.emoji = Some(emoji.into());
        self
    }

    /// 首次运行默认创建的“常用”组（PRD §5.1.2）。
    pub fn default_first_run() -> Self {
        Group::new("常用").with_emoji("⭐")
    }

    /// 标签显示文本（emoji + 名称）。
    pub fn tab_label(&self) -> String {
        match &self.emoji {
            Some(e) if !e.is_empty() => format!("{e} {}", self.name),
            _ => self.name.clone(),
        }
    }

    pub fn index_of(&self, id: &Id) -> Option<usize> {
        self.items.iter().position(|i| &i.id == id)
    }

    pub fn item(&self, id: &Id) -> Option<&Item> {
        self.items.iter().find(|i| &i.id == id)
    }

    pub fn item_mut(&mut self, id: &Id) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| &i.id == id)
    }

    /// 是否超过单组建议容量。
    pub fn over_soft_limit(&self) -> bool {
        self.items.len() > SOFT_LIMIT_PER_GROUP
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::item::ItemKind;

    #[test]
    fn first_run_group_is_named_changyong() {
        let g = Group::default_first_run();
        assert_eq!(g.name, "常用");
        assert_eq!(g.tab_label(), "⭐ 常用");
        assert!(g.items.is_empty());
    }

    #[test]
    fn tab_label_without_emoji_is_plain_name() {
        assert_eq!(Group::new("开发").tab_label(), "开发");
    }

    #[test]
    fn soft_limit_only_triggers_above_200() {
        let mut g = Group::new("满");
        for i in 0..SOFT_LIMIT_PER_GROUP {
            g.items
                .push(Item::new(format!("item{i}"), ItemKind::File, "/tmp/x"));
        }
        assert!(!g.over_soft_limit());
        g.items.push(Item::new("201", ItemKind::File, "/tmp/x"));
        assert!(g.over_soft_limit());
    }
}
