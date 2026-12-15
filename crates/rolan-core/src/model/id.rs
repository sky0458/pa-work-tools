//! 稳定标识符。JSON 里就是普通字符串，跨平台可迁移。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 分组 / 项目的稳定 ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Id(String);

impl Id {
    /// 生成一个新的随机 ID。
    pub fn new() -> Self {
        Id(uuid::Uuid::new_v4().as_simple().to_string())
    }

    /// 从已有字符串构造（用于反序列化与测试）。
    pub fn from_raw(raw: impl Into<String>) -> Self {
        Id(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for Id {
    fn default() -> Self {
        Id::new()
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for Id {
    fn from(value: &str) -> Self {
        Id(value.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_serialize_as_plain_string() {
        let a = Id::new();
        let b = Id::new();
        assert_ne!(a, b);
        assert_eq!(a.as_str().len(), 32);
        assert_eq!(
            serde_json::to_string(&Id::from_raw("abc")).unwrap(),
            "\"abc\""
        );
    }
}
