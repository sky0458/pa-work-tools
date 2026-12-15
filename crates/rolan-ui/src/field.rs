//! Windows IME text field built on the same UTF-16 model as launcher search.
use std::ops::Range;

use gpui::{
    Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, px,
};

use gpui::{prelude::*,canvas,div,ElementInputHandler,MouseButton,ClipboardItem,KeyDownEvent,FocusHandle,rgb};
use rolan_core::textinput::SearchInput;
pub struct Field {pub input:SearchInput,focus:FocusHandle,mark:Option<usize>,label:String}
impl Field {
    pub fn new(label:impl Into<String>,text:impl Into<String>,cx:&mut Context<Self>)->Self{
        Self{label:label.into(),input:SearchInput::new(text),focus:cx.focus_handle(),mark:None}
    }
    pub fn text(&self)->String{self.input.text().to_string()}
    pub fn focused(&self,win:&Window)->bool{self.focus.is_focused(win)}
    pub fn focus(&self,win:&mut Window,cx:&mut gpui::App){win.focus(&self.focus,cx);}
    fn key(&mut self,e:&KeyDownEvent,_:&mut Window,cx:&mut Context<Self>){
        let k=e.keystroke.key.as_str();
        let ctrl=e.keystroke.modifiers.control;
        if self.input.is_composing(){return;}
        match (ctrl,k){
            (true,"a")=>self.input.select_all(),
            (true,"c"|"x")=>{
                if !self.input.selection().is_empty(){
                    cx.write_to_clipboard(ClipboardItem::new_string(self.input.slice(self.input.selection()).to_owned()));
                    if k=="x" {self.input.replace(None,"");}
                }
            }
            (true,"v")=>if let Some(text)=cx.read_from_clipboard().and_then(|i|i.text()) {
                self.input.replace(None,&text.replace(['\n','\r']," "));
            },
            (false,"backspace")=>{self.input.backspace();}
            (false,"delete")=>{self.input.delete_forward();}
            (false,"left"|"right"|"home"|"end")=>{
                let range=self.input.selection();
                let anchor=self.mark.unwrap_or(range.end);
                let cursor=if self.mark==Some(range.end){range.start}else{range.end};
                let text=self.input.text();
                let next=match k {
                    "home"=>0,"end"=>text.len(),
                    "left"=>text[..cursor].char_indices().last().map(|x|x.0).unwrap_or(0),
                    _=>text[cursor..].char_indices().nth(1).map(|x|cursor+x.0).unwrap_or(text.len())
                };
                self.mark=e.keystroke.modifiers.shift.then_some(anchor);
                let a=self.mark.unwrap_or(next);
                self.input.set_selection(a.min(next)..a.max(next));
                cx.stop_propagation();cx.notify();return;
            }
            _=>return,
        }
        self.mark=None;cx.stop_propagation();cx.notify();
    }
}
impl Render for Field {
    fn render(&mut self,win:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let focus=self.focus.clone();
        let entity=cx.entity();
        let active=self.focus.is_focused(win);
        let s=self.input.selection();
        let text=self.input.text();
        let (before,selected,after)=(&text[..s.start],&text[s.clone()],&text[s.end..]);
        div().id("field").track_focus(&self.focus).relative().w_full().h(px(36.)).flex_none().flex().items_center()
        .rounded(px(7.)).px_3().overflow_hidden().bg(rgb(0xf0f4f9)).text_color(rgb(0x14263c)).text_sm()
        .border_1().border_color(rgb(if active{0x236ad6}else{0xdfe6ef}))
        .cursor(gpui::CursorStyle::IBeam)
        .on_mouse_down(MouseButton::Left,cx.listener(|this,evt:&gpui::MouseDownEvent,win,cx|{
            this.focus(win,cx);
            if evt.click_count>1{this.input.select_all();}else{this.input.move_to_end();}
            cx.notify();
        }))
        .on_key_down(cx.listener(Self::key))
        .when(!active&&text.is_empty(),|d|d.child(div().text_color(rgb(0x63768e)).child(self.label.clone())))
        .child(before.to_owned())
        .when(!s.is_empty(),|d|d.child(div().bg(rgb(0xbcdcff)).child(selected.to_owned())))
        .when(active,|d|d.child(div().w(px(1.5)).h(px(16.)).bg(rgb(0x065bd4))))
        .child(after.to_owned())
        .child(canvas(|_,_,_|{},move |bounds,_,win,cx|win.handle_input(&focus,ElementInputHandler::new(bounds,entity.clone()),cx)).absolute().size_full())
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
            reversed: false,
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
        self.mark=None;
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
        self.mark=None;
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
        let input = &self.input;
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
        let input = &self.input;
        Some(input.byte_to_utf16(input.cursor()))
    }
}

/// 插入符位置估算用的单字符步进（DIP）。
///
/// 13px 字号下等宽近似值；只用于候选窗定位，偏差几像素不影响可用性。
pub fn caret_advance() -> Pixels {
    px(7.5)
}
