//! 搜索框的输入法支持（中文输入必需）。
//!
//! GPUI 通过 [`EntityInputHandler`] 与平台输入法交互（Windows 的 TSF / macOS 的
//! `NSTextInputClient`），全部偏移都是 **UTF-16**。这里只做"转发 + 坐标换算"，
//! 真正的文本模型在 [`rolan_core::textinput::SearchInput`]，因此编辑与换算逻辑
//! 有完整单测覆盖（见 `rolan-core/src/textinput.rs`）。

use std::ops::Range;

use gpui::{
    Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window,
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
            reversed: !input.selection().is_empty() && self.search_gesture.cursor(input) == input.selection().start,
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
        self.search_gesture.reset();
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
        // 组字期间实时刷新结果，但仍由输入法拥有 marked range。
        self.search_gesture.reset();
        self.refresh_search();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let input = self.session.input();
        self.search_line.borrow().as_ref()?.bounds_for_range(input, input.utf16_range_to_bytes(range_utf16))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let input = self.session.input();
        self.search_line.borrow().as_ref()?.byte_at(input, point).map(|i| input.byte_to_utf16(i))
    }
}

impl RolanApp {
    pub(crate) fn search_pointer_index(&self, position: Point<Pixels>) -> Option<usize> {
        self.search_line.borrow().as_ref()?.byte_at(self.session.input(), position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rolan_core::textinput::SearchInput;

    #[test]
    fn utf16_bridge_matches_core_model() {
        // 这里只做转发，真正的换算逻辑由 core 保证；本测试固定住契约
        let input = SearchInput::new("微信a");
        assert_eq!(input.utf16_range_to_bytes(0..2), 0..6);
        assert_eq!(input.byte_range_to_utf16(0..6), 0..2);
        assert_eq!(input.byte_to_utf16(input.cursor()), 3);
    }
}
