//! Scrollable GPUI editor for a single portable Markdown document.
use gpui::{canvas, div, img, point, prelude::*, px, rgb, Bounds, ClipboardEntry, ClipboardItem,
    Context, ElementInputHandler, EntityInputHandler, ExternalPaths, FocusHandle, Hsla, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollWheelEvent, UTF16Selection,
    Window, WindowBackgroundAppearance};
use std::{cell::{Cell, RefCell}, collections::BTreeSet, ops::Range, path::PathBuf, rc::Rc,
    sync::{Arc, atomic::{AtomicU64, Ordering}}, time::{Duration, Instant}};
use uuid::Uuid;

use super::{assets::{self, Picture}, document::{self, Document, ImageRef, Projection},
    layout::{Layout, Painted}, native, prefs::OPACITY_MIN, workspace::{self, ImageSize, Meta, Paper},
    Command, Handle, Io, Mutation};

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
    pub visible: bool,
    pub opacity: u8,
    high_contrast: bool,
    paper_alpha: bool,
    doc: Document,
    persisted: String,
    projection: Rc<Projection>,
    shape_epoch: u64,
    painted: Rc<RefCell<Option<Painted>>>,
    scroll: Rc<Cell<Pixels>>,
    follow: Rc<Cell<bool>>,
    focus: FocusHandle,
    drag: bool,
    hover: Option<ImageRef>,
    preview: Option<Picture>,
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
        meta:Meta,raw_hwnd:u64,read_only:bool,text:String,recovery:Option<String>,opacity:u8,cx:&mut Context<Self>)->Self{
        let doc=Document::new(text.clone());
        let projection=Rc::new(doc.project());
        let recovery=recovery.filter(|draft|draft!=&text);
        Self{ws,id,root,app_root,commands,io,meta,raw_hwnd,read_only,edits_held:false,visible:false,opacity,
            high_contrast:native::high_contrast(),paper_alpha:native::transparency(),
            doc,persisted:text,projection,shape_epoch:1,painted:Rc::new(RefCell::new(None)),
            scroll:Rc::new(Cell::new(px(0.))),follow:Rc::new(Cell::new(false)),focus:cx.focus_handle(),
            drag:false,hover:None,preview:None,requested:BTreeSet::new(),generation:Arc::new(AtomicU64::new(1)),
            changed_since:None,edited:Instant::now(),delayed:false,saving:false,recoverable:false,
            problem:None,recovery}
    }
    pub fn focus(&self,win:&mut Window,cx:&mut Context<Self>){win.focus(&self.focus,cx);}
    pub fn apply_meta(&mut self,meta:Meta,cx:&mut Context<Self>){
        let reshape=self.meta.paper!=meta.paper || self.meta.image_sizes!=meta.image_sizes;
        self.meta=meta;
        if reshape{self.shape_epoch=self.shape_epoch.wrapping_add(1);}
        cx.notify();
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
        if self.visible{
            self.visible=false;
            self.drag=false;
            self.hover=None;
            self.preview=None;
            self.generation.fetch_add(1,Ordering::Relaxed);
            self.requested.clear();
            if self.doc.composing(){self.doc.cancel_composition();self.reproject();}
            // Keep the small logical layout of still-open notes for a warm recall.
            // No new frames are requested while hidden; actual Close destroys this view.
            native::hide(self.raw_hwnd);
        }
        self.flush(cx);
    }
    pub fn hold_edits(&mut self,held:bool,cx:&mut Context<Self>){
        if self.edits_held==held{return;}
        self.edits_held=held;
        if held && self.doc.composing(){self.doc.cancel_composition();self.reproject();}
        cx.notify();
    }
    fn can_edit(&self)->bool{!self.read_only && !self.edits_held}
    pub fn terminal_ready(&self)->bool {
        !self.saving && (self.changed_since.is_none() || self.recoverable)
    }
    pub fn durable(&self)->bool{!self.saving && self.changed_since.is_none()}
    pub fn flush(&mut self,cx:&mut Context<Self>){
        let composing=self.doc.composing();
        if composing{self.doc.cancel_composition();self.reproject();cx.notify();}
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
    fn reproject(&mut self){
        self.projection=Rc::new(self.doc.project());
        self.shape_epoch=self.shape_epoch.wrapping_add(1);
    }
    fn sync(&mut self,changed:bool,win:&mut Window,cx:&mut Context<Self>){
        self.reproject();
        self.follow.set(true);
        if changed {self.dirty(cx);}
        win.notify_text_input_changed(&self.focus);
        win.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn selection(&mut self,win:&mut Window,cx:&mut Context<Self>){
        self.follow.set(true);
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

    fn pointer_down(&mut self,event:&MouseDownEvent,win:&mut Window,cx:&mut Context<Self>){
        self.focus(win,cx);
        if self.doc.composing(){return;}
        let Some((index,image))=self.at(event.position)else{return;};
        let before=self.doc.literal.clone();
        let set=self.projection.source_at(index,true);
        if let Some(image)=image.filter(|_|!event.modifiers.shift){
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
    fn import(&mut self,files:Vec<PathBuf>,bitmap:Option<Vec<u8>>,choose:bool,cx:&mut Context<Self>){
        if !self.can_edit() || self.doc.composing(){return;}
        let doc_rev=self.doc.revision;
        let position=self.doc.selection.clone();
        let root=self.root.clone();
        let gate=self.io.images.clone();
        cx.spawn(async move|editor,cx|{
            let files=if choose{
                let Some(paths)=rfd::AsyncFileDialog::new().add_filter("PNG / JPEG",&["png","jpg","jpeg"]).pick_files().await else{return;};
                paths.into_iter().map(|h|h.path().to_owned()).collect()
            }else{files};
            let (targets,failures)=cx.background_executor().spawn(async move{
                let _permit=gate.acquire().await;
                if let Some(bytes)=bitmap{
                    if let Ok(target)=assets::import_bytes(&root,&bytes){return (vec![target],0);}
                    return (vec![],1);
                }
                assets::imports(&root,files)
            }).await;
            let _=editor.update(cx,|note,cx|{
                if !note.can_edit() || note.doc.revision!=doc_rev || note.doc.composing(){
                    note.problem=Some("导入时正文已变，图片已保留在附件目录，不覆盖输入。".into());cx.notify();return;
                }
                if !targets.is_empty(){
                    let refs=targets.into_iter().map(|dest|format!("![图片]({dest})")).collect::<Vec<_>>().join("\n");
                    if note.doc.replace(position,&refs){
                        note.reproject();note.dirty(cx);note.follow.set(true);
                    }else{note.problem=Some("便签已达正文容量，原图仍保留。".into());}
                }
                if failures>0{note.problem=Some("部分图片无法导入，仅支持本地 PNG/JPEG 及限额内图像。".into());}
                cx.notify();
            });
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
        if key=="tab"{
            if mods.shift{win.focus_prev(cx);}else{win.focus_next(cx);}
            cx.stop_propagation();return;
        }
        if !self.focus.is_focused(win){return;}
        let old_literal=self.doc.literal.clone();
        let mut changed=false;
        match (mods.control,key){
            (true,"n") if !self.edits_held=>self.commands.send(Command::New(Some(self.ws),self.meta.group)),
            (true,"a")=>self.doc.select(0..self.doc.text().len(),false),
            (true,"c"|"x")=>{
                if let Some(pic)=self.selected_image().filter(|_|key=="c"){
                    self.copy_bitmap(pic,cx);
                }else if !self.doc.selection.is_empty(){
                    cx.write_to_clipboard(ClipboardItem::new_string(self.doc.text()[self.doc.selection.clone()].to_owned()));
                    if key=="x" && self.can_edit() {changed=self.doc.replace(self.doc.selection.clone(),"");}
                }
            }
            (true,"v") if self.can_edit()=>{
                if let Some(clip)=cx.read_from_clipboard(){
                    if clip.entries().iter().any(|entry|matches!(entry,ClipboardEntry::Image(_)|ClipboardEntry::ExternalPaths(_))){
                        let mut bitmap=None;let mut paths=vec![];
                        for entry in clip.into_entries(){
                            match entry{ClipboardEntry::Image(image)=>{bitmap=Some(image.bytes);break;},
                                ClipboardEntry::ExternalPaths(files)=>paths.extend(files.0.iter().cloned()),_=>{}}
                        }
                        self.import(paths,bitmap,false,cx);
                    }else if let Some(text)=clip.text(){changed=self.doc.replace(self.doc.selection.clone(),&text);}
                }
            }
            (true,"z"|"y") if self.can_edit()=>{changed=self.doc.undo(key=="y" || mods.shift);}
            (false,"backspace"|"delete") if self.can_edit()=>{changed=self.doc.delete(&self.projection,key=="backspace");}
            (false,"enter") if self.can_edit()=>{changed=self.doc.replace(self.doc.selection.clone(),"\n");}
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
        if self.high_contrast{
            return (rgb(0xffffff).into(),rgb(0xffffff).into(),rgb(0x000000).into(),rgb(0x9ed3ff).into(),rgb(0xe6e6e6).into());
        }
        let (paper,strip)=match self.meta.paper{
            Paper::Yellow=>(0xfff6cf,0xf2dea0),Paper::Blue=>(0xeaf4ff,0xc8deef),Paper::Green=>(0xf0f8d7,0xd9e9b9),
            Paper::Rose=>(0xffedf0,0xf0cdd5),Paper::Plain=>(0xf8f7f4,0xe2ddd2),
        };
        let alpha=if self.paper_alpha{f32::from(self.opacity.clamp(OPACITY_MIN,100))/100.}else{1.};
        (rgb(paper).opacity(alpha).into(),rgb(strip).into(),rgb(0x282519).into(),
            rgb(0xabc9ee).into(),rgb(0xeee6cc).into())
    }
}

pub fn button<T:'static>(id:&'static str,label:impl Into<gpui::SharedString>,cx:&Context<T>,
    click:impl Fn(&mut T,&mut Window,&mut Context<T>)+'static)->gpui::Stateful<gpui::Div>{
    div().id(id).px_2().py_1().rounded(px(4.)).cursor_pointer()
        .hover(|s|s.bg(rgb(0xb4c6e0))).focus_visible(|s|s.border_1().border_color(rgb(0x3671b2)))
        .tab_index(0).child(label.into()).on_click(cx.listener(move|this,_,w,c|{c.stop_propagation();click(this,w,c);}))
}

impl Render for NoteView{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let (paper,strip,ink,selection,placeholder)=self.theme();
        let caption=canvas(|_,_,_|(),|bounds,_,win,_|native::paint_caption(win,bounds))
            .absolute().size_full();
        let mut title=div().relative().flex_1().min_w_0().h_full().flex().items_center().overflow_hidden()
            .child(caption).child(self.meta.name().to_owned());
        if self.read_only{title=title.child(" · 只读");}else if self.edits_held{title=title.child(" · 正在保存");}
        let close=button("note-close","关闭 ×",cx,|s,_,_|s.mutate(Mutation::Close));
        let pin=button("note-pin",if self.meta.pinned{"取消固定"}else{"固定"},cx,|s,_,_|s.mutate(Mutation::Pin(!s.meta.pinned)));
        let source=button("note-source",if self.doc.raw{"预览"}else{"原文"},cx,|s,w,c|{
            if !s.doc.composing(){s.doc.raw=!s.doc.raw;s.doc.literal=None;s.focus(w,c);s.sync(false,w,c);}
        });
        let image=button("note-insert-image","+ 图",cx,|s,_,c|s.import(vec![],None,true,c));
        let header=div().flex().items_center().h(px(35.)).px_2().flex_none().text_sm().bg(strip).text_color(ink)
            .child(title).child(image).child(source).child(pin).child(close);
        let focus=self.focus.clone();
        let model=cx.entity();
        let painter=model.clone();
        let computed=self.painted.clone();
        let previous=self.painted.clone();
        let scroll=self.scroll.clone();
        let follow=self.follow.clone();
        let mut body=div().id("notes-editor").tab_index(0).track_focus(&focus).relative().flex_1().min_h_0().w_full()
            .overflow_hidden().cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left,cx.listener(Self::pointer_down))
            .on_mouse_move(cx.listener(Self::pointer_move))
            .on_mouse_up(MouseButton::Left,cx.listener(|s,_,_,_|s.drag=false))
            .on_mouse_up_out(MouseButton::Left,cx.listener(|s,_,_,_|s.drag=false))
            .on_scroll_wheel(cx.listener(|s,event:&ScrollWheelEvent,_,c|{
                let delta=event.delta.pixel_delta(px(22.));
                s.scroll.set((s.scroll.get()-delta.y).max(px(0.)));
                s.follow.set(false);c.stop_propagation();c.notify();
            }))
            .on_drop(cx.listener(|s,files:&ExternalPaths,_,c|s.import(files.0.iter().cloned().collect(),None,false,c)))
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
                    if follow.replace(false){
                        if let Some((caret,height))=layout.pos(note.projection.view_at(note.doc.cursor())){
                            if caret.y<offset{offset=caret.y;}
                            if caret.y+height>offset+bounds.size.height{offset=caret.y+height-bounds.size.height;}
                            offset=offset.clamp(px(0.),max);
                        }
                    }
                    scroll.set(offset);
                    Painted{layout,area:bounds,scroll:offset}
                },
                move |bounds,frame,win,app|{
                    let (selected,marked,caret,targets,focus,io,workspace)={
                        let note=painter.read(app);
                        let active=note.focus.is_focused(win);
                        let selected=if active||note.hover.is_some(){note.projection.view_range(note.doc.selection.clone())}else{0..0};
                        let marked=note.doc.marked().map(|range|note.projection.view_range(range));
                        let caret=(active && selected.is_empty() && note.preview.is_none()).then(||note.projection.view_at(note.doc.cursor()));
                        let targets:Vec<_>=frame.visible_images()
                            .filter(|img|!note.requested.contains(&img.target)&&note.io.get(note.ws,&img.target).is_none())
                            .map(|img|img.target.clone()).take(4).collect();
                        (selected,marked,caret,targets,note.focus.clone(),note.io.clone(),note.ws)
                    };
                    frame.draw(selected,marked,caret,(selection,ink,placeholder),|asset|io.get(workspace,asset).flatten(),win,app);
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

        let mut root=div().id("note-root").size_full().relative().tab_group().flex().flex_col().p(px(5.)).overflow_hidden().bg(paper).text_color(ink)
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
    fn text_for_range(&mut self,range:Range<usize>,adjusted:&mut Option<Range<usize>>,_:&mut Window,_:&mut Context<Self>)->Option<String>{
        let text=&self.projection.text;
        let bytes=document::bytes_at_utf16(text,range.start)..document::bytes_at_utf16(text,range.end);
        let actual=document::utf16_at_bytes(text,bytes.start)..document::utf16_at_bytes(text,bytes.end);
        if actual!=range{*adjusted=Some(actual);}
        text.get(bytes).map(str::to_owned)
    }
    fn selected_text_range(&mut self,_:bool,_:&mut Window,_:&mut Context<Self>)->Option<UTF16Selection>{
        let view=self.projection.view_range(self.doc.selection.clone());
        Some(UTF16Selection{range:document::utf16_at_bytes(&self.projection.text,view.start)..
            document::utf16_at_bytes(&self.projection.text,view.end),reversed:self.doc.reversed()})
    }
    fn marked_text_range(&self,_:&mut Window,_:&mut Context<Self>)->Option<Range<usize>>{
        let view=self.projection.view_range(self.doc.marked()?);
        Some(document::utf16_at_bytes(&self.projection.text,view.start)..document::utf16_at_bytes(&self.projection.text,view.end))
    }
    fn unmark_text(&mut self,win:&mut Window,cx:&mut Context<Self>){
        let changed=self.doc.finish_composition(None); self.sync(changed,win,cx);
    }
    fn replace_text_in_range(&mut self,range:Option<Range<usize>>,text:&str,win:&mut Window,cx:&mut Context<Self>){
        if !self.can_edit(){return;}
        let source=range.map(|r|self.projection.source_range(document::bytes_at_utf16(&self.projection.text,r.start)..
            document::bytes_at_utf16(&self.projection.text,r.end))).unwrap_or_else(||self.doc.selection.clone());
        let changed=self.doc.replace(source,text);self.sync(changed,win,cx);
    }
    fn replace_and_mark_text_in_range(&mut self,range:Option<Range<usize>>,text:&str,
        selected:Option<Range<usize>>,win:&mut Window,cx:&mut Context<Self>){
        if !self.can_edit(){return;}
        let source=range.map(|r|self.projection.source_range(document::bytes_at_utf16(&self.projection.text,r.start)..
            document::bytes_at_utf16(&self.projection.text,r.end))).unwrap_or_else(||self.doc.selection.clone());
        self.doc.mark(source,text,selected);self.sync(false,win,cx);
    }
    fn bounds_for_range(&mut self, range:Range<usize>,_:Bounds<Pixels>,_:&mut Window,_:&mut Context<Self>)->Option<Bounds<Pixels>>{
        let guard=self.painted.borrow();
        let frame=guard.as_ref().filter(|p|p.layout.revision==self.shape_epoch)?;
        frame.bounds(document::bytes_at_utf16(&self.projection.text,range.start)..document::bytes_at_utf16(&self.projection.text,range.end))
    }
    fn character_index_for_point(&mut self,p:Point<Pixels>,_:&mut Window,_:&mut Context<Self>)->Option<usize>{
        self.at(p).map(|(visual,_)|document::utf16_at_bytes(&self.projection.text,visual))
    }
}
