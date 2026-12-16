//! Single-line inputs used by the Workbench and Rolan editor forms.
use std::ops::Range;

use gpui::{
    canvas, div, prelude::*, px, rgb, Bounds, ClipboardItem, Context, DispatchPhase,
    ElementInputHandler, EntityInputHandler, FocusHandle, KeyDownEvent, MouseButton,
    MouseMoveEvent, Pixels, Point, UTF16Selection, Window,
};
use rolan_core::textinput::SearchInput;

use crate::textline::{Line, LineSlot, SelectionDrag};

pub struct Field {
    pub input: SearchInput,
    focus: FocusHandle,
    gesture: SelectionDrag,
    line: LineSlot,
    label: String,
}

impl Field {
    pub fn new(label: impl Into<String>, text: impl Into<String>, cx: &mut Context<Self>) -> Self {
        Self {
            label: label.into(),
            input: SearchInput::new(text),
            focus: cx.focus_handle(),
            gesture: SelectionDrag::default(),
            line: LineSlot::default(),
        }
    }
    pub fn text(&self) -> String { self.input.text().to_owned() }
    pub fn focused(&self, win: &Window) -> bool { self.focus.is_focused(win) }
    pub fn focus(&self, win: &mut Window, cx: &mut gpui::App) { win.focus(&self.focus, cx); }

    fn key(&mut self, e: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        let ctrl = e.keystroke.modifiers.control;
        if self.input.is_composing() { return; }
        match (ctrl, key) {
            (true, "a") => self.input.select_all(),
            (true, "c" | "x") => {
                if !self.input.selection().is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.input.slice(self.input.selection()).to_owned()));
                    if key == "x" { self.input.replace(None, ""); }
                }
            }
            (true, "v") => if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                self.input.replace(None, &text.replace(['\n', '\r'], " "));
            },
            (false, "backspace") => { self.input.backspace(); }
            (false, "delete") => { self.input.delete_forward(); }
            (false, "left" | "right" | "home" | "end") => {
                let extend = e.keystroke.modifiers.shift;
                let cursor = self.gesture.cursor(&self.input);
                let range = self.input.selection();
                let next = match key {
                    "home" => 0,
                    "end" => self.input.text().len(),
                    "left" if !extend && !range.is_empty() => range.start,
                    "right" if !extend && !range.is_empty() => range.end,
                    "left" => self.input.previous_grapheme(cursor),
                    _ => self.input.next_grapheme(cursor),
                };
                self.gesture.release();
                self.gesture.move_to(&mut self.input, next, extend);
                win.notify_text_selection_changed(&self.focus);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            _ => return,
        }
        self.gesture.reset();
        if key == "a" && ctrl { win.notify_text_selection_changed(&self.focus); }
        else if key != "c" || !ctrl { win.notify_text_input_changed(&self.focus); }
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn pointer_index(&self, point: Point<Pixels>) -> Option<usize> {
        self.line.borrow().as_ref()?.byte_at(&self.input, point)
    }

    // Qualification uses the actual painted line, never hard-coded character widths.
    #[doc(hidden)]
    pub fn qualification_point(&self, byte: usize) -> Option<Point<Pixels>> {
        let line = self.line.borrow();
        let bounds = line.as_ref()?.bounds_for_range(&self.input, byte..byte)?;
        Some(gpui::point(bounds.origin.x, bounds.origin.y + bounds.size.height / 2.))
    }
}
impl Render for Field {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.focused(win);
        if !active { self.gesture.release(); }
        let focus = self.focus.clone();
        let entity = cx.entity();
        let model = entity.clone();
        let previous = self.line.clone();
        let rendered = previous.clone();
        div().id("field").track_focus(&self.focus).relative().w_full().h(px(36.)).flex_none()
            .flex().items_center().rounded(px(7.)).px_3().overflow_hidden()
            .bg(rgb(0xf0f4f9)).text_color(rgb(0x14263c)).text_sm()
            .border_1().border_color(rgb(if active { 0x236ad6 } else { 0xdfe6ef }))
            .cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, evt: &gpui::MouseDownEvent, win, cx| {
                this.focus(win, cx);
                if !this.input.is_composing() {
                    if let Some(index) = this.pointer_index(evt.position) {
                        this.gesture.press(&mut this.input, index, evt.modifiers.shift, evt.click_count);
                        win.notify_text_selection_changed(&this.focus);
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.gesture.release()))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.gesture.release()))
            .on_key_down(cx.listener(Self::key))
            .child(
                canvas(
                    move |bounds, win, cx| {
                        let f = model.read(cx);
                        Line::shape(bounds, &f.input, &f.label, rgb(0x63768e).into(),
                            f.gesture.cursor(&f.input), &previous, px(20.), win)
                    },
                    move |bounds, line, win, cx| {
                        let f = entity.read(cx);
                        let selected = if active { f.input.selection() } else { 0..0 };
                        let marked = f.input.marked();
                        let cursor = (active && selected.is_empty()).then(|| f.gesture.cursor(&f.input));
                        let dragging = active && f.gesture.pressed();
                        line.draw(selected, marked, cursor, rgb(0xbcdcff).into(), rgb(0x065bd4).into(), win, cx);
                        win.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                        *rendered.borrow_mut() = Some(line);
                        if dragging {
                            let weak = entity.downgrade();
                            win.on_mouse_event(move |evt: &MouseMoveEvent, phase, win, app| {
                                if phase != DispatchPhase::Capture { return; }
                                let _ = weak.update(app, |f, cx| {
                                    if !f.focused(win) || evt.pressed_button != Some(MouseButton::Left) {
                                        f.gesture.release();
                                        return;
                                    }
                                    if let Some(index) = f.pointer_index(evt.position) {
                                        if f.gesture.drag(&mut f.input, index) {
                                            win.notify_text_selection_changed(&f.focus);
                                            cx.notify();
                                        }
                                    }
                                });
                            });
                        }
                    },
                ).flex_1().min_w_0().h_full()
            )
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let input = &self.input;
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
        let input = &self.input;
        let selection = input.byte_range_to_utf16(input.selection());
        Some(UTF16Selection {
            range: selection,
            reversed: !input.selection().is_empty() && self.gesture.cursor(input) == input.selection().start,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let input = &self.input;
        input.marked().map(|range| input.byte_range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.input.unmark();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bytes = range_utf16.map(|r| self.input.utf16_range_to_bytes(r));
        self.input.replace(bytes, text);
        self.gesture.reset();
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
        let bytes = range_utf16.map(|r| self.input.utf16_range_to_bytes(r));
        self.input
            .replace_and_mark(bytes, new_text, new_selected_range_utf16);
        // 组字期间也实时刷新结果，这样"输入拼音看候选"和"看搜索结果"是同步的
        self.gesture.reset();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.line.borrow().as_ref()?.bounds_for_range(&self.input, self.input.utf16_range_to_bytes(range_utf16))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.pointer_index(point).map(|i| self.input.byte_to_utf16(i))
    }
}
