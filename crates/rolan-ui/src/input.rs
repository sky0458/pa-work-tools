//! 搜索框的输入法支持（中文输入必需）。
//!
//! GPUI 通过 [`EntityInputHandler`] 与平台输入法交互（Windows 的 TSF / macOS 的
//! `NSTextInputClient`），全部偏移都是 **UTF-16**。这里只做"转发 + 坐标换算"，
//! 真正的文本模型在 [`rolan_core::textinput::SearchInput`]，因此编辑与换算逻辑
//! 有完整单测覆盖（见 `rolan-core/src/textinput.rs`）。

use std::ops::Range;

use gpui::{
    Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, px,
};

use crate::app::RolanApp;

impl EntityInputHandler for RolanApp {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let input = self.session.input();
        let bytes = input.utf16_range_to_bytes(range_utf16.clone());
        let actual = input.byte_range_to_utf16(bytes.clone());
        if actual != range_utf16 {
            // 请求区间落在字符中间时，告知平台实际取到的范围
            *adjusted_range = Some(actual);
        }
        Some(input.slice(bytes).to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let input = self.session.input();
        let selection = input.byte_range_to_utf16(input.selection());
        Some(UTF16Selection {
            range: selection,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let input = self.session.input();
        input.marked().map(|range| input.byte_range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.session.input_mut().unmark();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bytes = range_utf16.map(|r| self.session.input().utf16_range_to_bytes(r));
        self.session.input_mut().replace(bytes, text);
        self.refresh_search();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bytes = range_utf16.map(|r| self.session.input().utf16_range_to_bytes(r));
        self.session
            .input_mut()
            .replace_and_mark(bytes, new_text, new_selected_range_utf16);
        // 组字期间也实时刷新结果，这样"输入拼音看候选"和"看搜索结果"是同步的
        self.refresh_search();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // 输入法候选窗要贴着插入符。这里用等宽近似估算，够用且不需要测量文本。
        let input = self.session.input();
        let start = input.byte_to_utf16(input.selection().start).min(range_utf16.start);
        let advance = f32::from(caret_advance());
        Some(Bounds {
            origin: Point {
                x: element_bounds.origin.x + px(start as f32 * advance),
                y: element_bounds.origin.y,
            },
            size: gpui::size(px(advance.max(1.0)), element_bounds.size.height),
        })
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        // 搜索框是单行且不支持鼠标选字，直接返回光标位置
        let input = self.session.input();
        Some(input.byte_to_utf16(input.cursor()))
    }
}

/// 插入符位置估算用的单字符步进（DIP）。
///
/// 13px 字号下等宽近似值；只用于候选窗定位，偏差几像素不影响可用性。
pub fn caret_advance() -> Pixels {
    px(7.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_core::textinput::SearchInput;

    #[test]
    fn caret_advance_is_positive() {
        assert!(f32::from(caret_advance()) > 0.0);
    }

    #[test]
    fn utf16_bridge_matches_core_model() {
        // 这里只做转发，真正的换算逻辑由 core 保证；本测试固定住契约
        let input = SearchInput::new("微信a");
        assert_eq!(input.utf16_range_to_bytes(0..2), 0..6);
        assert_eq!(input.byte_range_to_utf16(0..6), 0..2);
        assert_eq!(input.byte_to_utf16(input.cursor()), 3);
    }
}
