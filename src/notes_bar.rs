//! One fixed floating strip. The compact owned popup and the embedded
//! Workbench hub are different presentations of the same controller data.
use gpui::{div, prelude::*, px, rgb, uniform_list, Context, Entity, FocusHandle,
    KeyDownEvent, Task, UniformListScrollHandle, Window, WindowBackgroundAppearance};
use rolan_ui::field::Field;
use std::{collections::{BTreeMap,BTreeSet}, ops::Range, rc::Rc,path::PathBuf,time::Duration};
use uuid::Uuid;
use rolan_core::geometry::Rect;
use super::{editor::{button,caption,chrome_edge,icon_button}, native::{self,Control}, prefs::Prefs,
    workspace::{Catalog,Meta,Paper}, Command, Handle, Mutation, Picker};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Pane { File, View, Settings, Manage }

#[derive(Clone, Copy, Ord, PartialOrd, PartialEq, Eq, Debug)]
enum Filter { All, Ungrouped, Group(Uuid), Trash }

#[derive(Clone, Copy)]
enum Form { AddGroup, RenameGroup(Uuid), NoteTitle(Uuid) }

#[derive(Clone,Copy)]
enum FileAction{Pick(Picker),Reveal,Switch(Uuid)}
#[derive(Clone)]
struct FileRow{id:gpui::SharedString,label:gpui::SharedString,action:FileAction,enabled:bool}


#[derive(Default, Clone, PartialEq, Eq)]
pub struct Data {
    pub prefs: Rc<Prefs>,
    pub catalog: Option<Rc<Catalog>>,
    pub visible: bool,
    pub effective_opacity:u8,
    pub pref_revision:u64,
    pub read_only: bool,
    pub feedback: Option<String>,
    pub loading: bool,
    pub bound: bool,
    pub picker_pending: bool,
}

fn observe<T:'static>(state:&Entity<Data>,cx:&mut Context<T>){
    cx.observe(state,|_,_,c|c.notify()).detach();
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
#[repr(u8)]
pub enum BarMode { Expanded, Manual, Automatic }
impl BarMode{
    pub fn folded(self)->bool{self!=Self::Expanded}
}

const BAR_LEAVE:Duration=Duration::from_millis(850);

pub struct Bar {
    pub hwnd:u64,
    mode:BarMode,
    expanded:Rect,
    epoch:u64,
    idle:Option<Task<()>>,
    handle:Handle,
    data:Entity<Data>,
    focus:FocusHandle,
    high:bool,
    translucent:bool,
    fixture:bool,
}
impl Bar {
    pub fn new(hwnd:u64,expanded:Rect,handle:Handle,data:Entity<Data>,cx:&mut Context<Self>)->Self{
        observe(&data,cx);
        let folded=data.read(cx).prefs.bar_manually_collapsed&&native::bar_folded(hwnd,true);
        let mode=if folded{BarMode::Manual}else{BarMode::Expanded};
        if folded{native::set_bounds(hwnd,native::bar_tab(hwnd,expanded));native::bar_geometry(hwnd);}
        Self{hwnd,mode,expanded,epoch:0,idle:None,handle,data,focus:cx.focus_handle(),
            high:native::high_contrast(),translucent:native::transparency(),fixture:native::fixture_opt_in()}
    }
    pub fn mode(&self)->BarMode{self.mode}
    pub fn stop_leave(&mut self){
        self.epoch=self.epoch.wrapping_add(1);
        self.idle=None;
    }
    pub fn hide(&mut self){self.stop_leave();native::hide(self.hwnd);}
    pub fn set_frame(&mut self,wide:Rect,w:&mut Window,c:&mut Context<Self>){
        self.expanded=wide;
        let frame=if self.mode.folded(){native::bar_tab(self.hwnd,wide)}else{wide};
        if native::actual(self.hwnd)!=Some(frame){native::set_bounds(self.hwnd,frame);}
        native::bar_geometry(self.hwnd);
        w.bounds_changed(c);c.notify();
    }
    pub fn change_mode(&mut self,next:BarMode,w:&mut Window,c:&mut Context<Self>){
        self.stop_leave();
        if self.mode==next{return;}
        if !self.mode.folded(){self.expanded=native::actual(self.hwnd).unwrap_or(self.expanded);}
        if !native::bar_folded(self.hwnd,next.folded()){return;}
        self.mode=next;
        self.set_frame(self.expanded,w,c);
    }
    pub fn contact(&mut self,enabled:bool,c:&mut Context<Self>){
        self.stop_leave();
        if !enabled || !self.handle.shown() || self.mode.folded() || native::bar_busy(self.hwnd){return;}
        let epoch=self.epoch;
        let handle=self.handle.clone();
        self.idle=Some(c.spawn(async move|_,cx|{
            cx.background_executor().timer(BAR_LEAVE).await;
            handle.send(Command::BarIdle(epoch));
        }));
    }
    pub fn may_fold(&self,epoch:u64)->bool{
        self.epoch==epoch && !self.mode.folded() && !native::bar_busy(self.hwnd)
    }
    pub fn focus(&self,w:&mut Window,cx:&mut Context<Self>){w.focus(&self.focus,cx);}
    pub fn appearance(&mut self,high:bool,translucent:bool,w:&mut Window,cx:&mut Context<Self>){
        if (self.high,self.translucent)!=(high,translucent){
            self.high=high;self.translucent=translucent;
            w.set_background_appearance(if translucent{WindowBackgroundAppearance::Transparent}else{WindowBackgroundAppearance::Opaque});
            cx.notify();
        }
    }
    fn open(&self,pane:Pane,control:Control){
        if let Some(anchor)=native::anchor(self.hwnd,control){self.handle.send(Command::Flyout(pane,anchor));}
    }
}
impl Render for Bar{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let d=self.data.read(cx);
        let title=d.catalog.as_ref().map(|c|c.name.clone()).unwrap_or_else(||
            if d.loading{"正在打开工作区…".into()}else{"便签".into()});
        if self.fixture{native::publish_fixture(self.hwnd,d.effective_opacity as u32|((self.mode as u32)<<8));}
        let palette=super::theme::Palette::chrome(self.high);
        let background=super::theme::Palette::surface(palette.header,d.effective_opacity,self.translucent);
        if self.mode.folded(){
            // The tiny native client region itself is the hover target.
            // No labelled visual button, second window or polling timer.
            return div().id("notes-bar-tab").size_full().tab_group().track_focus(&self.focus)
                .focusable().tab_stop(true).role(gpui::Role::Button).aria_label("便签工具栏热区（移入展开）")
                .bg(background).text_color(rgb(palette.ink)).flex().items_center().justify_center()
                .focus_visible(move|s|s.border_1().border_color(rgb(palette.focus)))
                .on_key_down(cx.listener(|s,event:&KeyDownEvent,w,c|match event.keystroke.key.as_str(){
                    "enter"|"space"=>{s.handle.send(Command::BarFold(false));c.stop_propagation();}
                    "tab"=>{if event.keystroke.modifiers.shift{w.focus_prev(c);}else{w.focus_next(c);}c.stop_propagation();}
                    _=>{}
                }))
                .child(div().w(px(36.)).h(px(2.)).rounded(px(1.)).bg(rgb(palette.edge)));
        }
        div().id("pa-notes-bar").relative().tab_group().track_focus(&self.focus).size_full().flex().items_center().px_2().gap_2()
            .bg(background).text_color(rgb(palette.ink))
            .on_key_down(cx.listener(|s,event:&KeyDownEvent,w,c|match event.keystroke.key.as_str(){
                "escape"=>{s.handle.send(Command::BarFold(true));c.stop_propagation();}
                "tab"=>{if event.keystroke.modifiers.shift{w.focus_prev(c);}else{w.focus_next(c);}c.stop_propagation();}
                "n" if event.keystroke.modifiers.control=>{s.handle.send(Command::New(None,None));c.stop_propagation();}
                _=>{}
            }))
            .child(caption())
            .child(icon_button("notes-file","文件",Control::File,None,cx,palette,|s,_,_|s.open(Pane::File,Control::File)))
            .child(icon_button("notes-view","查看便签",Control::View,None,cx,palette,|s,_,_|s.open(Pane::View,Control::View)))
            .child(icon_button("notes-new","新建便签",Control::New,None,cx,palette,|s,_,_|s.handle.send(Command::New(None,None))))
            .child(icon_button("notes-settings","便签设置",Control::Settings,None,cx,palette,|s,_,_|s.open(Pane::Settings,Control::Settings)))
            .child(div().flex_1().min_w_0().overflow_hidden().truncate().text_sm().child(title))
            .child(icon_button("notes-hide","收起便签工具栏",Control::Hide,None,cx,palette,|s,_,_|s.handle.send(Command::BarFold(true))))
            .child(chrome_edge(palette))
    }
}

#[derive(Default)]
struct Index {
    groups:Vec<(Filter,String)>,
    rows:BTreeMap<Filter,Vec<Uuid>>,
}
impl Index{
    fn build(catalog:Option<&Catalog>)->Self{
        let mut this=Self::default();
        this.groups.extend([(Filter::All,"全部便签".into()),(Filter::Ungrouped,"未分组".into())]);
        let Some(ws)=catalog else{return this;};
        let mut groups:Vec<_>=ws.groups.iter().map(|(&id,n)|(Filter::Group(id),n.clone())).collect();
        groups.sort_unstable_by(|a,b|a.1.cmp(&b.1).then_with(||a.0.cmp(&b.0)));
        this.groups.extend(groups);
        for (&id,n) in &ws.notes{
            if n.trashed{this.rows.entry(Filter::Trash).or_default().push(id);}
            else{
                this.rows.entry(Filter::All).or_default().push(id);
                this.rows.entry(n.group.map_or(Filter::Ungrouped,Filter::Group)).or_default().push(id);
            }
        }
        for names in this.rows.values_mut(){
            names.sort_unstable_by(|a,b|{
                let aa=&ws.notes[a];let bb=&ws.notes[b];
                (!aa.pinned,!aa.open,aa.name(),a).cmp(&(!bb.pinned,!bb.open,bb.name(),b))
            });
        }
        this
    }
}

pub struct Flyout {
    pub hwnd:u64,
    pub serial:u64,
    hub:bool,
    fixture:bool,
    handle:Handle,
    focus:FocusHandle,
    search:Entity<Field>,
    field:Entity<Field>,
    edit:Entity<Field>,
    pane:Pane,
    filter:Filter,
    groups_at:usize,
    rows_at:usize,
    opened_group:bool,
    in_rows:bool,
    flip:bool,
    file_at:usize,
    file_scroll:UniformListScrollHandle,
    group_scroll:UniformListScrollHandle,
    row_scroll:UniformListScrollHandle,
    selected:Option<Uuid>,
    trash_selected:BTreeSet<Uuid>,
    purge_prompt:Option<(Uuid,Vec<Uuid>)>,
    form:Option<Form>,
    data:Data,
    index:Index,
    matches:Rc<Vec<Uuid>>,
    draft_opacity:u8,
    draft_enabled:bool,
    draft_login:bool,
    draft_auto_collapse:bool,
    draft_delete_line:bool,
    draft_indent_spaces:u8,
    draft_indent_tabs:bool,
    fixture_save_clicks:u8,
    draft_revision:u64,
    lease:u64,
}
impl Flyout{
    pub fn new(hwnd:u64,handle:Handle,state:Entity<Data>,cx:&mut Context<Self>)->Self{
        let search=cx.new(|c|Field::new("搜索便签",String::new(),c));
        cx.observe(&search,|this,_,c|{
            this.rows_at=0;
            if !this.hub && this.pane==Pane::View && !this.search.read(c).text().is_empty(){
                this.filter=Filter::All;this.groups_at=0;this.opened_group=true;this.in_rows=true;
            }
            this.rebuild_rows(c);
            if !this.hub && this.opened_group{this.handle.send(Command::MenuLayout(this.serial));}
            c.notify();
        }).detach();
        cx.observe(&state,|this,state,c|{
            let data=state.read(c).clone();
            this.update(data,c);
        }).detach();
        let data=state.read(cx).clone();
        let index=Index::build(data.catalog.as_deref());
        let draft_auto_collapse=data.prefs.auto_collapse_bar;
        let draft_delete_line=data.prefs.delete_line_hotkey;
        let draft_indent_spaces=data.prefs.indent_spaces;let draft_indent_tabs=data.prefs.indent_tabs;
        let mut this=Self{hwnd,serial:0,hub:hwnd==0,fixture:hwnd!=0 && native::fixture_opt_in(),handle,focus:cx.focus_handle(),search,
            field:cx.new(|c|Field::new("例：Shift+F1",String::new(),c)),
            edit:cx.new(|c|Field::new("名称",String::new(),c)),
            pane:if hwnd==0{Pane::Manage}else{Pane::View},filter:Filter::All,groups_at:0,rows_at:0,
            opened_group:false,in_rows:false,flip:false,file_at:0,file_scroll:Default::default(),group_scroll:Default::default(),row_scroll:Default::default(),
            selected:None,trash_selected:BTreeSet::new(),purge_prompt:None,form:None,data,index,matches:Rc::new(Vec::new()),draft_opacity:90,draft_enabled:false,
            draft_login:false,draft_auto_collapse,draft_delete_line,draft_indent_spaces,draft_indent_tabs,fixture_save_clicks:0,draft_revision:0,lease:0};
        this.rebuild_rows(cx);
        this
    }
    pub fn set_flip(&mut self,flip:bool,cx:&mut Context<Self>){if self.flip!=flip{self.flip=flip;cx.notify();}}
    fn update(&mut self,data:Data,cx:&mut Context<Self>){
        let new_catalog=match (&self.data.catalog,&data.catalog){
            (Some(a),Some(b))=>!Rc::ptr_eq(a,b),(None,None)=>false,_=>true
        };
        let replaced=self.ws()!=data.catalog.as_ref().map(|c|c.id);
        if replaced||!data.visible{self.trash_selected.clear();self.purge_prompt=None;}
        if replaced{self.filter=Filter::All;self.form=None;self.selected=None;self.groups_at=0;self.rows_at=0;self.opened_group=false;self.in_rows=false;}
        self.data=data;
        if new_catalog{
            self.index=Index::build(self.data.catalog.as_deref());
            self.rebuild_rows(cx);
            if !self.hub && self.serial!=0{self.handle.send(Command::MenuLayout(self.serial));}
        }
        if self.pane==Pane::Settings && self.draft_revision!=self.data.pref_revision{
            self.load_draft(cx);
        }
        cx.notify();
    }
    fn ws(&self)->Option<Uuid>{self.data.catalog.as_ref().map(|w|w.id)}
    fn group(&self)->Option<Uuid>{if let Filter::Group(id)=self.filter{Some(id)}else{None}}
    fn rebuild_rows(&mut self,cx:&gpui::App){
        let value=self.search.read(cx).text().to_lowercase();
        let Some(ws)=self.data.catalog.as_deref()else{self.matches=Rc::new(Vec::new());self.trash_selected.clear();self.purge_prompt=None;return;};
        let ids=self.index.rows.get(&self.filter).map_or(&[][..],|row|row.as_slice());
        self.matches=Rc::new(ids.iter().copied().filter(|id|{
            value.is_empty() || ws.notes[id].name().to_lowercase().contains(&value) ||
                ws.notes[id].group.and_then(|group|ws.groups.get(&group)).is_some_and(|name|name.to_lowercase().contains(&value))
        }).collect());
        let old=self.trash_selected.len();
        if self.filter==Filter::Trash{
            let shown:BTreeSet<_>=self.matches.iter().copied().collect();
            self.trash_selected.retain(|id|shown.contains(id));
        }else{self.trash_selected.clear();}
        if old!=self.trash_selected.len(){self.purge_prompt=None;}
    }
    fn load_draft(&mut self,cx:&mut Context<Self>){
        self.draft_opacity=self.data.prefs.opacity;
        self.draft_enabled=self.data.prefs.enabled;
        self.draft_login=self.data.prefs.login;
        self.draft_auto_collapse=self.data.prefs.auto_collapse_bar;
        self.draft_delete_line=self.data.prefs.delete_line_hotkey;
        self.draft_indent_spaces=self.data.prefs.indent_spaces;self.draft_indent_tabs=self.data.prefs.indent_tabs;
        self.draft_revision=self.data.pref_revision;
        self.lease=self.handle.lease();
        self.field.update(cx,|f,c|{
            f.input=rolan_core::textinput::SearchInput::new(self.data.prefs.hotkey.clone());c.notify();
        });
    }
    fn preview(&self){
        self.handle.send(Command::Preview{lease:self.lease,revision:self.draft_revision,value:self.draft_opacity});
    }
    pub fn end(&mut self,cx:&mut Context<Self>){
        if self.pane==Pane::Settings && self.lease!=0{
            self.handle.send(Command::CancelPreview(self.lease));self.lease=0;
        }
        self.serial=0;self.form=None;self.selected=None;cx.notify();
    }
    pub fn present(&mut self,pane:Pane,serial:u64,w:&mut Window,cx:&mut Context<Self>){
        self.end(cx);
        self.serial=serial;
        self.set_pane(pane,w,cx);
    }
    fn set_pane(&mut self,pane:Pane,w:&mut Window,cx:&mut Context<Self>){
        if self.pane==Pane::Settings && self.lease!=0{self.handle.send(Command::CancelPreview(self.lease));self.lease=0;}
        self.pane=pane;self.form=None;self.selected=None;self.trash_selected.clear();self.purge_prompt=None;
        self.file_at=0;self.file_scroll.scroll_to_item(0,gpui::ScrollStrategy::Top);
        self.filter=Filter::All;self.groups_at=0;self.rows_at=0;self.opened_group=false;self.in_rows=false;
        self.search.update(cx,|f,c|{f.input=rolan_core::textinput::SearchInput::new(String::new());c.notify();});
        self.rebuild_rows(cx);
        if pane==Pane::Settings{self.fixture_save_clicks=0;self.load_draft(cx);}
        w.focus(&self.focus,cx);
        cx.notify();
    }
    pub fn dimensions(&self)->(i32,i32){
        match self.pane{
            Pane::File=>(260, (4+self.data.prefs.workspaces.len().min(5))as i32*30+38),Pane::Settings=>(362,394),Pane::Manage=>(586,350),
            Pane::View=>{
                let rows=self.index.groups.len().max(if self.opened_group{self.matches.len()+1}else{0});
                (if self.opened_group{480}else{199},(81+30*rows.min(8)as i32).max(146))
            }
        }
    }
    fn select_group(&mut self,index:usize,enter:bool,cx:&mut Context<Self>){
        let Some((filter,_))=self.index.groups.get(index)else{return;};
        let refresh=*filter!=self.filter || !self.opened_group;
        if refresh{
            self.groups_at=index;self.filter=*filter;self.opened_group=true;self.rows_at=0;self.rebuild_rows(cx);
            self.row_scroll.scroll_to_item(0,gpui::ScrollStrategy::Top);
            if !self.hub{self.handle.send(Command::MenuLayout(self.serial));}
        }
        if enter{self.in_rows=true;cx.notify();}else if refresh{cx.notify();}
    }
    fn filter(&mut self,f:Filter,cx:&mut Context<Self>){
        self.filter=f;self.rows_at=0;self.selected=None;self.form=None;self.trash_selected.clear();self.purge_prompt=None;self.rebuild_rows(cx);cx.notify();
    }
    fn close_menu(&self,focus:bool){
        if !self.hub{self.handle.send(Command::DismissMenu(self.serial,focus));}
    }
    fn open_row(&mut self,id:Uuid,_:&mut Window,cx:&mut Context<Self>){
        if let Some(ws)=self.ws(){
            if self.filter==Filter::Trash{
                self.toggle_trash(id,cx);return;
            }
            if self.hub && !self.data.visible{self.handle.send(Command::Show);}
            self.close_menu(false);
            self.handle.send(Command::Open(ws,id));
        }
    }
    fn edit_name(&mut self,form:Form,value:String,win:&mut Window,cx:&mut Context<Self>){
        self.form=Some(form);
        self.edit.update(cx,|field,c|{
            field.input=rolan_core::textinput::SearchInput::new(value);
            field.focus(win,c);c.notify();
        });
        cx.notify();
    }
    fn commit_name(&mut self,cx:&mut Context<Self>){
        let Some(form)=self.form else{return;};
        let Some(ws)=self.ws()else{return;};
        let name=self.edit.read(cx).text().trim().to_owned();
        match form{
            Form::AddGroup=>self.handle.send(Command::Group(ws,None,Some(name))),
            Form::RenameGroup(id)=>self.handle.send(Command::Group(ws,Some(id),Some(name))),
            Form::NoteTitle(id)=>self.handle.send(Command::Mutate(ws,id,Mutation::Title(name))),
        }
        self.form=None;cx.notify();
    }
    fn save_settings(&mut self,cx:&mut Context<Self>){
        if self.fixture{self.fixture_save_clicks=self.fixture_save_clicks.saturating_add(1).min(15);cx.notify();}
        self.handle.send(Command::Settings {enabled:self.draft_enabled,login:self.draft_enabled && self.draft_login,
            hotkey:self.field.read(cx).text().trim().to_owned(),opacity:self.draft_opacity,
            auto_collapse_bar:self.draft_auto_collapse,delete_line_hotkey:self.draft_delete_line,
            indent_spaces:self.draft_indent_spaces,indent_tabs:self.draft_indent_tabs,
            lease:self.lease,revision:self.draft_revision});
    }
    fn key(&mut self,event:&KeyDownEvent,w:&mut Window,cx:&mut Context<Self>){
        let key=event.keystroke.key.as_str();
        if key=="escape"&&self.purge_prompt.take().is_some(){cx.notify();cx.stop_propagation();return;}
        if self.hub && key=="escape" && self.form.is_none(){return;}
        if event.keystroke.modifiers.control && key=="f" && matches!(self.pane,Pane::Manage|Pane::View){
            self.search.update(cx,|f,c|f.focus(w,c));cx.stop_propagation();return;
        }
        if event.keystroke.modifiers.control && key=="n"{
            if self.hub && !self.data.visible{self.handle.send(Command::Show);}
            self.handle.send(Command::New(self.ws(),self.group()));self.close_menu(false);cx.stop_propagation();return;
        }
        match key{
            "tab"=>if event.keystroke.modifiers.shift{w.focus_prev(cx);}else{w.focus_next(cx);},
            "escape" if self.form.is_some()=>{self.form=None;w.focus(&self.focus,cx);cx.notify();}
            "escape" if self.pane==Pane::View && self.opened_group=>{
                self.opened_group=false;self.in_rows=false;self.handle.send(Command::MenuLayout(self.serial));w.focus(&self.focus,cx);cx.notify();
            }
            "escape"=>self.close_menu(true),
            "enter" if self.form.is_some()=>self.commit_name(cx),
            "enter" if self.pane==Pane::Settings && self.field.read(cx).focused(w)=>self.save_settings(cx),
            "up"|"down"|"enter" if self.pane==Pane::File=>{
                let rows=self.file_rows();
                if key=="enter"{
                    if let Some(row)=rows.get(self.file_at).filter(|r|r.enabled){self.file_action(row.action);}
                }else if !rows.is_empty(){
                    let count=rows.len();
                    let at=self.file_at.min(count-1);
                    for step in 1..=count{
                        let i=if key=="up"{(at+count-step%count)%count}else{(at+step)%count};
                        if rows[i].enabled{
                            self.file_at=i;self.file_scroll.scroll_to_item(i,gpui::ScrollStrategy::Center);
                            cx.notify();break;
                        }
                    }
                }
            }
            "up"|"down"|"enter"|"left"|"right" if self.pane==Pane::View &&
                (self.focus.is_focused(w)||self.search.read(cx).focused(w))=>{
                if self.opened_group && self.in_rows{
                    match key{
                        "left"=>{self.in_rows=false;cx.notify();}
                        "enter"=>if let Some(id)=self.matches.get(self.rows_at).copied(){self.open_row(id,w,cx);},
                        "up"|"down"=>{
                            self.rows_at=if key=="up"{self.rows_at.saturating_sub(1)}
                                else{(self.rows_at+1).min(self.matches.len().saturating_sub(1))};
                            self.row_scroll.scroll_to_item(self.rows_at,gpui::ScrollStrategy::Center);
                            cx.notify();
                        }
                        _=>{}
                    }
                }else{
                    match key{
                        "enter"|"right"=>self.select_group(self.groups_at,true,cx),
                        "up"|"down"=>{
                            self.groups_at=if key=="up"{self.groups_at.saturating_sub(1)}
                                else{(self.groups_at+1).min(self.index.groups.len().saturating_sub(1))};
                            self.group_scroll.scroll_to_item(self.groups_at,gpui::ScrollStrategy::Center);
                            cx.notify();
                        }
                        _=>{}
                    }
                }
            }
            _=>return,
        }
        cx.stop_propagation();
    }

    fn file_rows(&self)->Vec<FileRow>{
        let ready=!self.data.picker_pending;
        let has=self.data.catalog.is_some();
        let mut rows=[
            ("notes-ws-create","新建工作区",FileAction::Pick(Picker::Create),ready),
            ("notes-ws-open","打开／重新定位",FileAction::Pick(Picker::Open),ready),
            ("notes-ws-explorer","打开目录",FileAction::Reveal,has),
            ("notes-ws-backup","备份工作区",FileAction::Pick(Picker::Backup),has&&ready),
        ].into_iter().map(|(id,label,action,enabled)|FileRow{id:id.into(),label:label.into(),action,enabled})
            .collect::<Vec<_>>();
        for loc in &self.data.prefs.workspaces{
            let current=Some(loc.id)==self.data.prefs.current;
            let label=if current{self.data.catalog.as_ref().map(|c|c.name.clone()).unwrap_or_else(||folder_label(&loc.path))}
                else{folder_label(&loc.path)};
            rows.push(FileRow{id:format!("notes-location-{}",loc.id).into(),
                label:format!("{}{}",if current{"✓  "}else{"    "},label).into(),
                action:FileAction::Switch(loc.id),enabled:ready});
        }
        rows
    }
    fn file_action(&self,action:FileAction){
        // Recheck the current controller snapshot; an old mouse/keyboard
        // event may arrive after the picker has already been opened.
        match action{
            FileAction::Pick(p) if !self.data.picker_pending&&(!matches!(p,Picker::Backup)||self.data.catalog.is_some())=>
                self.handle.send(Command::Pick(p)),
            FileAction::Reveal if self.data.catalog.is_some()=>self.handle.send(Command::Reveal),
            FileAction::Switch(id) if !self.data.picker_pending&&self.data.prefs.workspaces.iter().any(|w|w.id==id)=>
                self.handle.send(Command::Switch(id)),
            _=>{}
        }
    }
    fn file(&self,cx:&Context<Self>)->gpui::Div{
        let rows=Rc::new(self.file_rows());
        let count=rows.len();
        let palette=super::theme::Palette::chrome(native::high_contrast());
        let list=uniform_list("notes-file-actions",count,cx.processor(move|this,range:Range<usize>,_,c|{
            range.map(|i|{
                let row=&rows[i];let action=row.action;let enabled=row.enabled;
                div().id(row.id.clone()).role(gpui::Role::Button).aria_label(row.label.clone())
                    .h(px(30.)).w_full().flex().items_center().px_2().overflow_hidden()
                    .when(i==4,|el|el.border_t_1().border_color(rgb(palette.edge)))
                    .when(i==this.file_at&&enabled,|el|el.bg(rgb(palette.selected)))
                    .when(!enabled,|el|el.opacity(0.55))
                    .when(enabled,|el|el.focusable().tab_stop(true).cursor_pointer()
                        .focus_visible(move|s|s.border_1().border_color(rgb(palette.focus)))
                        .on_hover(c.listener(move|s,on:&bool,_,c|{if *on&&s.file_at!=i{s.file_at=i;c.notify();}}))
                        .on_click(c.listener(move|s,_,_,c|{
                            c.stop_propagation();s.file_at=i;s.file_action(action);
                        })))
                    .child(div().min_w_0().truncate().child(row.label.clone()))
            }).collect::<Vec<_>>()
        })).track_scroll(&self.file_scroll).flex_1().min_h_0();
        div().flex_1().min_h_0().flex().flex_col().gap_1()
            .when(self.data.picker_pending,|el|el.child("正在选择文件夹…"))
            .child(list)
    }

    fn settings(&self,cx:&Context<Self>)->gpui::Div{
        div().flex_1().flex().flex_col().gap_2()
            .child(div().flex().gap_1()
                .child(button("notes-enabled",if self.draft_enabled{"便签已启用"}else{"启用便签"},cx,|s,_,c|{
                    s.draft_enabled=!s.draft_enabled;if !s.draft_enabled{s.draft_login=false;}c.notify();
                }))
                .child(button("notes-login",if self.draft_login{"登录时注册热键"}else{"不登录自启"},cx,|s,_,c|{
                    s.draft_login=!s.draft_login;if s.draft_login{s.draft_enabled=true;}c.notify();
                })))
            .child(format!("全局热键（留空不注册） · {}",if self.data.bound{"当前已注册"}else{"当前未注册"}))
            .child(self.field.clone())
            .child("工具栏与便签共用背景不透明度；文字、图片和图标保持清晰")
            .child(div().flex().items_center().gap_2()
                .child(button("notes-opacity-less","降低背景不透明度",cx,|s,_,c|{
                    s.draft_opacity=s.draft_opacity.saturating_sub(5).max(60);
                    s.preview();c.notify();
                }))
                .child(rolan_ui::slider::slider("notes-opacity",60,5,self.draft_opacity,cx,|s,value,_|{
                    if s.draft_opacity!=value{s.draft_opacity=value;s.preview();}
                }))
                .child(button("notes-opacity-more","提高背景不透明度",cx,|s,_,c|{
                    s.draft_opacity=(s.draft_opacity+5).min(100);
                    s.preview();c.notify();
                })))
            .child(button("notes-auto-fold",if self.draft_auto_collapse{"工具栏自动收起：开"}else{"工具栏自动收起：关"},
                cx,|s,_,c|{s.draft_auto_collapse=!s.draft_auto_collapse;c.notify();}))
            .child(button("notes-delete-line",if self.draft_delete_line{"Ctrl+D 删除整行：开"}else{"Ctrl+D 删除整行：关"},
                cx,|s,_,c|{s.draft_delete_line=!s.draft_delete_line;c.notify();}))
            .child(div().flex().items_center().gap_1()
                .child(button("notes-indent-mode",if self.draft_indent_tabs{"缩进：制表符"}else{"缩进：空格"},
                    cx,|s,_,c|{s.draft_indent_tabs=!s.draft_indent_tabs;c.notify();}))
                .child(button("notes-indent-less","减少空格",cx,|s,_,c|{
                    s.draft_indent_spaces=s.draft_indent_spaces.saturating_sub(1).max(1);c.notify();
                }))
                .child(format!("{} 空格",self.draft_indent_spaces))
                .child(button("notes-indent-more","增加空格",cx,|s,_,c|{
                    s.draft_indent_spaces=(s.draft_indent_spaces+1).min(8);c.notify();
                })))
            .child(button("notes-save-settings","保存设置",cx,|s,_,c|s.save_settings(c)))
    }


    fn title(note:&Meta)->String{
        let marker=if note.trashed{"待恢复"}else if note.open && note.pinned{"置顶 · 已打开"}
            else if note.open{"已打开"}else if note.pinned{"置顶 · 已关闭"}else{"已关闭"};
        format!("{} · {marker}",note.name())
    }

    fn view(&self,cx:&Context<Self>)->gpui::Div{
        let groups=Rc::new(self.index.groups.clone());
        let len=groups.len();
        let actions=uniform_list("notes-menu-groups",len,cx.processor(move|this,range:Range<usize>,_,c|{
            range.map(|i|{
                let (filter,name)=&groups[i];
                let count=this.index.rows.get(filter).map_or(0,Vec::len);
                let label=format!("{name}  {count}  ›");
                div().id(("notes-menu-group",i)).h(px(30.)).w_full().flex().items_center().overflow_hidden()
                    .when(i==this.groups_at,|el|el.bg(rgb(super::theme::Palette::chrome(native::high_contrast()).selected)))
                    .on_hover(c.listener(move|s,on:&bool,_,c|{if *on{s.select_group(i,false,c);}}))
                    .child(button("open-group",label,c,move|s,_,c|s.select_group(i,true,c)))
            }).collect::<Vec<_>>()
        })).track_scroll(&self.group_scroll).flex_1().min_h_0();
        let left=div().flex().flex_col().w(px(181.)).flex_none().min_h_0().gap_1().child(actions)
            .child(self.search.clone()).child(button("notes-menu-management","管理分组／回收区",cx,|s,_,_|s.handle.send(Command::ManageInWorkbench)));
        let mut out=div().flex().size_full().gap_2();
        if !self.opened_group{return out.child(left);}
        let ids=self.matches.clone();
        let snapshot=self.data.catalog.clone();
        let count=ids.len();
        let sub=uniform_list("notes-submenu",count,cx.processor(move |this,range:Range<usize>,_,c|{
            range.filter_map(|i|{
                let id=ids[i];
                let note=snapshot.as_ref()?.notes.get(&id)?;
                Some(div().id(("notes-open-row",i)).h(px(30.)).w_full().flex().items_center().overflow_hidden()
                    .when(i==this.rows_at && this.in_rows,|el|el.bg(rgb(super::theme::Palette::chrome(native::high_contrast()).selected)))
                    .child(button("show-note",Self::title(note),c,move|s,w,c|s.open_row(id,w,c))))
            }).collect::<Vec<_>>()
        })).track_scroll(&self.row_scroll).flex_1().min_h_0();
        // The virtual list must receive the finite available height from
        // the column, rather than being measured inside a heightless block.
        let right=div().flex_1().min_w_0().flex().flex_col().gap_1().min_h_0();
        let right=if count==0{right.child(div().flex_1().child("此分组没有便签"))}else{right.child(sub)};
        let right=right.child(button("notes-new-in-group","在此组新建",cx,|s,_,_|{
            s.close_menu(false);s.handle.send(Command::New(s.ws(),s.group()));
        }));
        if self.flip{out=out.child(right).child(left);}else{out=out.child(left).child(right);}
        out
    }

    fn toggle_trash(&mut self,id:Uuid,cx:&mut Context<Self>){
        if self.data.read_only||self.filter!=Filter::Trash||!self.matches.contains(&id){return;}
        if !self.trash_selected.remove(&id){self.trash_selected.insert(id);}
        self.purge_prompt=None;cx.notify();
    }
    fn request_purge(&mut self,cx:&mut Context<Self>){
        if self.data.read_only||self.filter!=Filter::Trash||self.trash_selected.is_empty(){return;}
        if let Some(ws)=self.ws(){
            self.purge_prompt=Some((ws,self.trash_selected.iter().copied().collect()));
            super::purge_trace(ws,"notes-purge-prompt");cx.notify();
        }
    }
    fn confirm_purge(&mut self,cx:&mut Context<Self>){
        let Some((ws,ids))=self.purge_prompt.take()else{return;};
        if !self.data.read_only&&self.ws()==Some(ws)&&self.filter==Filter::Trash&&
            ids==self.trash_selected.iter().copied().collect::<Vec<_>>() {
            super::purge_trace(ws,"notes-purge-confirm-dispatched");
            self.handle.send(Command::Purge(ws,ids));
        }else{super::purge_trace(ws,"notes-purge-confirm-rejected");}
        // A rejected transaction leaves the real trash rows selectable.
        self.trash_selected.clear();cx.notify();
    }
    fn trash_actions(&self,cx:&Context<Self>)->gpui::Div{
        let mut area=div().flex().flex_col().gap_1();
        let count=self.trash_selected.len();
        area=area.child(format!("回收区 · 已选择 {count} 张"));
        if self.data.read_only{return area.child("工作区只读，不能永久删除。");}
        area=area.child(div().flex().items_center().gap_2()
            .child(button("notes-trash-all","选择当前列表",cx,|s,_,c|{
                s.trash_selected=s.matches.iter().copied().collect();s.purge_prompt=None;c.notify();
            }))
            .child(button("notes-trash-none","取消选择",cx,|s,_,c|{
                s.trash_selected.clear();s.purge_prompt=None;c.notify();
            }))
            .when(count>0,|row|row.child(button("notes-purge-request","永久删除选中便签",cx,|s,_,c|s.request_purge(c)))));
        if let Some((_,ids))=&self.purge_prompt{
            area=area.child(div().flex().flex_col().gap_1().p_2().bg(rgb(0xffe7dc))
                .child(format!("将永久删除 {} 张选中便签及其应用恢复稿，无法撤销；共享图片、其他便签和手工备份不删除。",ids.len()))
                .child(div().flex().gap_2()
                    .child(button("notes-purge-cancel","取消永久删除",cx,|s,_,c|{if let Some((ws,_))=s.purge_prompt.take(){super::purge_trace(ws,"notes-purge-cancelled");}c.notify();}))
                    .child(button("notes-purge-confirm",format!("确认永久删除 {} 张",ids.len()),cx,|s,_,c|s.confirm_purge(c)))));
        }
        area
    }

    fn manage(&self,cx:&Context<Self>)->gpui::Div{
        let ws=self.data.catalog.as_ref();
        let mut root=div().flex().flex_col().min_h_0().flex_1().gap_2();
        if !self.data.visible{
            return root.child("便签窗口已收起，不显示标题或正文。打开便签后可编辑分组和回收区。");
        }
        let mut groups=div().id("notes-hub-groups").flex().gap_1().overflow_x_scroll().h(px(33.)).flex_none();
        for (i,(filter,label)) in self.index.groups.iter().enumerate(){
            let filter=*filter;
            groups=groups.child(div().id(("hub-group",i)).flex_none().child(button("hub-group-button",
                if filter==self.filter{format!("▸ {label}")}else{label.clone()},cx,move|s,_,c|s.filter(filter,c))));
        }
        groups=groups.child(button("notes-trash","回收区",cx,|s,_,c|s.filter(Filter::Trash,c)));
        let mut head=div().flex().gap_2().child(button("notes-new-group","新建分组",cx,|s,w,c|s.edit_name(Form::AddGroup,String::new(),w,c)));
        if let Filter::Group(id)=self.filter{
            head=head.child(button("notes-rename-group","改分组名",cx,move|s,w,c|{
                let name=s.data.catalog.as_ref().and_then(|w|w.groups.get(&id)).cloned().unwrap_or_default();
                s.edit_name(Form::RenameGroup(id),name,w,c);
            })).child(button("notes-remove-group","删除分组（保留便签）",cx,move|s,_,c|{
                if let Some(ws)=s.ws(){s.handle.send(Command::Group(ws,Some(id),None));}
                s.filter(Filter::Ungrouped,c);
            }));
        }
        root=root.child(groups).child(self.search.clone());
        if self.filter==Filter::Trash{root=root.child(self.trash_actions(cx));}
        else{root=root.child(head);}
        if let Some(id)=self.selected.filter(|_|self.filter!=Filter::Trash){root=root.child(self.note_ops(id,cx));}
        if self.form.is_some(){
            root=root.child(div().flex().gap_2().child(self.edit.clone()).child(button("notes-apply-name","确定",cx,|s,_,c|s.commit_name(c))));
        }
        let ids=self.matches.clone();let data=ws.cloned();let count=ids.len();
        if count==0{return root.child("此分组没有便签。");}
        root.child(uniform_list("notes-hub-list",count,cx.processor(move|this,range:Range<usize>,_,c|{
            range.filter_map(|i|{
                let id=ids[i];
                let note=data.as_ref()?.notes.get(&id)?;
                if note.trashed{
                    let picked=this.trash_selected.contains(&id);
                    Some(div().id(("hub-note",i)).h(px(30.)).flex().items_center().justify_between().w_full()
                        .when(picked,|row|row.bg(rgb(super::theme::Palette::chrome(native::high_contrast()).selected)))
                        .child(button("hub-trash-select",format!("{} {}",if picked{"☑"}else{"☐"},Self::title(note)),
                            c,move|s,_,c|s.toggle_trash(id,c)))
                        .when(!this.data.read_only,|row|row.child(button("hub-restore","恢复便签",c,move|s,_,c|{
                            if let Some(ws)=s.ws(){s.handle.send(Command::Mutate(ws,id,Mutation::Restore));}
                            s.trash_selected.remove(&id);s.purge_prompt=None;c.notify();
                        }))))
                }else{
                    Some(div().id(("hub-note",i)).h(px(30.)).flex().items_center().justify_between().w_full()
                        .child(button("hub-open",Self::title(note),c,move|s,w,c|s.open_row(id,w,c)))
                        .child(button("hub-options","更多",c,move|s,_,c|{
                            s.selected=(s.selected!=Some(id)).then_some(id);s.form=None;c.notify();
                        })))
                }
            }).collect::<Vec<_>>()
        })).flex_1().min_h_0())
    }

    fn note_ops(&self,id:Uuid,cx:&Context<Self>)->gpui::Div{
        let note=self.data.catalog.as_ref().and_then(|w|w.notes.get(&id));
        let mut area=div().flex().flex_col().gap_1().p_1().bg(rgb(super::theme::Palette::chrome(native::high_contrast()).header));
        area=area.child(div().flex().items_center().gap_1()
            .child(button("notes-note-title","改便签名",cx,move|s,w,c|{
                let value=s.data.catalog.as_ref().and_then(|w|w.notes.get(&id)).map(|n|n.title.clone()).unwrap_or_default();
                s.edit_name(Form::NoteTitle(id),value,w,c);
            }))
            .child(button("notes-note-trash","移至便签回收区",cx,move|s,_,c|{
                if let Some(ws)=s.ws(){s.handle.send(Command::Mutate(ws,id,Mutation::Trash));}
                s.selected=None;c.notify();
            }))
            .child(button("notes-move-ungrouped","移回未分组",cx,move|s,_,_|{
                if let Some(ws)=s.ws(){s.handle.send(Command::Mutate(ws,id,Mutation::Group(None)));}
            })));
        let mut groups=div().id("notes-move-groups").flex().overflow_x_scroll().h(px(27.)).gap_1();
        if let Some(ws)=self.data.catalog.as_ref(){
            for (&group,label) in &ws.groups{
                groups=groups.child(div().id(gpui::SharedString::from(format!("move-group-{group}"))).flex_none()
                    .child(button("notes-move-selected",format!("移到 {label}"),cx,move|s,_,_|{
                        if let Some(ws)=s.ws(){s.handle.send(Command::Mutate(ws,id,Mutation::Group(Some(group))));}
                    })));
            }
        }
        let mut colors=div().flex().gap_1().items_center().child("纸色");
        for (key,color,kind) in [("yellow","黄",Paper::Yellow),("blue","蓝",Paper::Blue),("green","绿",Paper::Green),
            ("rose","粉",Paper::Rose),("plain","本色",Paper::Plain)]{
            colors=colors.child(button(key,if note.is_some_and(|n|n.paper==kind){format!("● {color}")}else{color.into()},cx,move|s,_,_|{
                if let Some(ws)=s.ws(){s.handle.send(Command::Mutate(ws,id,Mutation::Paper(kind)));}
            }));
        }
        area.child(groups).child(colors)
    }
}

fn folder_label(path:&PathBuf)->String{
    path.file_name().and_then(|p|p.to_str()).unwrap_or("便签工作区").chars().take(64).collect()
}
impl Render for Flyout{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        if self.fixture{
            let page=match self.pane{Pane::File=>1,Pane::View=>2,Pane::Settings=>3,Pane::Manage=>4};
            let snapshot=if self.pane==Pane::Settings{
                // Synthetic CI only: capture the user-entry click and the
                // corresponding controller result independently of UIA.
                let result=match self.data.feedback.as_deref(){
                    Some("便签设置已保存。")=>1,
                    Some("另一处已更新便签设置；请使用当前值重新保存。")=>2,
                    Some("无法保存（快捷键冲突、格式不受支持或配置不可写）；旧值保留。")=>3,
                    _=>0,
                };
                page|(u32::from(self.draft_opacity)<<8)|(u32::from(self.data.prefs.opacity)<<16)|
                    (u32::from(self.fixture_save_clicks)<<24)|(result<<28)|
                    (u32::from(self.data.prefs.delete_line_hotkey)<<30)|(u32::from(self.data.prefs.auto_collapse_bar)<<31)
            }else if self.pane==Pane::File{
                page|((self.file_at as u32)<<8)|(u32::from(self.data.picker_pending)<<16)
            }else{page | (u32::from(self.opened_group)<<4) | ((self.matches.len() as u32)<<8)};
            native::publish_fixture(self.hwnd,snapshot);
        }
        let palette=super::theme::Palette::chrome(native::high_contrast());
        let mut root=div().id(if self.hub{"notes-workbench-hub"}else{"notes-owned-menu"}).tab_group().track_focus(&self.focus)
            .size_full().flex().flex_col().min_h_0().gap_2().p_2().bg(rgb(palette.paper)).text_color(rgb(palette.ink))
            .text_sm().on_key_down(cx.listener(Self::key));
        if self.hub{
            let status=format!("{} · {} · 快捷键 {}",
                if self.data.prefs.enabled{"已启用"}else{"未启用"},
                if self.data.visible{"窗口已显示"}else{"窗口已隐藏"},
                if self.data.bound{self.data.prefs.hotkey.as_str()}else{"未注册"});
            let counts=self.data.catalog.as_ref().map_or((0,0),|c|(c.notes.values().filter(|n|n.open).count(),
                c.notes.values().filter(|n|n.open && n.pinned).count()));
            root=root.child(div().flex().items_center().gap_2()
                .child(button("notes-hub-show","显示便签",cx,|s,_,_|s.handle.send(Command::Show)))
                .child(button("notes-hub-hide","隐藏全部",cx,|s,_,_|s.handle.send(Command::HideAll)))
                .child(button("notes-hub-new","＋ 新建",cx,|s,_,_|{
                    s.handle.send(Command::Show);s.handle.send(Command::New(s.ws(),None));
                })))
                .child(format!("{status} · 已打开 {} 张 / 置顶 {} 张",counts.0,counts.1))
                .child(div().flex().gap_2()
                    .child(button("notes-hub-manage","分组和回收区",cx,|s,w,c|s.set_pane(Pane::Manage,w,c)))
                    .child(button("notes-hub-file","工作区",cx,|s,w,c|s.set_pane(Pane::File,w,c)))
                    .child(button("notes-hub-settings","设置",cx,|s,w,c|s.set_pane(Pane::Settings,w,c))));
        }
        let panel=match self.pane{
            Pane::File=>self.file(cx),Pane::View=>self.view(cx),Pane::Settings=>self.settings(cx),Pane::Manage=>self.manage(cx),
        };
        let warning=self.data.feedback.clone().or_else(||self.data.read_only.then(||"工作区只读；可查看或备份。".into()));
        root.child(panel).when_some(warning,|el,message|el.child(div().text_xs().bg(rgb(0xffebc5)).child(message)))
    }
}
