// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 主题与设计令牌（PRD §5.7.1–5.7.3、§8.3）。
//!
//! 7 套主题沿用 macOS 版的 id 与配色：
//! `aurora / porcelain / graphite / glass / dune / indigo / bamboo`。
//! 其中 `glass`（晨雾）与 `aurora` 的“无垠·全透明”变体依赖窗口材质，
//! 材质不可用时按 [`BackdropMaterial`] 的降级链退到半透明纯色（PRD §5.7.2）。

use serde::{Deserialize, Serialize};

/// 设计令牌（PRD §8.3，4pt 基数）。
pub mod tokens {
    /// 间距基数
    pub const SPACING_UNIT: f32 = 4.0;
    /// 面板圆角
    pub const RADIUS_PANEL: f32 = 16.0;
    /// 单元格圆角
    pub const RADIUS_CELL: f32 = 10.0;
    /// 键帽圆角
    pub const RADIUS_KEYCAP: f32 = 5.0;
    /// 默认面板尺寸
    pub const PANEL_DEFAULT: (f32, f32) = (720.0, 460.0);
    /// 最小面板尺寸
    pub const PANEL_MIN: (f32, f32) = (420.0, 300.0);
    /// 面板内容区内边距（对齐 Swift `panelPadding`）
    pub const PANEL_PADDING: f32 = 14.0;
    /// 网格单元格间距（对齐 Swift `gridSpacing`）
    pub const GRID_GAP: f32 = 10.0;
    /// 自适应列宽摊回上限（Swift `adaptive maximum = min + 24`）
    pub const GRID_MAX_STRETCH: f32 = 24.0;
    /// 呼出动效时长（毫秒）
    pub const ANIM_SUMMON_MS: u64 = 100;
    /// 隐藏动效时长（毫秒）
    pub const ANIM_HIDE_MS: u64 = 120;
    /// 悬停动效时长（毫秒）
    pub const ANIM_HOVER_MS: u64 = 120;
    /// 贴边滑出动效时长（毫秒，PRD §5.3.6）
    pub const ANIM_EDGE_SLIDE_MS: u64 = 180;
}

/// 外观模式（PRD §5.7.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppearanceMode {
    /// 跟随系统深浅色
    #[default]
    System,
    Light,
    Dark,
}

/// 解析后的实际深浅色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

impl AppearanceMode {
    /// 结合系统当前深浅色求出实际外观。
    pub fn resolve(self, system_is_dark: bool) -> Appearance {
        match self {
            AppearanceMode::System => {
                if system_is_dark {
                    Appearance::Dark
                } else {
                    Appearance::Light
                }
            }
            AppearanceMode::Light => Appearance::Light,
            AppearanceMode::Dark => Appearance::Dark,
        }
    }
}

/// 窗口材质（PRD §5.7.2）。降级链见 [`BackdropMaterial::fallback_chain`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BackdropMaterial {
    /// 半透明纯色（永不缺席的兜底）
    #[default]
    SolidTranslucent,
    /// Win11 22621+：`DWMWA_SYSTEMBACKDROP_TYPE` = Mica
    Mica,
    /// Win11 22621+：MicaAlt
    MicaAlt,
    /// Win11 22621+：Acrylic
    Acrylic,
    /// Win11 22000：未文档化 `DWMWA_MICA_EFFECT`(1029)
    LegacyMica,
    /// Win10：未文档化 `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)`
    LegacyAcrylic,
}

impl BackdropMaterial {
    /// 从首选材质推导降级顺序，最后一项永远是纯色兜底。
    pub fn fallback_chain(self) -> Vec<BackdropMaterial> {
        use BackdropMaterial::*;
        match self {
            Mica => vec![Mica, LegacyMica, LegacyAcrylic, SolidTranslucent],
            MicaAlt => vec![MicaAlt, Mica, LegacyMica, LegacyAcrylic, SolidTranslucent],
            Acrylic => vec![Acrylic, LegacyAcrylic, Mica, SolidTranslucent],
            LegacyMica => vec![LegacyMica, LegacyAcrylic, SolidTranslucent],
            LegacyAcrylic => vec![LegacyAcrylic, SolidTranslucent],
            SolidTranslucent => vec![SolidTranslucent],
        }
    }

    /// 是否为未文档化实现（失败必须静默降级 + 写日志，PRD §5.6.2 / §5.7.2）。
    pub fn is_undocumented(self) -> bool {
        matches!(self, BackdropMaterial::LegacyMica | BackdropMaterial::LegacyAcrylic)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            BackdropMaterial::SolidTranslucent => "半透明纯色",
            BackdropMaterial::Mica => "Mica",
            BackdropMaterial::MicaAlt => "Mica Alt",
            BackdropMaterial::Acrylic => "Acrylic",
            BackdropMaterial::LegacyMica => "Mica（Win11 21H2 非公开）",
            BackdropMaterial::LegacyAcrylic => "毛玻璃（Win10 非公开）",
        }
    }
}

/// 主题标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeId {
    #[default]
    Aurora,
    Porcelain,
    Graphite,
    Glass,
    Dune,
    Indigo,
    Bamboo,
}

impl ThemeId {
    pub const ALL: &'static [ThemeId] = &[
        ThemeId::Aurora,
        ThemeId::Porcelain,
        ThemeId::Graphite,
        ThemeId::Glass,
        ThemeId::Dune,
        ThemeId::Indigo,
        ThemeId::Bamboo,
    ];

    /// 与 macOS 版一致的 id 字符串。
    pub fn slug(self) -> &'static str {
        match self {
            ThemeId::Aurora => "aurora",
            ThemeId::Porcelain => "porcelain",
            ThemeId::Graphite => "graphite",
            ThemeId::Glass => "glass",
            ThemeId::Dune => "dune",
            ThemeId::Indigo => "indigo",
            ThemeId::Bamboo => "bamboo",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ThemeId::Aurora => "极光",
            ThemeId::Porcelain => "白瓷",
            ThemeId::Graphite => "石墨",
            ThemeId::Glass => "晨雾",
            ThemeId::Dune => "沙丘",
            ThemeId::Indigo => "靛青",
            ThemeId::Bamboo => "竹青",
        }
    }

    /// 该主题是否依赖窗口材质（毛玻璃类）。
    pub fn wants_backdrop(self) -> bool {
        matches!(self, ThemeId::Glass | ThemeId::Aurora)
    }

    /// 主题的建议首选材质。
    pub fn preferred_material(self) -> BackdropMaterial {
        match self {
            ThemeId::Glass => BackdropMaterial::Acrylic,
            ThemeId::Aurora => BackdropMaterial::Mica,
            _ => BackdropMaterial::SolidTranslucent,
        }
    }

    pub fn from_slug(slug: &str) -> Option<ThemeId> {
        ThemeId::ALL.iter().copied().find(|t| t.slug() == slug)
    }
}

/// 一套配色。颜色为 `0xRRGGBB`，alpha 单列（便于不透明度滑杆叠加）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub panel_bg: u32,
    pub panel_bg_alpha: f32,
    pub panel_border: u32,
    pub cell_bg: u32,
    pub cell_hover: u32,
    pub cell_selected: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_disabled: u32,
    pub accent: u32,
    pub tab_active_bg: u32,
    pub tab_active_text: u32,
    pub tab_inactive_text: u32,
    pub search_bg: u32,
    pub separator: u32,
    pub danger: u32,
    pub placeholder_bg: u32,
}

/// 解析后的主题（配色 + 材质意图）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub id: ThemeId,
    pub appearance: Appearance,
    pub palette: Palette,
}

impl Theme {
    /// 取内置主题的配色。
    pub fn resolve(id: ThemeId, appearance: Appearance) -> Theme {
        Theme {
            id,
            appearance,
            palette: palette_for(id, appearance),
        }
    }
}

fn palette_for(id: ThemeId, appearance: Appearance) -> Palette {
    let dark = appearance == Appearance::Dark;
    match (id, dark) {
        (ThemeId::Aurora, false) => Palette {
            panel_bg: 0xF4F7FB,
            panel_bg_alpha: 0.92,
            panel_border: 0xD4DEEA,
            cell_bg: 0xFFFFFF,
            cell_hover: 0xE6EEF9,
            cell_selected: 0xD3E3F8,
            text_primary: 0x16202B,
            text_secondary: 0x5A6B7D,
            text_disabled: 0xA3AFBC,
            accent: 0x2F80ED,
            tab_active_bg: 0x2F80ED,
            tab_active_text: 0xFFFFFF,
            tab_inactive_text: 0x5A6B7D,
            search_bg: 0xFFFFFF,
            separator: 0xE1E8F0,
            danger: 0xD64545,
            placeholder_bg: 0xC9DAF2,
        },
        (ThemeId::Aurora, true) => Palette {
            panel_bg: 0x141A22,
            panel_bg_alpha: 0.90,
            panel_border: 0x2A3542,
            cell_bg: 0x1D2530,
            cell_hover: 0x27333F,
            cell_selected: 0x2F4358,
            text_primary: 0xEAF0F7,
            text_secondary: 0x9AAABB,
            text_disabled: 0x5E6C7A,
            accent: 0x58A6FF,
            tab_active_bg: 0x2F6FEB,
            tab_active_text: 0xFFFFFF,
            tab_inactive_text: 0x9AAABB,
            search_bg: 0x1D2530,
            separator: 0x2A3542,
            danger: 0xF06B6B,
            placeholder_bg: 0x30465C,
        },
        (ThemeId::Porcelain, false) => Palette {
            panel_bg: 0xFBFBFC,
            panel_bg_alpha: 0.95,
            panel_border: 0xE3E3E6,
            cell_bg: 0xFFFFFF,
            cell_hover: 0xF0F0F2,
            cell_selected: 0xE4E4E8,
            text_primary: 0x1B1B1D,
            text_secondary: 0x646468,
            text_disabled: 0xAAAAAE,
            accent: 0x3A6EA5,
            tab_active_bg: 0x1B1B1D,
            tab_active_text: 0xFFFFFF,
            tab_inactive_text: 0x646468,
            search_bg: 0xFFFFFF,
            separator: 0xEAEAEC,
            danger: 0xC94F4F,
            placeholder_bg: 0xDCDCE0,
        },
        (ThemeId::Porcelain, true) => Palette {
            panel_bg: 0x1C1C1E,
            panel_bg_alpha: 0.94,
            panel_border: 0x2E2E31,
            cell_bg: 0x252528,
            cell_hover: 0x303034,
            cell_selected: 0x3A3A3F,
            text_primary: 0xF2F2F4,
            text_secondary: 0x9E9EA4,
            text_disabled: 0x63636A,
            accent: 0x6BA3DC,
            tab_active_bg: 0xF2F2F4,
            tab_active_text: 0x1C1C1E,
            tab_inactive_text: 0x9E9EA4,
            search_bg: 0x252528,
            separator: 0x2E2E31,
            danger: 0xE96E6E,
            placeholder_bg: 0x3F3F45,
        },
        (ThemeId::Graphite, false) => Palette {
            panel_bg: 0xEDEEF0,
            panel_bg_alpha: 0.95,
            panel_border: 0xD2D4D8,
            cell_bg: 0xF9FAFB,
            cell_hover: 0xE1E3E7,
            cell_selected: 0xCFD2D8,
            text_primary: 0x22242A,
            text_secondary: 0x5B5F68,
            text_disabled: 0x9DA1A9,
            accent: 0x4E5560,
            tab_active_bg: 0x4E5560,
            tab_active_text: 0xFFFFFF,
            tab_inactive_text: 0x5B5F68,
            search_bg: 0xF7F8F9,
            separator: 0xDCDEE2,
            danger: 0xB84A4A,
            placeholder_bg: 0xC7CAD1,
        },
        (ThemeId::Graphite, true) => Palette {
            panel_bg: 0x181A1D,
            panel_bg_alpha: 0.93,
            panel_border: 0x292C31,
            cell_bg: 0x212428,
            cell_hover: 0x2B2F35,
            cell_selected: 0x373C44,
            text_primary: 0xE8EAED,
            text_secondary: 0x969BA4,
            text_disabled: 0x5C6169,
            accent: 0x8B95A3,
            tab_active_bg: 0x3C424B,
            tab_active_text: 0xE8EAED,
            tab_inactive_text: 0x969BA4,
            search_bg: 0x212428,
            separator: 0x292C31,
            danger: 0xDD6767,
            placeholder_bg: 0x3A4048,
        },
        (ThemeId::Glass, false) => Palette {
            panel_bg: 0xF7F9FC,
            panel_bg_alpha: 0.62,
            panel_border: 0xFFFFFF,
            cell_bg: 0xFFFFFF,
            cell_hover: 0xEDF3FA,
            cell_selected: 0xDDE9F7,
            text_primary: 0x1A2430,
            text_secondary: 0x53616F,
            text_disabled: 0x98A4B0,
            accent: 0x3E8DDD,
            tab_active_bg: 0xFFFFFF,
            tab_active_text: 0x1A2430,
            tab_inactive_text: 0x53616F,
            search_bg: 0xFFFFFF,
            separator: 0xE6EDF5,
            danger: 0xCE5252,
            placeholder_bg: 0xCEDDEF,
        },
        (ThemeId::Glass, true) => Palette {
            panel_bg: 0x101720,
            panel_bg_alpha: 0.60,
            panel_border: 0x33404F,
            cell_bg: 0x1A222C,
            cell_hover: 0x243040,
            cell_selected: 0x2E3F52,
            text_primary: 0xEDF2F8,
            text_secondary: 0x93A2B2,
            text_disabled: 0x5A6775,
            accent: 0x62AEF0,
            tab_active_bg: 0x2A3A4C,
            tab_active_text: 0xEDF2F8,
            tab_inactive_text: 0x93A2B2,
            search_bg: 0x1A222C,
            separator: 0x2A3542,
            danger: 0xEE7070,
            placeholder_bg: 0x2F4256,
        },
        (ThemeId::Dune, false) => Palette {
            panel_bg: 0xFAF5EC,
            panel_bg_alpha: 0.94,
            panel_border: 0xE6DAC5,
            cell_bg: 0xFFFDF8,
            cell_hover: 0xF2E9D8,
            cell_selected: 0xE8D9BE,
            text_primary: 0x33291B,
            text_secondary: 0x6E6152,
            text_disabled: 0xADA089,
            accent: 0xC08A34,
            tab_active_bg: 0xC08A34,
            tab_active_text: 0xFFFDF8,
            tab_inactive_text: 0x6E6152,
            search_bg: 0xFFFDF8,
            separator: 0xEEE4D3,
            danger: 0xC2543E,
            placeholder_bg: 0xDFCEB0,
        },
        (ThemeId::Dune, true) => Palette {
            panel_bg: 0x1F1A13,
            panel_bg_alpha: 0.93,
            panel_border: 0x342C20,
            cell_bg: 0x29231A,
            cell_hover: 0x352D21,
            cell_selected: 0x453A28,
            text_primary: 0xF3EADB,
            text_secondary: 0xA9997F,
            text_disabled: 0x6D6252,
            accent: 0xE0AE58,
            tab_active_bg: 0x8A6526,
            tab_active_text: 0xFFF6E6,
            tab_inactive_text: 0xA9997F,
            search_bg: 0x29231A,
            separator: 0x342C20,
            danger: 0xE1795E,
            placeholder_bg: 0x4B3F2B,
        },
        (ThemeId::Indigo, false) => Palette {
            panel_bg: 0xF2F3FB,
            panel_bg_alpha: 0.94,
            panel_border: 0xD5D8EF,
            cell_bg: 0xFFFFFF,
            cell_hover: 0xE6E8F8,
            cell_selected: 0xD6DAF4,
            text_primary: 0x1B1E3A,
            text_secondary: 0x545A80,
            text_disabled: 0x9EA3C0,
            accent: 0x4B4FD1,
            tab_active_bg: 0x4B4FD1,
            tab_active_text: 0xFFFFFF,
            tab_inactive_text: 0x545A80,
            search_bg: 0xFFFFFF,
            separator: 0xE2E4F4,
            danger: 0xCB4B6B,
            placeholder_bg: 0xC7CCEE,
        },
        (ThemeId::Indigo, true) => Palette {
            panel_bg: 0x14162B,
            panel_bg_alpha: 0.92,
            panel_border: 0x272A46,
            cell_bg: 0x1D203A,
            cell_hover: 0x272B4A,
            cell_selected: 0x33385E,
            text_primary: 0xE9EAF8,
            text_secondary: 0x9599C4,
            text_disabled: 0x5C608A,
            accent: 0x8288F0,
            tab_active_bg: 0x3B41B0,
            tab_active_text: 0xFFFFFF,
            tab_inactive_text: 0x9599C4,
            search_bg: 0x1D203A,
            separator: 0x272A46,
            danger: 0xE96C8A,
            placeholder_bg: 0x363B66,
        },
        (ThemeId::Bamboo, false) => Palette {
            panel_bg: 0xF1F7F1,
            panel_bg_alpha: 0.94,
            panel_border: 0xD3E4D3,
            cell_bg: 0xFDFFFD,
            cell_hover: 0xE4F0E4,
            cell_selected: 0xCFE5CF,
            text_primary: 0x18281C,
            text_secondary: 0x4F6553,
            text_disabled: 0x9BAE9F,
            accent: 0x3E8E5A,
            tab_active_bg: 0x3E8E5A,
            tab_active_text: 0xFFFFFF,
            tab_inactive_text: 0x4F6553,
            search_bg: 0xFDFFFD,
            separator: 0xE0EDE0,
            danger: 0xBF5040,
            placeholder_bg: 0xC4DEC6,
        },
        (ThemeId::Bamboo, true) => Palette {
            panel_bg: 0x121B15,
            panel_bg_alpha: 0.92,
            panel_border: 0x24322A,
            cell_bg: 0x1A241D,
            cell_hover: 0x233028,
            cell_selected: 0x2E4136,
            text_primary: 0xE7F2E9,
            text_secondary: 0x93A897,
            text_disabled: 0x5A6C5F,
            accent: 0x63C289,
            tab_active_bg: 0x2E6B45,
            tab_active_text: 0xFFFFFF,
            tab_inactive_text: 0x93A897,
            search_bg: 0x1A241D,
            separator: 0x24322A,
            danger: 0xE0715C,
            placeholder_bg: 0x33473A,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seven_builtin_themes_with_macos_slugs() {
        assert_eq!(ThemeId::ALL.len(), 7);
        let slugs: Vec<&str> = ThemeId::ALL.iter().map(|t| t.slug()).collect();
        assert_eq!(
            slugs,
            vec![
                "aurora", "porcelain", "graphite", "glass", "dune", "indigo", "bamboo"
            ]
        );
        for slug in slugs {
            assert_eq!(ThemeId::from_slug(slug).map(|t| t.slug()), Some(slug));
        }
    }

    #[test]
    fn every_theme_resolves_in_both_appearances() {
        for id in ThemeId::ALL {
            for appearance in [Appearance::Light, Appearance::Dark] {
                let theme = Theme::resolve(*id, appearance);
                assert_eq!(theme.id, *id);
                assert!(theme.palette.panel_bg_alpha > 0.0);
                assert!(theme.palette.panel_bg_alpha <= 1.0);
                // 深浅色必须真的不同，避免复制粘贴漏改
                assert_ne!(
                    theme.palette.text_primary,
                    palette_for(*id, opposite(appearance)).text_primary
                );
            }
        }
    }

    fn opposite(a: Appearance) -> Appearance {
        match a {
            Appearance::Light => Appearance::Dark,
            Appearance::Dark => Appearance::Light,
        }
    }

    #[test]
    fn appearance_mode_follows_system() {
        assert_eq!(AppearanceMode::System.resolve(true), Appearance::Dark);
        assert_eq!(AppearanceMode::System.resolve(false), Appearance::Light);
        assert_eq!(AppearanceMode::Dark.resolve(false), Appearance::Dark);
        assert_eq!(AppearanceMode::Light.resolve(true), Appearance::Light);
    }

    #[test]
    fn backdrop_fallback_always_ends_in_solid() {
        for m in [
            BackdropMaterial::Mica,
            BackdropMaterial::MicaAlt,
            BackdropMaterial::Acrylic,
            BackdropMaterial::LegacyMica,
            BackdropMaterial::LegacyAcrylic,
            BackdropMaterial::SolidTranslucent,
        ] {
            let chain = m.fallback_chain();
            assert_eq!(chain[0], m);
            assert_eq!(*chain.last().unwrap(), BackdropMaterial::SolidTranslucent);
        }
    }

    #[test]
    fn undocumented_materials_are_flagged() {
        assert!(BackdropMaterial::LegacyAcrylic.is_undocumented());
        assert!(BackdropMaterial::LegacyMica.is_undocumented());
        assert!(!BackdropMaterial::Mica.is_undocumented());
        assert!(!BackdropMaterial::SolidTranslucent.is_undocumented());
    }

    #[test]
    fn design_tokens_match_prd() {
        assert_eq!(tokens::RADIUS_PANEL, 16.0);
        assert_eq!(tokens::RADIUS_CELL, 10.0);
        assert_eq!(tokens::RADIUS_KEYCAP, 5.0);
        assert_eq!(tokens::PANEL_DEFAULT, (720.0, 460.0));
        assert_eq!(tokens::PANEL_MIN, (420.0, 300.0));
        assert!(tokens::ANIM_SUMMON_MS<=120);
        assert_eq!(tokens::ANIM_HIDE_MS, 120);
    }
}
