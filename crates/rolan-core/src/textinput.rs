// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 搜索输入框的文本模型（PRD §5.4.1 + 中文输入法支持）。
//!
//! GPUI 的 `EntityInputHandler` 用 **UTF-16 偏移**与平台输入法交互（这是 Win32
//! `ITfContext` 与 macOS `NSTextInputClient` 的共同约定），而 Rust 的 `String`
//! 用字节偏移。两套坐标系换算错一位就会在中文输入时出现"组字乱跳"。
//!
//! 因此把这套换算与编辑逻辑单独放在 core：**纯逻辑、可完整单测**，
//! UI 层的 `EntityInputHandler` 只做转发。

use std::ops::Range;
use unicode_segmentation::GraphemeCursor;

/// 单行文本输入模型。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchInput {
    text: String,
    /// 选区（字节偏移，`start <= end`）
    selection: Range<usize>,
    /// 输入法组字区间（字节偏移）
    marked: Option<Range<usize>>,
}

impl SearchInput {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let end = text.len();
        SearchInput {
            text,
            selection: end..end,
            marked: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// 选区（字节偏移）。
    pub fn selection(&self) -> Range<usize> {
        self.selection.clone()
    }

    /// 组字区间（字节偏移）。
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// 是否正在用输入法组字。
    pub fn is_composing(&self) -> bool {
        self.marked.is_some()
    }

    /// 光标位置（字节偏移）。
    pub fn cursor(&self) -> usize {
        self.selection.end
    }

    // ---------------- UTF-16 ↔ 字节 换算 ----------------

    /// 整串的 UTF-16 长度。
    pub fn len_utf16(&self) -> usize {
        self.text.chars().map(char::len_utf16).sum()
    }

    /// 字节偏移 → UTF-16 偏移。
    pub fn byte_to_utf16(&self, byte_offset: usize) -> usize {
        let clamped = self.clamp_to_boundary(byte_offset);
        self.text[..clamped].chars().map(char::len_utf16).sum()
    }

    /// UTF-16 偏移 → 字节偏移。越界时钳到两端。
    pub fn utf16_to_byte(&self, utf16_offset: usize) -> usize {
        let mut utf16 = 0usize;
        for (byte, ch) in self.text.char_indices() {
            if utf16 >= utf16_offset {
                return byte;
            }
            utf16 += ch.len_utf16();
        }
        self.text.len()
    }

    /// UTF-16 区间 → 字节区间。
    pub fn utf16_range_to_bytes(&self, range: Range<usize>) -> Range<usize> {
        let start = self.utf16_to_byte(range.start);
        let end = self.utf16_to_byte(range.end.max(range.start));
        start..end.max(start)
    }

    /// 字节区间 → UTF-16 区间。
    pub fn byte_range_to_utf16(&self, range: Range<usize>) -> Range<usize> {
        self.byte_to_utf16(range.start)..self.byte_to_utf16(range.end)
    }

    /// 把任意字节偏移钳到最近的字符边界（不超过长度）。
    fn clamp_to_boundary(&self, byte_offset: usize) -> usize {
        let mut offset = byte_offset.min(self.text.len());
        while offset > 0 && !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    fn sanitize(&self, range: Range<usize>) -> Range<usize> {
        let start = self.clamp_to_boundary(range.start);
        let end = self.clamp_to_boundary(range.end.max(range.start));
        start..end.max(start)
    }

    // ---------------- 编辑 ----------------

    /// Unicode editing boundaries. IME offsets remain UTF-16 code-unit
    /// based; only user caret stops and discrete deletion use graphemes.
    pub fn previous_grapheme(&self, at: usize) -> usize {
        let mut c = GraphemeCursor::new(self.clamp_to_boundary(at), self.text.len(), true);
        c.prev_boundary(&self.text, 0).ok().flatten().unwrap_or(0)
    }

    pub fn next_grapheme(&self, at: usize) -> usize {
        let mut c = GraphemeCursor::new(self.clamp_to_boundary(at), self.text.len(), true);
        c.next_boundary(&self.text, 0).ok().flatten().unwrap_or(self.text.len())
    }

    pub fn grapheme_bracket(&self, at: usize) -> (usize, usize) {
        let start = self.clamp_to_boundary(at);
        let mut c = GraphemeCursor::new(start, self.text.len(), true);
        if c.is_boundary(&self.text, 0).unwrap_or(false) {
            (start, start)
        } else {
            (self.previous_grapheme(start), self.next_grapheme(start))
        }
    }

    /// 取一段文本（字节区间）。
    pub fn slice(&self, range: Range<usize>) -> &str {
        let range = self.sanitize(range);
        &self.text[range]
    }

    /// 替换一段文本；`None` 表示替换当前选区。
    ///
    /// 替换后光标落在新文本末尾，组字状态被清除。
    pub fn replace(&mut self, range: Option<Range<usize>>, new_text: &str) {
        let target = self.sanitize(range.unwrap_or_else(|| {
            // 组字中收到普通替换（例如提交候选）时优先替换组字区
            self.marked.clone().unwrap_or_else(|| self.selection.clone())
        }));
        self.text.replace_range(target.clone(), new_text);
        let cursor = target.start + new_text.len();
        self.selection = cursor..cursor;
        self.marked = None;
    }

    /// 输入法组字：替换并标记（`new_selected_range` 为组字区内的相对 UTF-16 选区）。
    pub fn replace_and_mark(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
    ) {
        let target = self.sanitize(range.unwrap_or_else(|| {
            self.marked.clone().unwrap_or_else(|| self.selection.clone())
        }));
        self.text.replace_range(target.clone(), new_text);
        let marked = target.start..target.start + new_text.len();
        self.marked = (!new_text.is_empty()).then(|| marked.clone());

        // 组字区内的相对选区（UTF-16）→ 绝对字节偏移
        let selection = match new_selected_range_utf16 {
            Some(relative) => {
                let mut utf16 = 0usize;
                let mut start = marked.start;
                let mut end = marked.end;
                for (byte, ch) in new_text.char_indices() {
                    if utf16 == relative.start {
                        start = marked.start + byte;
                    }
                    if utf16 == relative.end {
                        end = marked.start + byte;
                    }
                    utf16 += ch.len_utf16();
                }
                if relative.start >= utf16 {
                    start = marked.end;
                }
                if relative.end >= utf16 {
                    end = marked.end;
                }
                start..end.max(start)
            }
            None => marked.end..marked.end,
        };
        self.selection = self.sanitize(selection);
    }

    /// 结束组字（保留已插入的文本）。
    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// 在光标处插入字符（普通按键路径）。
    pub fn insert_char(&mut self, c: char) {
        let mut buffer = [0u8; 4];
        self.replace(None, c.encode_utf8(&mut buffer));
    }

    /// 在光标处插入字符串。
    pub fn insert_str(&mut self, text: &str) {
        self.replace(None, text);
    }

    /// 退格：有选区删选区，否则删光标前一个字符。返回是否有变化。
    pub fn backspace(&mut self) -> bool {
        if self.text.is_empty() {
            return false;
        }
        if self.selection.start != self.selection.end {
            self.replace(None, "");
            return true;
        }
        let cursor = self.selection.start;
        if cursor == 0 {
            return false;
        }
        let (left, right) = self.grapheme_bracket(cursor);
        let erase = if left == right { self.previous_grapheme(cursor)..cursor } else { left..right };
        self.replace(Some(erase), "");
        true
    }

    /// Delete：删光标后一个字符。返回是否有变化。
    pub fn delete_forward(&mut self) -> bool {
        if self.selection.start != self.selection.end {
            self.replace(None, "");
            return true;
        }
        let cursor = self.selection.end;
        if cursor >= self.text.len() {
            return false;
        }
        let (left, right) = self.grapheme_bracket(cursor);
        let erase = if left == right { cursor..self.next_grapheme(cursor) } else { left..right };
        self.replace(Some(erase), "");
        true
    }

    /// 清空。
    pub fn clear(&mut self) {
        self.text.clear();
        self.selection = 0..0;
        self.marked = None;
    }

    /// 光标左移一个字符。
    pub fn move_left(&mut self) {
        let cursor = self.selection.start;
        let previous = if self.selection.is_empty() { self.previous_grapheme(cursor) } else { cursor };
        self.selection = previous..previous;
    }

    /// 光标右移一个字符。
    pub fn move_right(&mut self) {
        let cursor = self.selection.end;
        let next = if self.selection.is_empty() { self.next_grapheme(cursor) } else { cursor };
        self.selection = next..next;
    }

    /// 全选。
    pub fn set_selection(&mut self, range:Range<usize>){
        if range.start<=range.end && self.text.is_char_boundary(range.start) && self.text.is_char_boundary(range.end){self.selection=range;}
    }
    pub fn select_all(&mut self) {
        self.selection = 0..self.text.len();
    }

    /// 把光标移到末尾。
    pub fn move_to_end(&mut self) {
        let end = self.text.len();
        self.selection = end..end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grapheme_navigation_and_deletion_leave_combining_and_emoji_intact() {
        let middle = "á🧑‍💻";
        let split = "á".len();
        let mut i = SearchInput::new(format!("x{middle}中"));
        assert_eq!(i.grapheme_bracket(2), (1, 1 + split));
        i.move_left();
        assert_eq!(i.cursor(), 1 + middle.len());
        assert!(i.backspace());
        assert_eq!(i.text(), "xá中");
        i.move_left();
        assert_eq!(i.cursor(), 1);
        assert!(i.delete_forward());
        assert_eq!(i.text(), "x中");
        assert_eq!(i.byte_to_utf16(i.cursor()), 1);
    }

    #[test]
    fn new_places_cursor_at_end() {
        let input = SearchInput::new("abc");
        assert_eq!(input.text(), "abc");
        assert_eq!(input.cursor(), 3);
        assert!(!input.is_composing());
    }

    #[test]
    fn utf16_conversion_for_ascii() {
        let input = SearchInput::new("hello");
        assert_eq!(input.len_utf16(), 5);
        assert_eq!(input.byte_to_utf16(3), 3);
        assert_eq!(input.utf16_to_byte(3), 3);
    }

    #[test]
    fn utf16_conversion_for_chinese() {
        // 每个汉字 3 字节 / 1 个 UTF-16 码元
        let input = SearchInput::new("微信搜索");
        assert_eq!(input.text().len(), 12);
        assert_eq!(input.len_utf16(), 4);
        assert_eq!(input.byte_to_utf16(3), 1);
        assert_eq!(input.byte_to_utf16(12), 4);
        assert_eq!(input.utf16_to_byte(2), 6);
        assert_eq!(input.utf16_range_to_bytes(1..3), 3..9);
        assert_eq!(input.byte_range_to_utf16(3..9), 1..3);
    }

    #[test]
    fn utf16_conversion_for_emoji_surrogate_pairs() {
        // emoji 是 4 字节 / 2 个 UTF-16 码元，最容易出错的一档
        let input = SearchInput::new("a🚀b");
        assert_eq!(input.text().len(), 6);
        assert_eq!(input.len_utf16(), 4);
        assert_eq!(input.byte_to_utf16(1), 1);
        assert_eq!(input.byte_to_utf16(5), 3);
        assert_eq!(input.utf16_to_byte(3), 5);
        // 落在代理对中间时钳到字符起点
        assert_eq!(input.utf16_to_byte(2), 5);
    }

    #[test]
    fn out_of_range_offsets_are_clamped() {
        let input = SearchInput::new("中文");
        assert_eq!(input.utf16_to_byte(999), 6);
        assert_eq!(input.byte_to_utf16(999), 2);
        // 非字符边界向下取整
        assert_eq!(input.byte_to_utf16(2), 0);
        assert_eq!(input.slice(0..999), "中文");
    }

    #[test]
    fn insert_and_backspace_ascii() {
        let mut input = SearchInput::default();
        for c in "wx".chars() {
            input.insert_char(c);
        }
        assert_eq!(input.text(), "wx");
        assert!(input.backspace());
        assert_eq!(input.text(), "w");
        assert!(input.backspace());
        assert!(!input.backspace(), "空串退格无变化");
    }

    #[test]
    fn backspace_removes_whole_chinese_character() {
        let mut input = SearchInput::new("微信");
        assert!(input.backspace());
        assert_eq!(input.text(), "微", "不能只删掉一个字节");
        assert_eq!(input.cursor(), 3);
    }

    #[test]
    fn backspace_removes_whole_emoji() {
        let mut input = SearchInput::new("a🚀");
        assert!(input.backspace());
        assert_eq!(input.text(), "a");
    }

    #[test]
    fn delete_forward_removes_next_character() {
        let mut input = SearchInput::new("微信");
        input.selection = 0..0;
        assert!(input.delete_forward());
        assert_eq!(input.text(), "信");
        assert!(input.delete_forward());
        assert_eq!(input.text(), "");
        assert!(!input.delete_forward());
    }

    #[test]
    fn selection_replace_and_delete() {
        let mut input = SearchInput::new("abcdef");
        input.selection = 1..4;
        input.replace(None, "X");
        assert_eq!(input.text(), "aXef");
        assert_eq!(input.cursor(), 2);

        input.selection = 0..input.text().len();
        assert!(input.backspace());
        assert_eq!(input.text(), "");
    }

    #[test]
    fn ime_composition_flow_for_pinyin_input() {
        // 模拟微软拼音：输入 wx → 组字 "wx" → 选候选 → 提交 "微信"
        let mut input = SearchInput::default();
        input.replace_and_mark(None, "w", Some(1..1));
        assert_eq!(input.text(), "w");
        assert!(input.is_composing());
        assert_eq!(input.marked(), Some(0..1));

        input.replace_and_mark(None, "wx", Some(2..2));
        assert_eq!(input.text(), "wx");
        assert_eq!(input.marked(), Some(0..2));
        assert_eq!(input.cursor(), 2);

        // 提交候选词
        input.replace(None, "微信");
        assert_eq!(input.text(), "微信");
        assert!(!input.is_composing());
        assert_eq!(input.cursor(), 6);
    }

    #[test]
    fn composition_inside_existing_text() {
        let mut input = SearchInput::new("前缀");
        input.replace_and_mark(None, "hou", Some(3..3));
        assert_eq!(input.text(), "前缀hou");
        assert_eq!(input.marked(), Some(6..9));
        input.replace(None, "后缀");
        assert_eq!(input.text(), "前缀后缀");
        assert!(!input.is_composing());
    }

    #[test]
    fn empty_composition_clears_mark() {
        let mut input = SearchInput::new("abc");
        input.replace_and_mark(None, "x", Some(1..1));
        assert!(input.is_composing());
        // 输入法撤销组字
        input.replace_and_mark(None, "", None);
        assert!(!input.is_composing());
        assert_eq!(input.text(), "abc");
    }

    #[test]
    fn unmark_keeps_text() {
        let mut input = SearchInput::default();
        input.replace_and_mark(None, "wx", Some(2..2));
        input.unmark();
        assert!(!input.is_composing());
        assert_eq!(input.text(), "wx");
    }

    #[test]
    fn marked_selection_maps_relative_utf16_to_bytes() {
        let mut input = SearchInput::default();
        // 组字文本是中文，相对选区用 UTF-16 表达
        input.replace_and_mark(None, "微信", Some(1..1));
        assert_eq!(input.marked(), Some(0..6));
        assert_eq!(input.cursor(), 3, "第 1 个 UTF-16 码元对应字节 3");
    }

    #[test]
    fn cursor_movement_respects_character_boundaries() {
        let mut input = SearchInput::new("微信a");
        assert_eq!(input.cursor(), 7);
        input.move_left();
        assert_eq!(input.cursor(), 6);
        input.move_left();
        assert_eq!(input.cursor(), 3);
        input.move_left();
        assert_eq!(input.cursor(), 0);
        input.move_left();
        assert_eq!(input.cursor(), 0, "已在开头不再左移");
        input.move_right();
        assert_eq!(input.cursor(), 3);
        input.move_to_end();
        assert_eq!(input.cursor(), 7);
        input.move_right();
        assert_eq!(input.cursor(), 7);
    }

    #[test]
    fn select_all_then_type_replaces_everything() {
        let mut input = SearchInput::new("旧内容");
        input.select_all();
        input.insert_str("新");
        assert_eq!(input.text(), "新");
    }

    #[test]
    fn clear_resets_everything() {
        let mut input = SearchInput::new("abc");
        input.replace_and_mark(None, "x", Some(1..1));
        input.clear();
        assert!(input.is_empty());
        assert_eq!(input.cursor(), 0);
        assert!(!input.is_composing());
    }

    #[test]
    fn replace_with_explicit_utf16_range_from_platform() {
        // 平台传来的都是 UTF-16 区间，这里验证换算后替换正确
        let mut input = SearchInput::new("微信音乐");
        let bytes = input.utf16_range_to_bytes(2..4);
        assert_eq!(bytes, 6..12);
        input.replace(Some(bytes), "搜索");
        assert_eq!(input.text(), "微信搜索");
    }

    #[test]
    fn round_trip_all_offsets_for_mixed_text() {
        let input = SearchInput::new("a中🚀b文");
        for (byte, _) in input.text().char_indices() {
            let utf16 = input.byte_to_utf16(byte);
            assert_eq!(input.utf16_to_byte(utf16), byte, "byte={byte} utf16={utf16}");
        }
        assert_eq!(input.utf16_to_byte(input.len_utf16()), input.text().len());
    }
}
