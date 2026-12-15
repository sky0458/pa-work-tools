// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 把 `rolan-core` 的配色与设计令牌翻译成 GPUI 的类型（PRD §5.7、§8.3）。

use gpui::{Hsla, Pixels, Rgba, px, rgb};
use rolan_core::model::{
    Appearance, AppearanceSettings, IconSize, NamePosition, Palette, Theme, ThemeId, tokens,
};

/// 面板运行时用到的全部视觉参数。
#[derive(Debug, Clone, Copy)]
pub struct UiTheme {
    pub id: ThemeId,
    pub appearance: Appearance,
    pub palette: Palette,
    /// 面板背景不透明度（60%–100%）
    pub opacity: f32,
    pub icon_size: IconSize,
    pub name_position: NamePosition,
}

impl UiTheme {
    /// 由设置 + 系统深浅色解析出当前主题。
    pub fn resolve(settings: &AppearanceSettings, system_is_dark: bool) -> UiTheme {
        let appearance = settings.mode.resolve(system_is_dark);
        let theme = Theme::resolve(settings.theme, appearance);
        let mut palette=theme.palette;
        if let Some(color)=settings.accent_override.as_ref().and_then(|s|u32::from_str_radix(s.trim_start_matches('#'),16).ok()).filter(|c|*c<=0xffffff){palette.accent=color;}
        UiTheme {
            id: theme.id,
            appearance,
            palette,
            opacity: settings.clamped_opacity(),
            icon_size: settings.icon_size,
            name_position: settings.name_position,
        }
    }

    pub fn is_dark(&self) -> bool {
        self.appearance == Appearance::Dark
    }

    /// 面板底色。不透明度只作用于此背景，一次应用，不叠乘调色板值。
    pub fn panel_bg(&self) -> Hsla {
        argb(self.palette.panel_bg, self.opacity)
    }

    pub fn panel_border(&self) -> Hsla {
        argb(self.palette.panel_border, 0.7)
    }

    pub fn cell_bg(&self) -> Hsla {
        argb(self.palette.cell_bg, 0.0_f32.max(0.55))
    }

    pub fn cell_hover(&self) -> Hsla {
        solid(self.palette.cell_hover)
    }

    pub fn cell_selected(&self) -> Hsla {
        solid(self.palette.cell_selected)
    }

    pub fn text_primary(&self) -> Hsla {
        solid(self.palette.text_primary)
    }

    pub fn text_secondary(&self) -> Hsla {
        solid(self.palette.text_secondary)
    }

    pub fn text_disabled(&self) -> Hsla {
        solid(self.palette.text_disabled)
    }

    pub fn accent(&self) -> Hsla {
        solid(self.palette.accent)
    }

    pub fn tab_active_bg(&self) -> Hsla {
        solid(self.palette.tab_active_bg)
    }

    pub fn tab_active_text(&self) -> Hsla {
        solid(self.palette.tab_active_text)
    }

    pub fn tab_inactive_text(&self) -> Hsla {
        solid(self.palette.tab_inactive_text)
    }

    pub fn search_bg(&self) -> Hsla {
        solid(self.palette.search_bg)
    }

    pub fn separator(&self) -> Hsla {
        solid(self.palette.separator)
    }

    pub fn danger(&self) -> Hsla {
        solid(self.palette.danger)
    }

    /// 拖拽排序时的占位符底色。
    pub fn placeholder(&self) -> Hsla {
        argb(self.palette.placeholder_bg, 0.55)
    }

    /// 框选矩形填充色。
    pub fn marquee_fill(&self) -> Hsla {
        argb(self.palette.accent, 0.18)
    }

    /// 框选矩形边框色。
    pub fn marquee_border(&self) -> Hsla {
        argb(self.palette.accent, 0.8)
    }

    /// 图标边长（DIP）。
    pub fn icon_dip(&self) -> Pixels {
        px(self.icon_size.dip())
    }

    /// 单元格最小尺寸（DIP）。名称在右侧时更宽更矮。
    ///
    /// 对齐 Swift `ItemGridView.cellSize`：below 用 `max(78, icon+34)`。
    pub fn cell_size(&self) -> (Pixels, Pixels) {
        let icon = self.icon_size.dip();
        match self.name_position {
            NamePosition::Below => (px((icon + 34.0).max(78.0)), px(icon + 40.0)),
            NamePosition::Right => (px(icon + 108.0), px(icon + 14.0)),
            NamePosition::Hidden => (px(icon + 18.0), px(icon + 18.0)),
        }
    }

    /// 选中态：强调色 14% 填充。
    pub fn cell_selected_fill(&self) -> Hsla {
        argb(self.palette.accent, 0.14)
    }

    /// 排序占位符：强调色 10% 填充。
    pub fn reorder_placeholder_fill(&self) -> Hsla {
        argb(self.palette.accent, 0.10)
    }
}

/// 4pt 基数间距。
pub fn space(units: f32) -> Pixels {
    px(tokens::SPACING_UNIT * units)
}

/// 面板圆角。
pub fn radius_panel() -> Pixels {
    px(tokens::RADIUS_PANEL)
}

/// 单元格圆角。
pub fn radius_cell() -> Pixels {
    px(tokens::RADIUS_CELL)
}

/// 键帽圆角。
pub fn radius_keycap() -> Pixels {
    px(tokens::RADIUS_KEYCAP)
}

/// `0xRRGGBB` → 不透明色。
pub fn solid(color: u32) -> Hsla {
    rgb(color).into()
}

/// `0xRRGGBB` + alpha → 半透明色。
///
/// GPUI 的 [`rgba`] 接受 **`0xRRGGBBAA`**（不是 Windows 常见的 `0xAARRGGBB`）。
pub fn argb(color: u32, alpha: f32) -> Hsla {
    let a = alpha.clamp(0.0, 1.0);
    // 直接构造 Rgba，避免对字节序的二次依赖
    let r = ((color >> 16) & 0xFF) as f32 / 255.0;
    let g = ((color >> 8) & 0xFF) as f32 / 255.0;
    let b = (color & 0xFF) as f32 / 255.0;
    Rgba { r, g, b, a }.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_core::model::AppearanceMode;

    #[test]
    fn resolve_follows_system_appearance() {
        let mut settings = AppearanceSettings::default();
        settings.mode = AppearanceMode::System;
        assert!(UiTheme::resolve(&settings, true).is_dark());
        assert!(!UiTheme::resolve(&settings, false).is_dark());
        settings.mode = AppearanceMode::Dark;
        assert!(UiTheme::resolve(&settings, false).is_dark());
    }

    #[test]
    fn opacity_is_clamped_into_panel_background_alpha() {
        let mut settings = AppearanceSettings::default();
        settings.opacity = 0.1; // 低于下限
        let theme = UiTheme::resolve(&settings, false);
        assert_eq!(theme.opacity, AppearanceSettings::OPACITY_MIN);
        let bg = theme.panel_bg();
        assert!(bg.a > 0.0 && bg.a < 1.0, "{bg:?}");
    }

    #[test]
    fn cell_size_changes_with_icon_size_and_name_position() {
        let mut settings = AppearanceSettings::default();
        settings.icon_size = IconSize::Small;
        settings.name_position = NamePosition::Below;
        let small = UiTheme::resolve(&settings, false).cell_size();
        // small icon 36 → max(78, 70)=78
        assert_eq!(small.0, px(78.0));

        settings.icon_size = IconSize::Medium;
        let medium = UiTheme::resolve(&settings, false).cell_size();
        // medium 48 → max(78, 82)=82
        assert_eq!(medium.0, px(82.0));
        assert_eq!(medium.1, px(88.0));

        settings.icon_size = IconSize::Large;
        let large = UiTheme::resolve(&settings, false).cell_size();
        assert!(large.0 > medium.0);
        assert!(large.1 > medium.1);

        settings.name_position = NamePosition::Right;
        let right = UiTheme::resolve(&settings, false).cell_size();
        assert!(right.0 > large.0, "名称在右侧时更宽");
        assert!(right.1 < large.1, "名称在右侧时更矮");

        settings.name_position = NamePosition::Hidden;
        let hidden = UiTheme::resolve(&settings, false).cell_size();
        assert!(hidden.0 < right.0);
    }

    #[test]
    fn default_720_panel_justifies_without_overflow() {
        use rolan_core::model::tokens;
        use rolan_core::reorder::GridMetrics;
        let mut settings = AppearanceSettings::default();
        settings.icon_size = IconSize::Medium;
        settings.name_position = NamePosition::Below;
        let (cw, ch) = UiTheme::resolve(&settings, false).cell_size();
        let m = GridMetrics::justified(
            tokens::PANEL_DEFAULT.0,
            f32::from(cw),
            f32::from(ch),
            tokens::GRID_GAP,
            tokens::PANEL_PADDING,
            tokens::GRID_MAX_STRETCH,
        );
        assert!(m.columns >= 1);
        let usable = tokens::PANEL_DEFAULT.0 - tokens::PANEL_PADDING * 2.0;
        let used = m.columns as f32 * m.cell_width + (m.columns - 1) as f32 * m.gap_x;
        assert!(used <= usable + 0.01, "used={used} usable={usable}");
    }

    #[test]
    fn argb_encodes_alpha_channel() {
        let opaque = argb(0x112233, 1.0);
        assert!((opaque.a - 1.0).abs() < 0.01);
        let half = argb(0x112233, 0.5);
        assert!((half.a - 0.5).abs() < 0.02, "{half:?}");
        // 越界值被钳制
        assert!((argb(0x112233, 5.0).a - 1.0).abs() < 0.01);
        assert!(argb(0x112233, -1.0).a.abs() < 0.01);
    }

    #[test]
    fn design_token_helpers_use_4pt_base() {
        assert_eq!(space(1.0), px(4.0));
        assert_eq!(space(3.0), px(12.0));
        assert_eq!(radius_panel(), px(16.0));
        assert_eq!(radius_cell(), px(10.0));
        assert_eq!(radius_keycap(), px(5.0));
    }

    #[test]
    fn every_theme_produces_distinct_light_and_dark_backgrounds() {
        let mut settings = AppearanceSettings::default();
        for id in ThemeId::ALL {
            settings.theme = *id;
            let light = UiTheme::resolve(&settings, false).panel_bg();
            let dark = UiTheme::resolve(&settings, true).panel_bg();
            assert_ne!(light, dark, "{}", id.slug());
        }
    }
}
