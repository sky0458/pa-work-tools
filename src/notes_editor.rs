//! Scrollable GPUI editor for a single portable Markdown document.
use gpui::{canvas, div, img, point, prelude::*, px, rgb, Bounds, ClipboardItem,
    Context, ElementInputHandler, EntityInputHandler, ExternalPaths, FocusHandle, Hsla, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollWheelEvent, UTF16Selection,
    Window, WindowBackgroundAppearance};
use std::{cell::{Cell, RefCell}, collections::BTreeSet, ops::Range, path::PathBuf, rc::Rc,
    sync::{Arc, atomic::{AtomicU64, Ordering}}, time::{Duration, Instant}};
use uuid::Uuid;

use super::{assets::{self, Picture}, capture, clipboard, editing, document::{self, Document, ImageRef, Parsed, Projection, TaskRef},
    layout::{Layout, Painted}, native, workspace::{self, ImageSize, Meta},
    Command, Handle, Io, Mutation};

const INLINE_PARSE_LIMIT:usize=24*1024;

#[derive(Clone,Eq,PartialEq)]
struct ProjectionKey {
    epoch:u64, raw:bool, active:Option<Range<usize>>, image:Option<Range<usize>>,
}

#[derive(Clone, Copy)]
enum Follow { None, Caret, Attachment { revision:u64 } }

struct Insertion {
    guard: assets::Guard,
    revision: u64,
    range: Range<usize>,
}

enum ImportInput {
    Clipboard(u32),
    Files(Vec<PathBuf>),
    Picker,
}

pub struct NoteView {
    pub ws: Uuid,
    pub id: Uuid,
    root: PathBuf,
    app_root: PathBuf,
    commands: Handle,
    io: Io,
    pub meta: Meta,
    pub raw_hwnd: u64,
    pub read_only: bool,
    edits_held: bool,
    delete_line_hotkey:bool,
    indent:(u8,bool),
    pub visible: bool,
    pub opacity: u8,
    high_contrast: bool,
    paper_alpha: bool,
    doc: Document,
    persisted: String,
    projection: Rc<Projection>,
    parsed: Parsed,
    key: ProjectionKey,
    parsed_epoch: u64,
    exact_parse: bool,
    parsing: bool,
    editing: bool,
    typed_image: Option<Range<usize>>,
    fixture:bool,
    find_new_image: bool,
    shape_epoch: u64,
    painted: Rc<RefCell<Option<Painted>>>,
    scroll: Rc<Cell<Pixels>>,
    follow: Rc<Cell<Follow>>,
    focus: FocusHandle,
    drag: bool,
    task_press:Option<TaskRef>,
    task_hover:bool,
    hover: Option<ImageRef>,
    preview: Option<Picture>,
    importing: Option<assets::Guard>,
    capture: Option<capture::Token>,
    requested: BTreeSet<String>,
    generation: Arc<AtomicU64>,
    changed_since: Option<Instant>,
    edited: Instant,
    delayed: bool,
    saving: bool,
    recoverable: bool,
    problem: Option<String>,
    recovery: Option<String>,
}

impl NoteView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(ws: Uuid,id:Uuid,root:PathBuf,app_root:PathBuf,commands:Handle,io:Io,
        meta:Meta,raw_hwnd:u64,read_only:bool,text:String,recovery:Option<String>,opacity:u8,delete_line_hotkey:bool,indent:(u8,bool),cx:&mut Context<Self>)->Self{
        let doc=Document::new(text.clone());
        let parsed=Parsed::parse(doc.text());
        let key=ProjectionKey{epoch:doc.content_epoch,raw:false,active:None,image:None};
        let projection=Rc::new(parsed.project(doc.text(),false,None,None));
        let recovery=recovery.filter(|draft|draft!=&text);
        Self{ws,id,root,app_root,commands,io,meta,raw_hwnd,read_only,edits_held:false,delete_line_hotkey,indent,visible:false,opacity,
            high_contrast:native::high_contrast(),paper_alpha:native::transparency(),
            doc,persisted:text,projection,parsed,key,parsed_epoch:0,exact_parse:true,parsing:false,editing:false,
            typed_image:None,fixture:native::fixture_opt_in() && ws.as_u128()==0x9681a67e_5e0f_4036_b7e6_2f349cb87e17,
            find_new_image:false,shape_epoch:1,painted:Rc::new(RefCell::new(None)),
            scroll:Rc::new(Cell::new(px(0.))),follow:Rc::new(Cell::new(Follow::None)),focus:cx.focus_handle(),
            drag:false,task_press:None,task_hover:false,hover:None,preview:None,importing:None,capture:None,requested:BTreeSet::new(),generation:Arc::new(AtomicU64::new(1)),
            changed_since:None,edited:Instant::now(),delayed:false,saving:false,recoverable:false,
            problem:None,recovery}
    }
    pub fn focus(&self,win:&mut Window,cx:&mut Context<Self>){win.focus(&self.focus,cx);}
    pub fn bind_editor_focus(&self,win:&mut Window,cx:&mut Context<Self>){
        cx.on_focus(&self.focus,win,|note,w,c|{
            note.editing=true;note.selection(w,c);
        }).detach();
        cx.on_blur(&self.focus,win,|note,w,c|{
            note.drag=false;note.editing=false;
            if !note.doc.composing(){note.doc.literal=None;note.typed_image=None;note.selection(w,c);}
        }).detach();
    }
    pub fn deactivated(&mut self,cx:&mut Context<Self>){
        self.editing=false;
        self.drag=false;
        self.task_press=None;
        self.task_hover=false;
        self.doc.literal=None;
        self.typed_image=None;
        self.flush(cx);
        self.reproject(cx);
        cx.notify();
    }

    pub fn apply_meta(&mut self,meta:Meta,cx:&mut Context<Self>){
        if meta==self.meta{return;}
        let reshape=self.meta.paper!=meta.paper || self.meta.image_sizes!=meta.image_sizes;
        self.meta=meta;
        if reshape{self.shape_epoch=self.shape_epoch.wrapping_add(1);}
        cx.notify();
    }
    pub fn set_delete_line_hotkey(&mut self,enabled:bool,cx:&mut Context<Self>){if self.delete_line_hotkey!=enabled{self.delete_line_hotkey=enabled;cx.notify();}}
    pub fn set_indent(&mut self,spaces:u8,tabs:bool,cx:&mut Context<Self>){
        if self.indent!=(spaces,tabs){self.indent=(spaces,tabs);cx.notify();}
    }
    pub fn set_opacity(&mut self,opacity:u8,cx:&mut Context<Self>){
        if self.opacity!=opacity{self.opacity=opacity;cx.notify();}
    }
    pub fn appearance(&mut self, high:bool, alpha:bool, win:&mut Window, cx:&mut Context<Self>){
        if (high,alpha)==(self.high_contrast,self.paper_alpha){return;}
        self.high_contrast=high;
        self.paper_alpha=alpha;
        self.shape_epoch=self.shape_epoch.wrapping_add(1);
        win.set_background_appearance(if alpha{WindowBackgroundAppearance::Transparent}else{WindowBackgroundAppearance::Opaque});
        cx.notify();
    }
    pub fn hide(&mut self,cx:&mut Context<Self>){
        self.cancel_import(false);
        if self.visible{
            self.visible=false;
            self.drag=false;
            self.task_press=None;self.task_hover=false;
            self.hover=None;
            self.preview=None;
            self.editing=false;self.doc.literal=None;self.typed_image=None;
            self.generation.fetch_add(1,Ordering::Relaxed);
            self.requested.clear();
            if self.doc.composing(){self.doc.cancel_composition();}
            self.reproject(cx);
            // Keep the small logical layout of still-open notes for a warm recall.
            // No new frames are requested while hidden; actual Close destroys this view.
            native::hide(self.raw_hwnd);
        }
        self.flush(cx);
    }
    pub fn hold_edits(&mut self,held:bool,cx:&mut Context<Self>){
        if self.edits_held==held{return;}
        self.edits_held=held;
        if held{self.task_press=None;self.cancel_import(true);}
        if held && self.doc.composing(){self.doc.cancel_composition();self.reproject(cx);}
        cx.notify();
    }
    fn accepts_text_input(&self,win:&Window)->bool{
        // A hidden paper or one restored while the bar has foreground must
        // never accept a late composition notification from its old focus.
        self.visible && self.can_edit() && self.focus.is_focused(win) &&
            (self.doc.composing() || native::foreground(self.raw_hwnd))
    }
    fn can_edit(&self)->bool{!self.read_only && !self.edits_held}
    pub fn terminal_ready(&self)->bool {
        !self.saving && (self.changed_since.is_none() || self.recoverable)
    }
    pub fn durable(&self)->bool{!self.saving && self.changed_since.is_none()}
    pub fn flush(&mut self,cx:&mut Context<Self>){
        let composing=self.doc.composing();
        if composing{self.doc.cancel_composition();self.reproject(cx);cx.notify();}
        if self.changed_since.is_some() && !self.saving && !self.recoverable {
            self.start_save(cx);
        }
    }
    fn dirty(&mut self,cx:&mut Context<Self>){
        if self.read_only{return;}
        let now=Instant::now();
        self.edited=now;
        self.changed_since.get_or_insert(now);
        self.recoverable=false;
        self.problem=None;
        if self.delayed || self.saving{return;}
        self.delayed=true;
        cx.spawn(async move |editor, cx|{
            loop{
                let due=editor.update(cx,|note,_|note.changed_since.map(|at|(at+Duration::from_secs(2)).min(note.edited+Duration::from_millis(350))));
                let Ok(Some(due))=due else{let _=editor.update(cx,|note,_|note.delayed=false);break;};
                cx.background_executor().timer(due.saturating_duration_since(Instant::now())).await;
                let again=editor.update(cx,|note,cx|{
                    if note.saving || note.recoverable || note.changed_since.is_none(){note.delayed=false;return false;}
                    if note.edited.elapsed()<Duration::from_millis(350) &&
                        note.changed_since.is_some_and(|t|t.elapsed()<Duration::from_secs(2)){return true;}
                    note.delayed=false;note.start_save(cx);false
                }).unwrap_or(false);
                if !again{break;}
            }
        }).detach();
    }
    fn start_save(&mut self,cx:&mut Context<Self>){
        if self.read_only || self.saving || self.changed_since.is_none(){return;}
        let text=self.doc.committed();
        if text==self.persisted{
            self.changed_since=None;self.problem=None;self.recoverable=false;cx.notify();return;
        }
        self.saving=true;
        let expected=self.persisted.clone();
        let rev=self.doc.revision;
        let root=self.root.clone();
        let app_root=self.app_root.clone();
        let (ws,id)=(self.ws,self.id);
        let gate=self.io.saves.clone();
        cx.spawn(async move|editor,cx|{
            let (text,result,recovered)=cx.background_executor().spawn(async move{
                let _permit=gate.acquire().await;
                let result=workspace::save_note(&root,id,&expected,&text);
                let recovered=if result.is_err(){workspace::save_recovery(&app_root,ws,id,&text).is_ok()}
                else{let _=workspace::clear_recovery(&app_root,ws,id,&text);false};
                (text,result,recovered)
            }).await;
            let _=editor.update(cx,|note,cx|{
                note.saving=false;
                match result{
                    Ok(())=>{
                        note.persisted=text;
                        note.problem=None;note.recoverable=false;
                        if note.doc.revision==rev{
                            note.changed_since=None;
                            let summary=document::label(&note.projection.text,80);
                            if summary!=note.meta.summary{
                                note.meta.summary=summary.clone();
                                note.commands.send(Command::Mutate(ws,id,Mutation::Summary(summary)));
                            }
                        }else if !note.visible{note.start_save(cx);}
                        else{note.dirty(cx);}
                    }
                    Err(_)=>{
                        note.recoverable=recovered && note.doc.revision==rev;
                        note.problem=Some(if note.recoverable{"原文件未覆盖，恢复稿已保存；请重试或另存。"}
                            else{"便签未保存且最新稿仍在内存，请重试或另存。"}.into());
                        if !note.visible && recovered && note.doc.revision!=rev{note.start_save(cx);}
                    }
                };
                cx.notify();
            });
        }).detach();
    }
    fn queue_parse(&mut self,cx:&mut Context<Self>){
        if self.parsing || self.doc.composing(){return;}
        self.parsing=true;
        cx.spawn(async move |weak,cx|{
            cx.background_executor().timer(Duration::from_millis(22)).await;
            let Ok(Some((revision,source)))=weak.update(cx,|note,_|
                (!note.doc.composing()).then(||(note.doc.content_epoch,note.doc.text().to_owned())))else{
                    let _=weak.update(cx,|note,_|note.parsing=false);
                    return;
                };
            let tree=cx.background_executor().spawn(async move{Parsed::parse(&source)}).await;
            let _=weak.update(cx,|note,c|{
                note.parsing=false;
                if note.doc.content_epoch==revision && !note.doc.composing(){
                    note.parsed=tree;
                    note.parsed_epoch=revision;
                    note.exact_parse=true;
                    // The exact tree can differ outside the active edit unit.
                    note.reproject_with(c,true);
                    if note.visible{c.notify();}
                }else if !note.exact_parse{note.queue_parse(c);}
            });
        }).detach();
    }

    fn reproject(&mut self,cx:&mut Context<Self>){self.reproject_with(cx,false);}

    fn reproject_with(&mut self,cx:&mut Context<Self>,force:bool){
        let epoch=self.doc.content_epoch;
        let mut exact_changed=false;
        if self.parsed_epoch!=epoch {
            if let (Some(image),Some(delta))=(self.typed_image.as_mut(),self.doc.last_delta.as_ref()){
                if delta.old.start>=image.start && delta.old.end<=image.end{
                    image.end=image.end-delta.old.len()+delta.inserted;
                }else{self.typed_image=None;}
            }
            if self.doc.text().len()<=INLINE_PARSE_LIMIT && !self.doc.composing() {
                self.parsed=Parsed::parse(self.doc.text());self.exact_parse=true;exact_changed=true;
            }else{
                if self.parsed_epoch.wrapping_add(1)==epoch {
                    if let Some(delta)=self.doc.last_delta.as_ref(){self.parsed.remap(delta);}
                }else{self.parsed=Parsed::default();}
                self.exact_parse=false;
            }
            self.parsed_epoch=epoch;
        }
        if !self.exact_parse && !self.doc.composing(){
            if self.doc.text().len()<=INLINE_PARSE_LIMIT{
                self.parsed=Parsed::parse(self.doc.text());self.exact_parse=true;exact_changed=true;
            }else{self.queue_parse(cx);}
        }
        let caret=self.doc.cursor();
        if self.find_new_image && self.exact_parse {
            self.find_new_image=false;
            if let Some(delta)=self.doc.last_delta.as_ref(){
                if let Some(range)=self.parsed.image_edited_at(caret,delta){self.typed_image=Some(range);}
            }
        }
        if self.typed_image.as_ref().is_some_and(|r|caret<r.start || caret>r.end){self.typed_image=None;}
        let active=if self.doc.raw{None}
            else if self.drag && epoch==self.key.epoch{self.key.active.clone()}
            else if self.editing || self.doc.composing(){
                let mut unit=self.parsed.unit(self.doc.text(),caret);
                if let Some(mark)=self.doc.marked(){unit.start=unit.start.min(mark.start);unit.end=unit.end.max(mark.end);}
                Some(unit)
            }else{None};
        let image=if self.drag && epoch==self.key.epoch{self.key.image.clone()}
            else{self.doc.literal.clone().or_else(||self.typed_image.clone())};
        let next=ProjectionKey{epoch,raw:self.doc.raw,active,image};
        if force || exact_changed || next!=self.key {
            self.projection=Rc::new(self.parsed.project(self.doc.text(),self.doc.raw,next.active.as_ref(),next.image.as_ref()));
            self.key=next;
            self.shape_epoch=self.shape_epoch.wrapping_add(1);
        }
    }

    fn sync(&mut self,changed:bool,win:&mut Window,cx:&mut Context<Self>){
        let content_changed=self.key.epoch!=self.doc.content_epoch;
        self.reproject(cx);
        self.follow.set(Follow::Caret);
        if changed {self.dirty(cx);}
        if content_changed{win.notify_text_input_changed(&self.focus);}
        win.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn selection(&mut self,win:&mut Window,cx:&mut Context<Self>){
        self.reproject(cx);
        self.follow.set(Follow::Caret);
        win.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn mutate(&mut self,change:Mutation){self.commands.send(Command::Mutate(self.ws,self.id,change));}

    fn at(&self,p:Point<Pixels>)->Option<(usize,Option<ImageRef>)>{
        let painted=self.painted.borrow();
        let paint=painted.as_ref().filter(|draw|draw.layout.revision==self.shape_epoch)?;
        let (index,image)=paint.hit(p)?;
        let index=document::char_boundary(&self.projection.text,index);
        let left=document::previous_grapheme(&self.projection.text,index);
        let right=document::next_grapheme(&self.projection.text,index);
        let take=if document::grapheme_boundary(&self.projection.text,index){index}
            else{[left,right].into_iter().min_by(|a,b|{
                let score=|i|paint.bounds(i..i).map_or(f32::INFINITY,|r|f32::from(r.origin.x-p.x).abs()+f32::from(r.origin.y-p.y).abs());
                score(*a).total_cmp(&score(*b))
            }).unwrap_or(index)};
        Some((take,image))
    }

    fn checkbox_at(&self,p:Point<Pixels>)->Option<TaskRef>{
        let frame=self.painted.borrow();
        frame.as_ref().filter(|p|p.layout.revision==self.shape_epoch)?.checkbox_at(p)
    }

    fn pointer_up(&mut self,p:Point<Pixels>,win:&mut Window,cx:&mut Context<Self>){
        if let Some(pressed)=self.task_press.take(){
            cx.stop_propagation();
            if !self.visible||!self.can_edit()||self.doc.composing()||self.preview.is_some(){return;}
            if self.checkbox_at(p).as_ref()!=Some(&pressed){return;}
            // A large document may be awaiting its next exact parse. Never
            // treat a stale marker as a task after a code-block edit.
            let actual=if self.exact_parse&&self.parsed_epoch==self.doc.content_epoch{
                self.parsed.task_marker(&pressed.marker).cloned()
            }else{
                Parsed::parse(self.doc.text()).task_marker(&pressed.marker).cloned()
            };
            if actual.as_ref().is_some_and(|task|*task==pressed)&&self.doc.toggle_task(&pressed){
                self.reproject(cx);self.dirty(cx);
                self.follow.set(Follow::None);
                win.notify_text_input_changed(&self.focus);
                // No focus() and no forced caret/selection scroll.
                cx.notify();
            }
        }else if std::mem::take(&mut self.drag){self.selection(win,cx);}
    }
    fn pointer_cancel(&mut self,win:&mut Window,cx:&mut Context<Self>){
        self.task_press=None;
        if std::mem::take(&mut self.drag){self.selection(win,cx);}
    }

    fn pointer_down(&mut self,event:&MouseDownEvent,win:&mut Window,cx:&mut Context<Self>){
        if self.doc.composing(){return;}
        self.task_press=None;
        let mods=event.modifiers;
        if self.visible&&self.can_edit()&&self.preview.is_none()&&!mods.shift&&!mods.control&&!mods.alt&&!mods.platform{
            if let Some(task)=self.checkbox_at(event.position){
                self.task_press=Some(task);self.drag=false;
                cx.stop_propagation();return;
            }
        }
        let hit=self.at(event.position);
        self.focus(win,cx);
        self.editing=true;
        let Some((index,image))=hit else{return;};
        let before=self.doc.literal.clone();
        let set=self.projection.source_at(index,true);
        if let Some(image)=image.filter(|_|!event.modifiers.shift){
            self.typed_image=None;
            self.hover=Some(image.clone());
            if event.click_count>=2 && !self.read_only{
                self.doc.open_literal(image.source);
                self.sync(false,win,cx);
            }else{
                self.doc.select(image.source,false);
                self.selection(win,cx);
            }
            self.drag=false;
        }else{
            self.doc.move_to(set,event.modifiers.shift);
            self.drag=true;
            if before!=self.doc.literal{self.sync(false,win,cx);}else{self.selection(win,cx);}
        }
        cx.stop_propagation();
    }

    fn pointer_move(&mut self,event:&MouseMoveEvent,win:&mut Window,cx:&mut Context<Self>){
        let over=self.preview.is_none()&&self.can_edit()&&!self.drag&&self.checkbox_at(event.position).is_some();
        if over!=self.task_hover{self.task_hover=over;cx.notify();}
        if self.task_press.is_some(){return;}
        let found=self.at(event.position);
        if self.drag && event.pressed_button==Some(MouseButton::Left) && !self.doc.composing(){
            if let Some((index,_))=found{
                let before=self.doc.literal.clone();
                self.doc.move_to(self.projection.source_at(index,false),true);
                if before!=self.doc.literal{self.sync(false,win,cx);}else{self.selection(win,cx);}
            }
        }else if let Some((_,Some(pic)))=found{
            if self.hover.as_ref()!=Some(&pic){self.hover=Some(pic);cx.notify();}
        }else if self.hover.take().is_some(){cx.notify();}
    }

    fn selected_image(&self)->Option<ImageRef>{
        self.projection.images().find(|(object,_)|object.source==self.doc.selection).map(|(object,_)|object.clone())
    }

    fn copy_bitmap(&self,img:ImageRef,cx:&mut Context<Self>){
        let root=self.root.clone();
        let gate=self.io.images.clone();
        cx.spawn(async move|editor,cx|{
            let bitmap=cx.background_executor().spawn(async move{let _access=gate.acquire().await;assets::original(&root,&img.target)}).await;
            let _=editor.update(cx,|note,cx|match bitmap{
                Ok(bitmap)=>cx.write_to_clipboard(ClipboardItem::new_image(&bitmap)),
                Err(_)=>{note.problem=Some("原图不可读取；仍可复制 Markdown 引用。".into());cx.notify();}
            });
        }).detach();
    }
    fn preview_image(&mut self,img:ImageRef,cx:&mut Context<Self>){
        let root=self.root.clone();
        let gate=self.io.images.clone();
        let serial=self.generation.load(Ordering::Relaxed);
        cx.spawn(async move|editor,cx|{
            let shown=cx.background_executor().spawn(async move{let _access=gate.acquire().await;assets::thumbnail(&root,&img.target,2048)}).await;
            let _=editor.update(cx,|note,cx|{
                if note.visible && note.generation.load(Ordering::Relaxed)==serial{
                    match shown{Ok(pic)=>note.preview=Some(pic),Err(_)=>note.problem=Some("图片缺失、不受支持或超出限制。".into())}
                    cx.notify();
                }
            });
        }).detach();
    }

    fn request_image(&mut self,target:String,cx:&mut Context<Self>){
        if !self.visible || self.requested.len()>=8 || self.requested.contains(&target) || self.io.get(self.ws,&target).is_some(){return;}
        self.requested.insert(target.clone());
        let root=self.root.clone();
        let gate=self.io.images.clone();
        let current=self.generation.clone();
        let generation=current.load(Ordering::Relaxed);
        let dest=target.clone();
        cx.spawn(async move|editor,cx|{
            let result=cx.background_executor().spawn(async move{
                let _permit=gate.acquire().await;
                if current.load(Ordering::Relaxed)!=generation{return None;}
                Some(assets::thumbnail(&root,&dest,640).ok())
            }).await;
            let _=editor.update(cx,|note,cx|{
                if note.generation.load(Ordering::Relaxed)!=generation{return;}
                note.requested.remove(&target);
                if let Some(picture)=result{
                    note.io.put(note.ws,target,picture);
                    note.shape_epoch=note.shape_epoch.wrapping_add(1);
                    cx.notify();
                }
            });
        }).detach();
    }
    pub fn cancel_import(&mut self, restore: bool) {
        if let Some(job) = self.importing.take() { job.stop(); }
        if let Some(token) = self.capture.take() {
            capture::cancel(token);
            if restore && self.visible && self.commands.shown() { native::show(self.raw_hwnd, false); }
        }
    }

    fn begin_import(&mut self, cx: &mut Context<Self>) -> Option<Insertion> {
        if !self.visible || !self.can_edit() || self.doc.composing() { return None; }
        if self.importing.is_some() {
            self.problem=Some("已有图片或粘贴正在处理。".into());cx.notify();return None;
        }
        let guard = assets::Guard::new(self.commands.attachment_fence());
        self.importing = Some(guard.clone());
        Some(Insertion { guard, revision: self.doc.revision, range: self.doc.selection.clone() })
    }

    fn finish_import(&mut self, job: Insertion, result: clipboard::Paste, alt: &'static str, cx: &mut Context<Self>) {
        if !self.importing.as_ref().is_some_and(|current| current.same(&job.guard)) { return; }
        self.importing = None;
        if !job.guard.current() || !self.visible || !self.commands.shown() { return; }
        if matches!(&result, clipboard::Paste::Empty) { return; }
        if !self.can_edit() || self.doc.revision != job.revision || self.doc.selection != job.range || self.doc.composing() {
            self.problem=Some("期间正文或插入点已变化，请重试；这次没有覆盖内容。".into());cx.notify();return;
        }
        match result {
            clipboard::Paste::Text(text) => {
                if self.doc.replace(job.range, &text) {
                    self.reproject(cx);self.dirty(cx);self.follow.set(Follow::Caret);
                } else if self.doc.text().len() + text.len() > workspace::MAX_TEXT {
                    self.problem=Some("便签已达正文容量。".into());
                }
            }
            clipboard::Paste::Pictures(images,failed) => {
                if !images.is_empty() {
                    let refs=images.iter().map(|image|format!("![{alt}]({})",image.target)).collect::<Vec<_>>().join("\n");
                    self.doc.literal=None;
                    self.typed_image=None;
                    if self.doc.replace(job.range,&refs){
                        for image in images { self.io.put(self.ws,image.target,Some(image.thumb)); }
                        self.reproject(cx);self.dirty(cx);
                        self.follow.set(Follow::Attachment{revision:self.doc.revision});
                        // The image already exists. Publish the Markdown with
                        // the existing atomic save/conflict/recovery path.
                        self.start_save(cx);
                    }else{self.problem=Some("没有插入图片；请检查便签正文容量。".into());}
                }
                if failed>0{self.problem=Some("部分图片未导入；请检查文件类型、大小和工作区写入权限。".into());}
            }
            clipboard::Paste::Unavailable => {
                self.problem=Some("剪贴板正被占用或内容已变，请重试。".into());
            }
            clipboard::Paste::Rejected => {
                self.problem=Some("图片未保存：不支持此格式、超过限额，或附件目录不可写。".into());
            }
            clipboard::Paste::Empty => {}
        }
        cx.notify();
    }

    fn import(&mut self,input:ImportInput,cx:&mut Context<Self>){
        let Some(job)=self.begin_import(cx) else{return;};
        let root=self.root.clone();
        let gate=self.io.images.clone();
        let guard=job.guard.clone();
        cx.spawn(async move|editor,cx|{
            let input = if matches!(&input,ImportInput::Picker){
                rfd::AsyncFileDialog::new().add_filter("PNG / JPEG",&["png","jpg","jpeg"]).pick_files().await
                    .map(|paths| ImportInput::Files(paths.into_iter().map(|h|h.path().to_owned()).collect()))
            } else { Some(input) };
            let result=if let Some(input)=input {
                cx.background_executor().spawn(async move{
                    let _permit=gate.acquire().await;
                    if !guard.current(){return clipboard::Paste::Empty;}
                    match input {
                        ImportInput::Clipboard(stamp) => clipboard::paste(&root,stamp,&guard),
                        ImportInput::Files(files) => {
                            let (images,failed)=assets::imports(&root,files,&guard);
                            clipboard::Paste::Pictures(images,failed)
                        }
                        ImportInput::Picker => unreachable!(),
                    }
                }).await
            }else{clipboard::Paste::Empty};
            let _=editor.update(cx,|note,cx|note.finish_import(job,result,"图片",cx));
        }).detach();
    }

    fn screenshot(&mut self,cx:&mut Context<Self>){
        let Some(job)=self.begin_import(cx) else{return;};
        let session = match capture::open(self.raw_hwnd) {
            Ok(session) => session,
            Err(error) => {
                self.cancel_import(false);
                self.problem=Some(error.to_string());cx.notify();return;
            }
        };
        self.capture=Some(session.token);
        // Suspend only this HWND, without changing Meta, its Z-order flags
        // or the current workspace's logical visibility.
        native::hide(self.raw_hwnd);
        let root=self.root.clone();
        let gate=self.io.images.clone();
        cx.spawn(async move|editor,cx|{
            let outcome=session.result.recv().await.ok();
            let screenshot=if let Some(capture::Outcome{decision:capture::Decision::Selected(selection),..})=outcome.as_ref(){
                let selection=*selection;
                let guard=job.guard.clone();
                Some(cx.background_executor().spawn(async move{capture::grab(selection,&guard)}).await)
            }else{None};
            let _=editor.update(cx,|note,cx|{
                if note.capture==Some(session.token){
                    note.capture=None;
                    if note.visible && note.commands.shown(){
                        native::show(note.raw_hwnd, outcome.as_ref().is_some_and(capture::Outcome::can_return_focus));
                        cx.notify();
                    }
                }
            });
            let result=match screenshot {
                Some(Ok(pixels))=>{
                    let guard=job.guard.clone();
                    cx.background_executor().spawn(async move{
                        let _permit=gate.acquire().await;
                        if !guard.current(){return clipboard::Paste::Empty;}
                        match assets::import_rgba(&root,pixels,&guard){
                            Ok(image)=>clipboard::Paste::Pictures(vec![image],0),
                            Err(_)=>clipboard::Paste::Rejected,
                        }
                    }).await
                }
                Some(Err(_))=>clipboard::Paste::Rejected,
                None if outcome.is_some_and(|o|matches!(o.decision,capture::Decision::Invalid))=>clipboard::Paste::Rejected,
                None=>clipboard::Paste::Empty,
            };
            let _=editor.update(cx,|note,cx|note.finish_import(job,result,"截图",cx));
            drop(session);
        }).detach();
    }

    fn save_as(&self,cx:&mut Context<Self>){
        let text=self.doc.committed();
        let revision=self.doc.revision;
        cx.spawn(async move|editor,cx|{
            let Some(file)=rfd::AsyncFileDialog::new().set_file_name("便签恢复稿.md").add_filter("Markdown",&["md"]).save_file().await else{return;};
            let path=file.path().to_owned();
            let result=cx.background_executor().spawn(async move{crate::store::atomic_new(&path,text.as_bytes())}).await;
            let _=editor.update(cx,|note,cx|{
                if result.is_ok() && note.doc.revision==revision{note.recoverable=true;}
                note.problem=Some(if result.is_ok(){"已另存 Markdown 原文。"}else{"另存失败，未覆盖已有文件。"}.into());
                cx.notify();
            });
        }).detach();
    }

    fn key(&mut self,event:&KeyDownEvent,win:&mut Window,cx:&mut Context<Self>){
        let key=event.keystroke.key.as_str();
        let mods=event.keystroke.modifiers;
        if key=="escape" && self.preview.take().is_some(){self.focus(win,cx);cx.notify();cx.stop_propagation();return;}
        if self.doc.composing(){return;}
        if key=="tab" && !mods.control && !mods.alt && !mods.platform {
            if self.focus.is_focused(win)&&self.visible&&self.can_edit()&&self.preview.is_none(){
                let changed=self.doc.indent_lines(self.indent.0,self.indent.1,mods.shift);
                self.sync(changed,win,cx);
            }else if mods.shift{win.focus_prev(cx);}else{win.focus_next(cx);}
            cx.stop_propagation();return;
        }
        if !self.focus.is_focused(win){return;}
        let old_literal=self.doc.literal.clone();
        let mut changed=false;
        match (mods.control,key){
            (true,"n") if !self.edits_held=>self.commands.send(Command::New(Some(self.ws),self.meta.group)),
            (true,"a")=>self.doc.select(0..self.doc.text().len(),false),
            (true,"d") if self.delete_line_hotkey&&self.visible&&self.can_edit()&&self.preview.is_none()&&
                !mods.shift&&!mods.alt&&!mods.platform=>{
                changed=self.doc.delete_logical_lines();
            }
            (true,"c"|"x")=>{
                if let Some(pic)=self.selected_image().filter(|_|key=="c"){
                    self.copy_bitmap(pic,cx);
                }else if !self.doc.selection.is_empty(){
                    cx.write_to_clipboard(ClipboardItem::new_string(self.doc.text()[self.doc.selection.clone()].to_owned()));
                    if key=="x" && self.can_edit() {changed=self.doc.replace(self.doc.selection.clone(),"");}
                }
            }
            (true,"v") if self.can_edit()=>{
                self.import(ImportInput::Clipboard(clipboard::sequence()),cx);
            }
            (true,"z"|"y") if self.can_edit()=>{changed=self.doc.undo(key=="y" || mods.shift);}
            (false,"backspace"|"delete") if self.can_edit()=>{changed=self.doc.delete(&self.projection,key=="backspace");}
            (false,"enter") if self.can_edit()&&!mods.alt&&!mods.platform=>{
                let syntax=(self.exact_parse&&self.parsed_epoch==self.doc.content_epoch).then_some(&self.parsed);
                changed=editing::enter(&mut self.doc,mods.shift,syntax);
            }
            (false,"space") if self.selected_image().is_some()=>{
                if let Some(pic)=self.selected_image(){self.preview_image(pic,cx);}
            }
            (false,"escape") if self.doc.literal.is_some() || !self.doc.selection.is_empty()=>{
                self.doc.literal=None;let at=self.doc.cursor();self.doc.move_to(at,false);
            }
            (_,"left"|"right"|"up"|"down"|"home"|"end")=>{
                let selection=self.doc.selection.clone();
                let p=self.projection.view_at(self.doc.cursor());
                let next=match key{
                    "left" if !mods.shift && !selection.is_empty()=>self.projection.view_at(selection.start),
                    "right" if !mods.shift && !selection.is_empty()=>self.projection.view_at(selection.end),
                    "left"=>document::previous_grapheme(&self.projection.text,p),
                    "right"=>document::next_grapheme(&self.projection.text,p),
                    "home"=>if mods.control{0}else{self.projection.text[..p].rfind('\n').map_or(0,|i|i+1)},
                    "end"=>if mods.control{self.projection.text.len()}else{
                        self.projection.text[p..].find('\n').map_or(self.projection.text.len(),|i|p+i)},
                    _=>self.painted.borrow().as_ref().and_then(|layout|{
                        let caret=layout.bounds(p..p)?;
                        let delta=if key=="up"{-caret.size.height/2.}else{caret.size.height+px(2.)};
                        layout.hit(point(caret.origin.x,caret.origin.y+delta)).map(|(index,_)|index)
                    }).unwrap_or(p),
                };
                self.doc.move_to(self.projection.source_at(document::char_boundary(&self.projection.text,next),key!="left"),mods.shift);
            }
            _=>return,
        }
        cx.stop_propagation();
        if changed || old_literal!=self.doc.literal{self.sync(changed,win,cx);}else{self.selection(win,cx);}
    }

    fn theme(&self)->(Hsla,Hsla,Hsla,Hsla,Hsla) {
        let p=super::theme::Palette::new(self.meta.paper,self.high_contrast);
        let surface=|color|super::theme::Palette::surface(color,self.opacity,self.paper_alpha);
        (surface(p.paper),surface(p.header),rgb(p.ink).into(),
            rgb(p.selection).into(),rgb(p.placeholder).into())
    }
}

pub fn button<T:'static>(id:&'static str,label:impl Into<gpui::SharedString>,cx:&Context<T>,
    click:impl Fn(&mut T,&mut Window,&mut Context<T>)+'static)->gpui::Stateful<gpui::Div>{
    {let label=label.into();
    let palette=super::theme::Palette::chrome(native::high_contrast());
    div().id(id).focusable().tab_stop(true).role(gpui::Role::Button).aria_label(label.clone()).px_2().py_1().rounded(px(4.)).cursor_pointer()
        .text_color(rgb(palette.ink)).hover(move|s|s.bg(rgb(palette.hover))).focus_visible(move|s|s.border_1().border_color(rgb(palette.focus)))
        .tab_index(0).child(label).on_click(cx.listener(move|this,_,w,c|{c.stop_propagation();click(this,w,c);}))}
}

struct Hint(gpui::SharedString);
impl Render for Hint{
    fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{
        div().px_2().py_1().rounded(px(4.)).bg(rgb(0x202c40)).text_color(rgb(0xffffff)).text_xs().child(self.0.clone())
    }
}

pub fn chrome_edge(palette:super::theme::Palette)->impl IntoElement{
    div().absolute().bottom_0().left_0().right_0().h(px(1.)).bg(rgb(palette.edge))
}

pub fn caption()->impl IntoElement{
    canvas(|_,_,_|(),|bounds,_,win,_|native::paint_caption(win,bounds)).absolute().inset_0().size_full()
}

// Product line icons. Drawn as paths so Windows 1809 does not depend on
// color emoji, a new font or any runtime asset fetch.
pub fn icon_button<T:'static>(id:&'static str,name:&'static str,icon:native::Control,toggle:Option<bool>,
    cx:&Context<T>,palette:super::theme::Palette,click:impl Fn(&mut T,&mut Window,&mut Context<T>)+'static)->gpui::Stateful<gpui::Div>{
    let color=palette.ink;
    let mut el=div().id(id).focusable().tab_stop(true).role(if toggle.is_some(){gpui::Role::Switch}else{gpui::Role::Button})
        .aria_label(name).relative().flex_none().size(px(29.)).rounded(px(4.)).flex().items_center().justify_center()
        .hover(move|s|s.bg(rgb(palette.hover))).focus_visible(move|s|s.border_2().border_color(rgb(palette.focus)))
        .when(toggle==Some(true),|s|s.bg(rgb(palette.selected))).cursor_pointer()
        .child(canvas(|_,_,_|(),move|bounds,_,win,_|native::paint_control(win,bounds,icon)).absolute().inset_0().size_full())
        .child(canvas(|_,_,_|(),move|bounds,_,win,_|{
            use native::Control::*;
            type Stroke=&'static [(f32,f32)];
            let lines:&[Stroke]=match icon {
                File=>&[&[(2.,13.),(2.,4.),(7.,4.),(9.,6.),(16.,6.),(16.,14.),(2.,14.),(2.,13.)]],
                View=>&[&[(2.,4.),(14.,4.)],&[(2.,8.),(12.,8.)],&[(2.,12.),(9.,12.)],&[(12.,11.),(15.,13.),(17.,11.)]],
                New|LocalNew=>&[&[(4.,9.),(14.,9.)],&[(9.,4.),(9.,14.)]],
                Settings=>&[&[(3.,5.),(15.,5.)],&[(3.,9.),(15.,9.)],&[(3.,13.),(15.,13.)],
                    &[(7.,3.),(7.,7.)],&[(12.,7.),(12.,11.)],&[(6.,11.),(6.,15.)]],
                Hide=>&[&[(3.,10.),(15.,10.)],&[(6.,5.),(9.,8.),(12.,5.)]],
                Capture=>&[&[(2.,7.),(2.,3.),(6.,3.)],&[(12.,3.),(16.,3.),(16.,7.)],&[(16.,11.),(16.,15.),(12.,15.)],&[(6.,15.),(2.,15.),(2.,11.)],&[(6.,9.),(12.,9.)],&[(9.,6.),(9.,12.)]],
                Image=>&[&[(2.,3.),(16.,3.),(16.,15.),(2.,15.),(2.,3.)],&[(3.,13.),(7.,8.),(10.,11.),(13.,7.),(15.,10.)]],
                Source=>&[&[(5.,5.),(2.,9.),(5.,13.)],&[(13.,5.),(16.,9.),(13.,13.)],&[(11.,4.),(7.,14.)]],
                Pin=>&[&[(6.,3.),(12.,3.),(11.,7.),(14.,10.),(4.,10.),(7.,7.),(6.,3.)],&[(9.,10.),(9.,16.)]],
                Close=>&[&[(4.,4.),(14.,14.)],&[(14.,4.),(4.,14.)]],
            };
            let mut path=gpui::PathBuilder::stroke(px(if toggle==Some(true){2.3}else{1.55}));
            for stroke in lines{
                for (i,&(x,y)) in stroke.iter().enumerate(){
                    let p=point(bounds.origin.x+px(x),bounds.origin.y+px(y));
                    if i==0{path.move_to(p);}else{path.line_to(p);}
                }
            }
            if let Ok(path)=path.build(){win.paint_path(path,rgb(color));}
        }).size(px(18.)))
        .tooltip(move |_,app|app.new(|_|Hint(name.into())).into())
        .on_click(cx.listener(move|this,_,w,c|{c.stop_propagation();click(this,w,c);}));
    if let Some(on)=toggle{el=el.aria_toggled(if on{gpui::Toggled::True}else{gpui::Toggled::False});}
    el
}

impl Render for NoteView{
    fn render(&mut self,win:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let (paper,strip,ink,selection,placeholder)=self.theme();
        let code_background=super::theme::Palette::surface(if self.high_contrast{0xe6e6e6}else{0xe4e4e4},self.opacity,self.paper_alpha);
        let palette=super::theme::Palette::new(self.meta.paper,self.high_contrast);
        if self.fixture{
            let active_task=self.key.active.as_ref().is_some_and(|r|self.doc.text().get(r.clone()).is_some_and(|s|s.contains("TaskOne")));
            let task_visible=self.projection.text.contains("1. ☐ TaskOne");
            let first=self.projection.tasks.first();
            let complete=first.is_some_and(|item|item.task.checked);
            let struck=first.is_some_and(|item|self.projection.pieces.iter().any(|piece|
                piece.source.start>=item.task.body.start&&piece.source.end<=item.task.body.end&&piece.style&document::DONE!=0));
            let marker_clear=first.is_some_and(|item|self.projection.pieces.iter().all(|piece|
                piece.source.start>=item.task.marker.end||piece.source.end<=item.task.marker.start||piece.style&document::DONE==0));
            let observed=(self.opacity as u32)
                | (u32::from(self.doc.text().contains("**BoldProbe**"))<<8)
                | (u32::from(self.projection.text.contains("**BoldProbe**"))<<9)
                | (u32::from(self.projection.text.contains("BoldProbe"))<<10)
                | (u32::from(self.importing.is_some())<<11)
                | (u32::from(self.problem.is_some())<<12)
                | (u32::from(self.focus.is_focused(win))<<13)
                | (u32::from(active_task&&task_visible)<<14)
                | (u32::from(!active_task&&task_visible)<<15)
                | (u32::from(self.projection.text.contains('\u{2003}'))<<16)
                | (u32::from(complete)<<17)|(u32::from(struck)<<18)|(u32::from(marker_clear)<<19)
                | (u32::from(self.delete_line_hotkey)<<20)|(u32::from(self.doc.raw)<<21)
                | (u32::from(!self.saving&&self.changed_since.is_none()&&!self.doc.composing()&&
                    self.problem.is_none()&&self.doc.text()==self.persisted)<<22)
                | (u32::from(self.indent.1)<<23)|(u32::from(self.indent.0)<<24);
            native::publish_fixture(self.raw_hwnd,observed);
        }
        use native::Control::*;
        let mut title=div().relative().flex_1().min_w_0().h_full().flex().items_center().overflow_hidden()
            .child(self.meta.name().to_owned());
        if self.read_only{title=title.child(" · 只读");}else if self.edits_held{title=title.child(" · 正在保存");}
        let close=icon_button("note-close","关闭便签",Close,None,cx,palette,|s,_,_|s.mutate(Mutation::Close));
        let pin=icon_button("note-pin","置顶便签",Pin,Some(self.meta.pinned),cx,palette,|s,_,_|s.mutate(Mutation::Pin(!s.meta.pinned)));
        let source=icon_button("note-source","查看原文",Source,Some(self.doc.raw),cx,palette,|s,w,c|{
            if !s.doc.composing(){s.doc.raw=!s.doc.raw;s.doc.literal=None;s.typed_image=None;s.focus(w,c);s.sync(false,w,c);}
        });
        let shot=icon_button("note-capture","框选截图",Capture,None,cx,palette,|s,_,c|s.screenshot(c));
        let image=icon_button("note-insert-image","插入图片",Image,None,cx,palette,|s,_,c|s.import(ImportInput::Picker,c));
        let new=icon_button("note-new","新建同组便签",LocalNew,None,cx,palette,|s,_,_|{
            s.commands.send(Command::New(Some(s.ws),s.meta.group));
        });
        let header=div().relative().flex().items_center().h(px(36.)).px_2().gap_1().flex_none().text_sm().bg(strip).text_color(ink)
            .child(caption()).child(new).child(title).child(shot).child(image).child(source).child(pin).child(close)
            .child(chrome_edge(palette));
        let focus=self.focus.clone();
        let model=cx.entity();
        let painter=model.clone();
        let computed=self.painted.clone();
        let previous=self.painted.clone();
        let scroll=self.scroll.clone();
        let follow=self.follow.clone();
        let mut body=div().id("notes-editor").tab_index(0).track_focus(&focus).relative().flex_1().min_h_0().w_full()
            .overflow_hidden().bg(paper).cursor(gpui::CursorStyle::IBeam)
            .when(self.task_hover,|s|s.cursor_pointer())
            .on_mouse_down(MouseButton::Left,cx.listener(Self::pointer_down))
            .on_mouse_move(cx.listener(Self::pointer_move))
             .on_mouse_up(MouseButton::Left,cx.listener(|s,event:&gpui::MouseUpEvent,w,c|s.pointer_up(event.position,w,c)))
            .on_mouse_up_out(MouseButton::Left,cx.listener(|s,_,w,c|s.pointer_cancel(w,c)))
            .on_scroll_wheel(cx.listener(|s,event:&ScrollWheelEvent,_,c|{
                let delta=event.delta.pixel_delta(px(22.));
                s.scroll.set((s.scroll.get()-delta.y).max(px(0.)));
                s.follow.set(Follow::None);c.stop_propagation();c.notify();
            }))
            .on_drop(cx.listener(|s,files:&ExternalPaths,_,c|s.import(ImportInput::Files(files.0.iter().cloned().collect()),c)))
            .child(canvas(
                move |bounds,win,app|{
                    let note=model.read(app);
                    let cached=previous.borrow();
                    let prior=cached.as_ref().filter(|old|old.layout.width==bounds.size.width && old.layout.revision==note.shape_epoch);
                    let layout=prior.map(|old|old.layout.clone()).unwrap_or_else(||Rc::new(Layout::build(
                        &note.projection,note.shape_epoch,bounds.size.width,&note.meta,ink,note.high_contrast,
                        |target|note.io.get(note.ws,target).flatten().map(|i|i.width as f32/i.height.max(1) as f32),cached.as_ref().map(|x|x.layout.as_ref()),win)));
                    let max=(layout.height-bounds.size.height).max(px(0.));
                    let mut offset=scroll.get().clamp(px(0.),max);
                    let request=follow.replace(Follow::None);
                    if !matches!(request,Follow::None){
                        let end=note.projection.view_at(note.doc.cursor());
                        let fresh_attachment=matches!(request,Follow::Attachment{revision} if note.doc.revision==revision);
                        if fresh_attachment && !note.exact_parse{follow.set(request);}
                        if let Some(next)=fresh_attachment.then(||layout.reveal_attachment(end,offset,bounds.size.height)).flatten(){
                            offset=next;
                        }else if let Some((caret,height))=layout.pos(end){
                            if caret.y<offset{offset=caret.y;}
                            if caret.y+height>offset+bounds.size.height{offset=caret.y+height-bounds.size.height;}
                        }
                        offset=offset.clamp(px(0.),max);
                    }
                    scroll.set(offset);
                    Painted{layout,area:bounds,scroll:offset}
                },
                move |bounds,frame,win,app|{
                    let (selected,marked,caret,targets,focus,io,workspace,fixture,raw)={
                        let note=painter.read(app);
                        let active=note.focus.is_focused(win);
                        let selected=if active||note.hover.is_some(){note.projection.view_range(note.doc.selection.clone())}else{0..0};
                        let marked=note.doc.marked().map(|range|note.projection.view_range(range));
                        let caret=(active && selected.is_empty() && note.preview.is_none()).then(||note.projection.view_at(note.doc.cursor()));
                        let targets:Vec<_>=frame.visible_images()
                            .filter(|img|!note.requested.contains(&img.target)&&note.io.get(note.ws,&img.target).is_none())
                            .map(|img|img.target.clone()).take(4).collect();
                        (selected,marked,caret,targets,note.focus.clone(),note.io.clone(),note.ws,note.fixture,note.raw_hwnd)
                    };
                    frame.draw(selected,marked,caret,(selection,ink,placeholder,code_background),|asset|io.get(workspace,asset).flatten(),win,app);
                    if fixture{
                        native::publish_checkbox_fixture(raw,&frame.fixture_geometry(&painter.read(app).projection));
                        native::publish_code_fixture(raw,frame.fixture_code_row());
                    }
                    if !targets.is_empty(){
                        let weak=painter.downgrade();
                        app.defer(move|app|{let _=weak.update(app,|note,cx|for target in targets{note.request_image(target,cx);});});
                    }
                    win.handle_input(&focus,ElementInputHandler::new(bounds,painter.clone()),app);
                    *computed.borrow_mut()=Some(frame);
                }
            ).size_full());

        if let Some((pic,top))=self.hover.clone().and_then(|pic|{
            let guard=self.painted.borrow();let area=guard.as_ref()?;
            let bounds=area.object_bounds(&pic.source)?;
            Some((pic,(bounds.top()-area.area.top()+px(5.)).max(px(0.))))
        }){
            let preview=pic.clone();let copy=pic.clone();let reference=pic.clone();
            let next=match self.meta.image_sizes.get(&pic.key).copied().unwrap_or_default(){
                ImageSize::Fit=>ImageSize::Compact,ImageSize::Compact=>ImageSize::Title,ImageSize::Title=>ImageSize::Fit};
            body=body.child(div().absolute().right_3().top(top).flex().items_center().rounded(px(5.)).bg(strip).text_color(ink).text_xs()
                .child(button("note-preview-image","预览",cx,move|s,_,c|s.preview_image(preview.clone(),c)))
                .child(button("note-copy-image","复制图",cx,move|s,_,c|s.copy_bitmap(copy.clone(),c)))
                .child(button("note-copy-reference","复制引用",cx,move|s,_,c|{
                    if let Some(text)=s.doc.text().get(reference.source.clone()){c.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));}
                }))
                .child(button("note-image-size",match next{ImageSize::Fit=>"适宽",ImageSize::Compact=>"紧凑",ImageSize::Title=>"仅标题"},cx,move|s,_,_|{
                    if !pic.key.is_empty(){s.mutate(Mutation::ImageSize(pic.key.clone(),next));}
                })));
        }

        if let Some(pic)=self.preview.as_ref(){
            body=body.child(div().absolute().inset_0().bg(rgb(0x1c2027)).flex().flex_col().items_center()
                .child(button("note-close-preview","返回便签 Esc",cx,|s,w,c|{s.preview=None;s.focus(w,c);c.notify();}))
                .child(img(pic.draw.clone()).object_fit(gpui::ObjectFit::Contain).size_full()));
        }

        let mut root=div().id("note-root").size_full().relative().tab_group().flex().flex_col().overflow_hidden().text_color(ink)
            .on_key_down(cx.listener(Self::key)).child(header).child(body);
        if let Some(message)=self.problem.clone(){
            root=root.child(div().flex().items_center().justify_between().text_xs().bg(strip).child(message)
                .child(button("note-retry","重试",cx,|s,_,c|{s.recoverable=false;s.start_save(c);}))
                .child(button("note-save-as","另存",cx,|s,_,c|s.save_as(c))));
        }else if self.recovery.is_some(){
            root=root.child(div().flex().items_center().justify_between().text_xs().bg(strip).child("找到未覆盖原文的恢复稿")
                .child(button("note-view-recovery","恢复稿另存",cx,|s,_,c|{
                    if let Some(draft)=s.recovery.clone(){
                        c.spawn(async move|this,c|{
                            let Some(file)=rfd::AsyncFileDialog::new().set_file_name("便签恢复稿.md").save_file().await else{return;};
                            let path=file.path().to_owned();
                            let ok=c.background_executor().spawn(async move{crate::store::atomic_new(&path,draft.as_bytes()).is_ok()}).await;
                            let _=this.update(c,|s,c|{s.problem=Some(if ok{"已另存恢复稿；未覆盖现有便签。"}else{"另存恢复稿失败。"}.into());c.notify();});
                        }).detach();
                    }
                })));
        }
        root
    }
}

impl EntityInputHandler for NoteView{
    // TSF / IME operate on the stable source, never on decorative pieces that
    // appear or vanish when the caret crosses a Markdown node.
    fn text_for_range(&mut self,range:Range<usize>,adjusted:&mut Option<Range<usize>>,_:&mut Window,_:&mut Context<Self>)->Option<String>{
        let text=self.doc.text();
        let bytes=document::bytes_at_utf16(text,range.start)..document::bytes_at_utf16(text,range.end);
        let actual=document::utf16_at_bytes(text,bytes.start)..document::utf16_at_bytes(text,bytes.end);
        if actual!=range{*adjusted=Some(actual);}
        text.get(bytes).map(str::to_owned)
    }
    fn selected_text_range(&mut self,_:bool,_:&mut Window,_:&mut Context<Self>)->Option<UTF16Selection>{
        let source=self.doc.selection.clone();
        Some(UTF16Selection{range:document::utf16_at_bytes(self.doc.text(),source.start)..
            document::utf16_at_bytes(self.doc.text(),source.end),reversed:self.doc.reversed()})
    }
    fn marked_text_range(&self,_:&mut Window,_:&mut Context<Self>)->Option<Range<usize>>{
        let marked=self.doc.marked()?;
        Some(document::utf16_at_bytes(self.doc.text(),marked.start)..document::utf16_at_bytes(self.doc.text(),marked.end))
    }
    fn unmark_text(&mut self,win:&mut Window,cx:&mut Context<Self>){
        if !self.visible || !self.doc.composing(){return;}
        let changed=self.doc.finish_composition(None); self.sync(changed,win,cx);
    }
    fn replace_text_in_range(&mut self,range:Option<Range<usize>>,text:&str,win:&mut Window,cx:&mut Context<Self>){
        if !self.accepts_text_input(win){return;}
        self.editing=true;
        let direct=range.is_none() && !self.doc.composing();
        let source=range.map(|r|document::bytes_at_utf16(self.doc.text(),r.start)..
            document::bytes_at_utf16(self.doc.text(),r.end)).unwrap_or_else(||self.doc.selection.clone());
        self.find_new_image|=text.len()<=4 && (text.ends_with(')')||text.ends_with(']'));
        let syntax=(self.exact_parse&&self.parsed_epoch==self.doc.content_epoch).then_some(&self.parsed);
        let changed=editing::type_text(&mut self.doc,source,text,direct,syntax);self.sync(changed,win,cx);
    }
    fn replace_and_mark_text_in_range(&mut self,range:Option<Range<usize>>,text:&str,
        selected:Option<Range<usize>>,win:&mut Window,cx:&mut Context<Self>){
        if !self.accepts_text_input(win){return;}
        self.editing=true;
        let source=range.map(|r|document::bytes_at_utf16(self.doc.text(),r.start)..
            document::bytes_at_utf16(self.doc.text(),r.end)).unwrap_or_else(||self.doc.selection.clone());
        self.doc.mark(source,text,selected);self.sync(false,win,cx);
    }
    fn bounds_for_range(&mut self, range:Range<usize>,_:Bounds<Pixels>,_:&mut Window,_:&mut Context<Self>)->Option<Bounds<Pixels>>{
        let guard=self.painted.borrow();
        let frame=guard.as_ref().filter(|p|p.layout.revision==self.shape_epoch)?;
        let source=document::bytes_at_utf16(self.doc.text(),range.start)..document::bytes_at_utf16(self.doc.text(),range.end);
        frame.bounds(self.projection.view_range(source))
    }
    fn character_index_for_point(&mut self,p:Point<Pixels>,_:&mut Window,_:&mut Context<Self>)->Option<usize>{
        self.at(p).map(|(visual,_)|document::utf16_at_bytes(self.doc.text(),self.projection.source_at(visual,true)))
    }
}
