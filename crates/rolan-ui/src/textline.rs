//! One shaped line for drawing, mouse hit testing and UTF-16 candidate placement.
use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    fill, point, px, size, App, Bounds, ContentMask, Hsla, Pixels, Point, ShapedLine, TextAlign,
    TextRun, Window,
};
use rolan_core::textinput::SearchInput;

pub(crate) type LineSlot = Rc<RefCell<Option<Line>>>;
pub(crate) struct Line {
    shaped: ShapedLine,
    origin: Point<Pixels>,
    viewport: Bounds<Pixels>,
    height: Pixels,
    offset: Pixels,
    placeholder: bool,
}

impl Line {
    pub(crate) fn shape(
        bounds: Bounds<Pixels>,
        input: &SearchInput,
        placeholder: &str,
        placeholder_color: Hsla,
        cursor: usize,
        previous: &LineSlot,
        height: Pixels,
        win: &Window,
    ) -> Self {
        let empty = input.is_empty();
        // Preserve all byte offsets even if old imported text contains a line
        // break. The field is single line, and the shape never sees a newline.
        let style = win.text_style();
        let actual = if empty { placeholder } else { input.text() };
        let text = if actual.contains(['\r', '\n']) {
            actual.replace(['\r', '\n'], " ").into()
        } else {
            gpui::SharedString::from(actual.to_owned())
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color: if empty { placeholder_color } else { style.color },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = win.text_system().shape_line(
            text,
            style.font_size.to_pixels(win.rem_size()),
            &[run],
            None,
        );
        let room = bounds.size.width.max(px(1.));
        let max_offset = (line.width + px(2.) - room).max(px(0.));
        let mut offset = if empty {
            px(0.)
        } else {
            previous.borrow().as_ref().map_or(px(0.), |p| p.offset).min(max_offset)
        };
        let caret = if empty { px(0.) } else { line.x_for_index(cursor) };
        if caret < offset {
            offset = caret;
        } else if caret + px(2.) > offset + room && !empty {
            offset = (caret + px(2.) - room).min(max_offset).max(px(0.));
        }
        let origin = point(
            bounds.left() - offset,
            bounds.top() + (bounds.size.height - height).max(px(0.)) / 2.,
        );
        Self { shaped: line, origin, viewport: bounds, height, offset, placeholder: empty }
    }

    fn matching(&self, input: &SearchInput) -> bool {
        if input.is_empty() || self.placeholder {
            return input.is_empty() && self.placeholder;
        }
        // Avoid using the previous paint's measurements after an IME update,
        // and do not allocate a duplicate string for the common no-LF path.
        self.shaped.text.as_ref().bytes().eq(input.text().bytes()
            .map(|b| if b == b'\r' || b == b'\n' { b' ' } else { b }))
    }

    pub(crate) fn byte_at(&self, input: &SearchInput, point: Point<Pixels>) -> Option<usize> {
        if !self.matching(input) { return None; }
        if self.placeholder { return Some(0); }
        let x = point.x - self.origin.x;
        let byte = self.shaped.closest_index_for_x(x);
        let (a, b) = input.grapheme_bracket(byte);
        let distance = |i| f32::from(self.shaped.x_for_index(i) - x).abs();
        // A shaped cluster may map multiple byte offsets to one glyph.
        // Compare the neighboring whole-grapheme stops, including the last.
        [a, b, input.previous_grapheme(a), input.next_grapheme(b)]
            .into_iter().min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
    }

    pub(crate) fn bounds_for_range(&self, input: &SearchInput, bytes: Range<usize>) -> Option<Bounds<Pixels>> {
        if !self.matching(input) { return None; }
        let x = self.x(bytes.start);
        let y = self.x(bytes.end);
        let a = x.min(y).max(self.viewport.left()).min(self.viewport.right());
        let b = x.max(y).max(self.viewport.left()).min(self.viewport.right());
        Some(Bounds::new(point(a, self.origin.y), size((b - a).max(px(1.)), self.height)))
    }

    pub(crate) fn x(&self, byte: usize) -> Pixels {
        self.origin.x + if self.placeholder { px(0.) } else { self.shaped.x_for_index(byte) }
    }

    pub(crate) fn draw(
        &self,
        selection: Range<usize>,
        marked: Option<Range<usize>>,
        cursor: Option<usize>,
        selected_bg: Hsla,
        accent: Hsla,
        win: &mut Window,
        cx: &mut App,
    ) {
        let clip = self.viewport.intersect(&win.content_mask().bounds);
        win.with_content_mask(Some(ContentMask { bounds: clip }), |win| {
            if !selection.is_empty() {
                win.paint_quad(fill(self.range_quad(selection, self.origin.y + px(1.), self.height - px(2.)), selected_bg));
            }
            let _ = self.shaped.paint(self.origin, self.height, TextAlign::Left, None, win, cx);
            if let Some(marked) = marked {
                win.paint_quad(fill(self.range_quad(marked, self.origin.y + self.height - px(1.), px(1.)), accent));
            }
            if let Some(caret) = cursor {
                win.paint_quad(fill(Bounds::new(
                    point(self.x(caret), self.origin.y + px(1.5)),
                    size(px(1.5), self.height - px(3.)),
                ), accent));
            }
        });
    }

    fn range_quad(&self, bytes: Range<usize>, y: Pixels, h: Pixels) -> Bounds<Pixels> {
        let a = self.x(bytes.start);
        let b = self.x(bytes.end);
        Bounds::new(point(a.min(b), y), size(a.max(b) - a.min(b), h))
    }
}

#[derive(Default)]
pub(crate) struct SelectionDrag {
    anchor: Option<usize>,
    pressed: bool,
}

impl SelectionDrag {
    pub(crate) fn cursor(&self, input: &SearchInput) -> usize {
        let range = input.selection();
        if self.anchor == Some(range.end) { range.start } else { range.end }
    }

    pub(crate) fn move_to(&mut self, input: &mut SearchInput, point: usize, extend: bool) {
        let anchor = if extend { self.anchor.unwrap_or(self.cursor(input)) } else { point };
        self.anchor = extend.then_some(anchor);
        input.set_selection(anchor.min(point)..anchor.max(point));
    }

    pub(crate) fn press(&mut self, input: &mut SearchInput, at: usize, extend: bool, clicks: usize) {
        if clicks > 1 && !extend {
            input.select_all();
            *self = Self::default();
            return;
        }
        self.move_to(input, at, extend);
        self.anchor.get_or_insert(at);
        self.pressed = true;
    }

    pub(crate) fn drag(&mut self, input: &mut SearchInput, at: usize) -> bool {
        if !self.pressed { return false; }
        let previous = input.selection();
        self.move_to(input, at, true);
        previous != input.selection()
    }
    pub(crate) fn release(&mut self) { self.pressed = false; }
    pub(crate) fn pressed(&self) -> bool { self.pressed }
    pub(crate) fn reset(&mut self) { *self = Self::default(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_direction_and_extension_are_stable_after_mouse_release() {
        let mut input = SearchInput::new("abcd");
        let mut gesture = SelectionDrag::default();
        gesture.press(&mut input, 2, false, 1);
        assert!(gesture.drag(&mut input, 0));
        gesture.release();
        assert_eq!(input.selection(), 0..2);
        assert_eq!(gesture.cursor(&input), 0);
        gesture.move_to(&mut input, 4, true);
        assert_eq!(input.selection(), 2..4);
        assert!(!gesture.drag(&mut input, 0));
    }
}
