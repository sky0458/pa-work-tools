// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 图标获取（PRD §5.2.3、§6 图标缓存上限 2048）。

use rolan_core::model::{Item, ItemKind};

/// 图标请求。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IconRequest {
    /// 文件系统路径（exe / 文件 / 文件夹）→ `IShellItemImageFactory::GetImage`
    Path { path: String, pixels: u32 },
    /// UWP 包 Logo
    Uwp { aumid: String, pixels: u32 },
    /// 网址 favicon（直连目标站点，不经第三方服务）
    Favicon { host: String, pixels: u32 },
    /// 自定义图标文件
    Custom { file: String, pixels: u32 },
    /// 内置图标集里的一个名字（系统操作等）
    Builtin { name: String, pixels: u32 },
}

impl IconRequest {
    /// 由项目推导图标请求。
    pub fn from_item(item: &Item, pixels: u32) -> IconRequest {
        if let Some(custom) = &item.custom_icon {
            return IconRequest::Custom {
                file: custom.clone(),
                pixels,
            };
        }
        match item.kind {
            ItemKind::UwpApp => IconRequest::Uwp {
                aumid: item.target.clone(),
                pixels,
            },
            ItemKind::Url => match host_of(&item.target) {
                Some(host) => IconRequest::Favicon { host, pixels },
                None => IconRequest::Builtin {
                    name: "globe".into(),
                    pixels,
                },
            },
            ItemKind::SystemAction => IconRequest::Builtin {
                name: item
                    .system_action
                    .map(|a| a.icon_name().to_string())
                    .unwrap_or_else(|| "gear".into()),
                pixels,
            },
            ItemKind::ShellUri => IconRequest::Builtin {
                name: "settings".into(),
                pixels,
            },
            _ => IconRequest::Path {
                path: item.shortcut_icon.clone().unwrap_or_else(||item.target.clone()),
                pixels,
            },
        }
    }

    /// 缓存键。
    pub fn cache_key(&self) -> String {
        match self {
            IconRequest::Path { path, pixels } => format!("p:{pixels}:{path}"),
            IconRequest::Uwp { aumid, pixels } => format!("u:{pixels}:{aumid}"),
            IconRequest::Favicon { host, pixels } => format!("f:{pixels}:{host}"),
            IconRequest::Custom { file, pixels } => format!("c:{pixels}:{file}"),
            IconRequest::Builtin { name, pixels } => format!("b:{pixels}:{name}"),
        }
    }
}

/// 从 URL 抽出 host。
pub fn host_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?; // 去掉 user:pass@
    let host = host.split(':').next()?; // 去掉端口
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// favicon 抓取的候选 URL，按 PRD §5.2.3 的顺序。
pub fn favicon_candidates(host: &str) -> Vec<String> {
    vec![
        format!("https://{host}/favicon.ico"),
        format!("https://{host}/apple-touch-icon.png"),
    ]
}

/// 由目标 URL 推出 favicon 候选列表（PRD §5.2.3：直连站点，不经第三方服务）。
///
/// 顺序：`/favicon.ico` → `/apple-touch-icon.png`。UI 层应嵌套 fallback 依次尝试。
/// 只在设置允许联网时返回 —— 这是全程序**唯一**的外网请求（PRD §6 安全隐私）。
pub fn favicon_urls_for_target(allow: bool, kind: ItemKind, target: &str) -> Vec<String> {
    if !allow || kind != ItemKind::Url {
        return Vec::new();
    }
    match host_of(target) {
        Some(host) => favicon_candidates(&host),
        None => Vec::new(),
    }
}

/// 由目标 URL 推出首选 favicon 地址（兼容旧调用方）。
pub fn favicon_for_target(allow: bool, kind: ItemKind, target: &str) -> Option<String> {
    favicon_urls_for_target(allow, kind, target).into_iter().next()
}

/// 解码后的图标位图（RGBA8）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconBitmap {
    pub width: u32,
    pub height: u32,
    /// RGBA8，长度 = width * height * 4
    pub rgba: Vec<u8>,
}

impl IconBitmap {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        (rgba.len() == (width as usize) * (height as usize) * 4).then_some(IconBitmap {
            width,
            height,
            rgba,
        })
    }

    /// 单色占位图，用于加载中 / 失败兜底。
    pub fn solid(size: u32, rgba: [u8; 4]) -> Self {
        IconBitmap {
            width: size,
            height: size,
            rgba: rgba.repeat((size * size) as usize),
        }
    }
}

/// 图标提供方。
pub trait IconProvider: Send {
    /// 同步取图标。返回 None 表示交由调用方使用兜底图标。
    fn load(&self, request: &IconRequest) -> Option<IconBitmap>;

    /// 取图标并落到磁盘缓存，返回 PNG 路径。
    ///
    /// UI 侧用 `img(PathBuf)` 渲染，避免 RGBA 原始位图穿过多层。
    /// 默认实现返回 None（无磁盘缓存能力）。
    fn load_file(&self, _request: &IconRequest) -> Option<std::path::PathBuf> {
        None
    }
}

/// 空实现。
#[derive(Debug)]
pub struct NoopIconProvider;

impl IconProvider for NoopIconProvider {
    fn load(&self, _request: &IconRequest) -> Option<IconBitmap> {
        None
    }
}

/// LRU 图标缓存（PRD §6：上限 2048 项，与 macOS 版一致）。
#[derive(Debug)]
pub struct IconCache {
    capacity: usize,
    entries: std::collections::HashMap<String, IconBitmap>,
    order: std::collections::VecDeque<String>,
}

impl Default for IconCache {
    fn default() -> Self {
        IconCache::new(2048)
    }
}

impl IconCache {
    pub fn new(capacity: usize) -> Self {
        IconCache {
            capacity: capacity.max(1),
            entries: std::collections::HashMap::new(),
            order: std::collections::VecDeque::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&mut self, key: &str) -> Option<&IconBitmap> {
        if self.entries.contains_key(key) {
            self.touch(key);
        }
        self.entries.get(key)
    }

    pub fn insert(&mut self, key: String, bitmap: IconBitmap) {
        if self.entries.insert(key.clone(), bitmap).is_some() {
            self.touch(&key);
            return;
        }
        self.order.push_back(key);
        while self.entries.len() > self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn touch(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            let k = self.order.remove(pos).expect("position was just found");
            self.order.push_back(k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_core::model::SystemAction;

    #[test]
    fn host_extraction() {
        assert_eq!(host_of("https://github.com/a/b"), Some("github.com".into()));
        assert_eq!(host_of("http://Example.COM:8080/x"), Some("example.com".into()));
        assert_eq!(host_of("https://guest@site.org/x"), Some("site.org".into()));
        assert_eq!(host_of("https://a.cn?q=1"), Some("a.cn".into()));
        assert_eq!(host_of("ftp://x.com"), None);
        assert_eq!(host_of("not a url"), None);
        assert_eq!(host_of("https://"), None);
    }

    #[test]
    fn favicon_candidate_order_matches_prd() {
        let c = favicon_candidates("example.com");
        assert_eq!(c[0], "https://example.com/favicon.ico");
        assert_eq!(c[1], "https://example.com/apple-touch-icon.png");
    }

    #[test]
    fn favicon_resolution_respects_the_privacy_switch() {
        // 关掉联网开关后必须一个请求都不发（PRD §6）
        assert!(favicon_for_target(false, ItemKind::Url, "https://github.com").is_none());
        assert_eq!(
            favicon_for_target(true, ItemKind::Url, "https://github.com/a/b").as_deref(),
            Some("https://github.com/favicon.ico")
        );
        let urls = favicon_urls_for_target(true, ItemKind::Url, "https://github.com/a/b");
        assert_eq!(
            urls,
            vec![
                "https://github.com/favicon.ico".to_string(),
                "https://github.com/apple-touch-icon.png".to_string(),
            ]
        );
        // 非网址项目不抓 favicon
        assert!(favicon_for_target(true, ItemKind::App, r"C:\a.exe").is_none());
        // 不合法 URL 不抓
        assert!(favicon_for_target(true, ItemKind::Url, "not a url").is_none());
    }

    #[test]
    fn icon_request_derivation() {
        let mut item = Item::new("GitHub", ItemKind::Url, "https://github.com");
        assert_eq!(
            IconRequest::from_item(&item, 64),
            IconRequest::Favicon {
                host: "github.com".into(),
                pixels: 64
            }
        );

        item.custom_icon = Some("my.png".into());
        assert_eq!(
            IconRequest::from_item(&item, 64),
            IconRequest::Custom {
                file: "my.png".into(),
                pixels: 64
            },
            "自定义图标优先"
        );

        let uwp = Item::new("计算器", ItemKind::UwpApp, "Pkg_x!App");
        assert!(matches!(
            IconRequest::from_item(&uwp, 96),
            IconRequest::Uwp { pixels: 96, .. }
        ));

        let action = Item::new_system_action(SystemAction::LockScreen);
        assert_eq!(
            IconRequest::from_item(&action, 48),
            IconRequest::Builtin {
                name: "lock".into(),
                pixels: 48
            }
        );

        let settings = Item::new("蓝牙", ItemKind::ShellUri, "ms-settings:bluetooth");
        assert!(matches!(
            IconRequest::from_item(&settings, 48),
            IconRequest::Builtin { .. }
        ));

        let exe = Item::new("记事本", ItemKind::App, r"C:\notepad.exe");
        assert_eq!(
            IconRequest::from_item(&exe, 128),
            IconRequest::Path {
                path: r"C:\notepad.exe".into(),
                pixels: 128
            }
        );
    }

    #[test]
    fn cache_keys_are_distinct_per_size_and_kind() {
        let a = IconRequest::Path {
            path: "x".into(),
            pixels: 64,
        };
        let b = IconRequest::Path {
            path: "x".into(),
            pixels: 128,
        };
        let c = IconRequest::Custom {
            file: "x".into(),
            pixels: 64,
        };
        assert_ne!(a.cache_key(), b.cache_key());
        assert_ne!(a.cache_key(), c.cache_key());
    }

    #[test]
    fn bitmap_validates_buffer_length() {
        assert!(IconBitmap::new(2, 2, vec![0; 16]).is_some());
        assert!(IconBitmap::new(2, 2, vec![0; 15]).is_none());
        let solid = IconBitmap::solid(4, [1, 2, 3, 255]);
        assert_eq!(solid.rgba.len(), 4 * 4 * 4);
        assert_eq!(&solid.rgba[..4], &[1, 2, 3, 255]);
    }

    #[test]
    fn cache_evicts_least_recently_used() {
        let mut cache = IconCache::new(2);
        cache.insert("a".into(), IconBitmap::solid(1, [0; 4]));
        cache.insert("b".into(), IconBitmap::solid(1, [0; 4]));
        assert!(cache.get("a").is_some(), "访问 a 使其变为最近使用");
        cache.insert("c".into(), IconBitmap::solid(1, [0; 4]));
        assert_eq!(cache.len(), 2);
        assert!(cache.get("b").is_none(), "b 是最久未用，应被淘汰");
        assert!(cache.get("a").is_some());
        assert!(cache.get("c").is_some());
    }

    #[test]
    fn default_cache_capacity_is_2048() {
        let mut cache = IconCache::default();
        for i in 0..2100 {
            cache.insert(format!("k{i}"), IconBitmap::solid(1, [0; 4]));
        }
        assert_eq!(cache.len(), 2048);
        cache.clear();
        assert!(cache.is_empty());
    }
}
