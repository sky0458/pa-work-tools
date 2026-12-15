//! 内置图标集（PRD §5.2.3）。
//!
//! 系统操作类项目**自带一套矢量图标**，不依赖 Segoe Fluent Icons（Win11 才有）
//! 也不依赖 Segoe MDL2（Win10 才全），避免双字体分支。
//!
//! 图标以 SVG 源码内联在二进制里，通过 [`RolanAssets`] 暴露给 GPUI 的 `svg()` 元素。

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

/// 一个内置图标：`(名字, SVG 源码)`。
///
/// 全部使用 `stroke="currentColor"`，由 GPUI 的 `text_color` 决定实际颜色。
const ICONS: &[(&str, &str)] = &[
    ("lock", r#"<path d="M6 11V8a6 6 0 0 1 12 0v3"/><rect x="4" y="11" width="16" height="10" rx="2"/>"#),
    ("moon", r#"<path d="M20 14.5A8.5 8.5 0 1 1 9.5 4a7 7 0 0 0 10.5 10.5z"/>"#),
    ("snowflake", r#"<path d="M12 3v18M4.5 7.5l15 9M19.5 7.5l-15 9"/>"#),
    ("monitor-off", r#"<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4M4 4l16 12"/>"#),
    ("restart", r#"<path d="M21 12a9 9 0 1 1-3-6.7"/><path d="M21 4v5h-5"/>"#),
    ("power", r#"<path d="M12 3v9"/><path d="M6.3 6.3a8 8 0 1 0 11.4 0"/>"#),
    ("logout", r#"<path d="M14 4h4a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-4"/><path d="M10 8l-4 4 4 4M6 12h9"/>"#),
    ("trash", r#"<path d="M4 7h16M9 7V5h6v2M6 7l1 13h10l1-13"/>"#),
    ("volume-mute", r#"<path d="M4 9h3l4-4v14l-4-4H4z"/><path d="M15 9l6 6M21 9l-6 6"/>"#),
    ("contrast", r#"<circle cx="12" cy="12" r="9"/><path d="M12 3v18a9 9 0 0 0 0-18z"/>"#),
    ("screensaver", r#"<rect x="3" y="4" width="18" height="14" rx="2"/><path d="M8 21h8"/>"#),
    ("desktop", r#"<rect x="3" y="5" width="18" height="11" rx="2"/><path d="M3 20h18"/>"#),
    ("crop", r#"<path d="M6 3v13a2 2 0 0 0 2 2h13"/><path d="M3 6h13a2 2 0 0 1 2 2v13"/>"#),
    ("clipboard", r#"<rect x="7" y="4" width="10" height="16" rx="2"/><path d="M9 4V3h6v1"/>"#),
    ("terminal", r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 9l3 3-3 3M13 15h4"/>"#),
    ("activity", r#"<path d="M3 12h4l3-7 4 14 3-7h4"/>"#),
    ("gear", r#"<circle cx="12" cy="12" r="3"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1"/>"#),
    ("settings", r#"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3"/>"#),
    ("globe", r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18a14 14 0 0 1 0-18z"/>"#),
    ("folder", r#"<path d="M3 7h6l2 2h10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#),
    ("file", r#"<path d="M6 3h7l5 5v13H6z"/><path d="M13 3v5h5"/>"#),
    ("app", r#"<rect x="4" y="4" width="7" height="7" rx="1"/><rect x="13" y="4" width="7" height="7" rx="1"/><rect x="4" y="13" width="7" height="7" rx="1"/><rect x="13" y="13" width="7" height="7" rx="1"/>"#),
    ("script", r#"<path d="M8 4h9a2 2 0 0 1 2 2v14H8z"/><path d="M8 4a2 2 0 0 0-2 2v12"/><path d="M11 9h5M11 13h5"/>"#),
    ("store", r#"<path d="M4 8h16l-1.5 12h-13z"/><path d="M9 8V6a3 3 0 0 1 6 0v2"/>"#),
    ("search", r#"<circle cx="11" cy="11" r="6"/><path d="M20 20l-4.5-4.5"/>"#),
    ("plus", r#"<path d="M12 5v14M5 12h14"/>"#),
    ("close", r#"<path d="M6 6l12 12M18 6L6 18"/>"#),
    ("warning", r#"<path d="M12 4l9 16H3z"/><path d="M12 10v4M12 17h.01"/>"#),
    ("broken-link", r#"<path d="M9 15l-2 2a3.5 3.5 0 0 1-5-5l2-2"/><path d="M15 9l2-2a3.5 3.5 0 0 1 5 5l-2 2"/><path d="M8 8l8 8"/>"#),
    ("pin", r#"<path d="M12 17v5"/><path d="M9 3h6l1 7h3l-5 5H10L5 10h3z"/>"#),
    ("pin-fill", r#"<path d="M12 17v5"/><path d="M9 3h6l1 7h3l-5 5H10L5 10h3z" fill="currentColor"/>"#),
    ("paint", r#"<path d="M12 3a9 9 0 0 1 0 18h-1a2 2 0 0 1 0-4h1a5 5 0 1 0-4.5-7"/><circle cx="7.5" cy="10.5" r="1.2" fill="currentColor"/>"#),
    ("keyboard", r#"<rect x="3" y="6" width="18" height="12" rx="2"/><path d="M7 10h.01M11 10h.01M15 10h.01M7 14h10"/>"#),
    ("info", r#"<circle cx="12" cy="12" r="9"/><path d="M12 10v6M12 7h.01"/>"#),
];

/// 内置图标的资源前缀。
pub const ICON_PREFIX: &str = "icons/";

/// 全部内置图标名。
pub fn icon_names() -> Vec<&'static str> {
    ICONS.iter().map(|(name, _)| *name).collect()
}

/// 某个图标的资源路径，直接传给 `gpui::svg().path(..)`。
pub fn icon_path(name: &str) -> SharedString {
    SharedString::from(format!("{ICON_PREFIX}{name}.svg"))
}

/// 项目类型对应的兜底图标名。
pub fn fallback_icon_for(kind: rolan_core::model::ItemKind) -> &'static str {
    use rolan_core::model::ItemKind;
    match kind {
        ItemKind::App => "app",
        ItemKind::UwpApp => "store",
        ItemKind::File => "file",
        ItemKind::Folder => "folder",
        ItemKind::Url => "globe",
        ItemKind::Script => "script",
        ItemKind::SystemAction => "gear",
        ItemKind::ShellUri => "settings",
    }
}

fn wrap_svg(body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
    )
}

/// GPUI 资源源：把内置图标暴露成 `icons/<name>.svg`。
#[derive(Debug, Clone, Copy, Default)]
pub struct RolanAssets;

impl AssetSource for RolanAssets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let Some(name) = path
            .strip_prefix(ICON_PREFIX)
            .and_then(|p| p.strip_suffix(".svg"))
        else {
            return Ok(None);
        };
        let Some((_, body)) = ICONS.iter().find(|(n, _)| *n == name) else {
            return Ok(None);
        };
        Ok(Some(Cow::Owned(wrap_svg(body).into_bytes())))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        if !ICON_PREFIX.starts_with(path) && !path.is_empty() {
            return Ok(Vec::new());
        }
        Ok(ICONS.iter().map(|(name, _)| icon_path(name)).collect())
    }
}

/// 无图标时的占位首字母（如“微”、“V”）。
pub fn initial_of(name: &str) -> String {
    name.chars()
        .find(|c| !c.is_whitespace())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_core::model::{ItemKind, SystemAction};

    #[test]
    fn every_system_action_has_a_builtin_icon() {
        // PRD §5.6 的每一项都必须有自带图标，否则会退回字体依赖
        let names = icon_names();
        for action in SystemAction::ALL {
            assert!(
                names.contains(&action.icon_name()),
                "缺少系统操作图标：{}",
                action.icon_name()
            );
        }
    }

    #[test]
    fn every_item_kind_has_a_fallback_icon() {
        let names = icon_names();
        for kind in [
            ItemKind::App,
            ItemKind::UwpApp,
            ItemKind::File,
            ItemKind::Folder,
            ItemKind::Url,
            ItemKind::Script,
            ItemKind::SystemAction,
            ItemKind::ShellUri,
        ] {
            assert!(names.contains(&fallback_icon_for(kind)), "{kind:?}");
        }
    }

    #[test]
    fn assets_load_known_icons_as_valid_svg() {
        let assets = RolanAssets;
        for name in icon_names() {
            let bytes = assets
                .load(&icon_path(name))
                .unwrap()
                .unwrap_or_else(|| panic!("{name} 应可加载"));
            let text = String::from_utf8(bytes.to_vec()).unwrap();
            assert!(text.starts_with("<svg"), "{name}: {text}");
            assert!(text.ends_with("</svg>"), "{name}");
            assert!(text.contains("currentColor"), "{name} 应可跟随文字色");
        }
    }

    #[test]
    fn assets_reject_unknown_paths() {
        let assets = RolanAssets;
        assert!(assets.load("icons/nope.svg").unwrap().is_none());
        assert!(assets.load("other/lock.svg").unwrap().is_none());
        assert!(assets.load("lock").unwrap().is_none());
    }

    #[test]
    fn assets_list_returns_all_icons() {
        let listed = RolanAssets.list("").unwrap();
        assert_eq!(listed.len(), icon_names().len());
        assert!(listed.iter().any(|p| p.as_ref() == "icons/lock.svg"));
    }

    #[test]
    fn icon_names_are_unique() {
        let mut names = icon_names();
        let before = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(before, names.len(), "内置图标名不应重复");
    }

    #[test]
    fn initial_letter_placeholder() {
        assert_eq!(initial_of("微信"), "微");
        assert_eq!(initial_of("visual studio"), "V");
        assert_eq!(initial_of("  spaced"), "S");
        assert_eq!(initial_of(""), "?");
    }
}
