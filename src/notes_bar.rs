//! The independent notes entry has one row. Navigation is a transient dropdown.
use gpui::{canvas, div, prelude::*, px, rgb, uniform_list, Context, Entity, FocusHandle, KeyDownEvent, Window};
use rolan_ui::field::Field;
use std::{ops::Range, rc::Rc, path::PathBuf};
use uuid::Uuid;
use super::{editor::button, native, prefs::Prefs, workspace::{Catalog, Meta, Paper},
    Command, Handle, Mutation, Picker};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane { Closed, File, View, Settings }

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter { All, Ungrouped, Group(Uuid), Trash }

#[derive(Clone, Copy)]
enum Form { AddGroup, RenameGroup(Uuid), NoteTitle(Uuid) }

#[derive(Default, Clone)]
pub struct Data {
    pub prefs: Prefs,
    pub catalog: Option<Rc<Catalog>>,
    pub read_only: bool,
    pub feedback: Option<String>,
    pub loading: bool,
    pub bound: bool,
    pub picker_pending: bool,
}

pub struct Bar {
    pub hwnd: u64,
    handle: Handle,
    focus: FocusHandle,
    search: Entity<Field>,
    field: Entity<Field>,
    edit: Entity<Field>,
    pane: Pane,
    filter: Filter,
    focus_index: usize,
    selected: Option<Uuid>,
    form: Option<Form>,
    pub data: Data,
    pub monitor: Option<String>,
    draft_opacity: u8,
    draft_enabled: bool,
    draft_login: bool,
}
impl Bar {
    pub fn new(hwnd:u64,handle:Handle,cx:&mut Context<Self>)->Self{
        let search=cx.new(|cx|Field::new("筛选便签",String::new(),cx));
        cx.observe(&search,|_,_,cx|cx.notify()).detach();
        Self{hwnd,handle,focus:cx.focus_handle(),search,
            field:cx.new(|cx|Field::new("例：Shift+F1",String::new(),cx)),
            edit:cx.new(|cx|Field::new("名称",String::new(),cx)),pane:Pane::Closed,filter:Filter::All,
            focus_index:0,selected:None,form:None,data:Data::default(),monitor:None,draft_opacity:90,
            draft_enabled:false,draft_login:false}
    }
    pub fn focus(&self,win:&mut Window,cx:&mut Context<Self>){win.focus(&self.focus,cx);}
    pub fn active_pane(&self)->bool {self.pane!=Pane::Closed}
    pub fn update(&mut self,data:Data,cx:&mut Context<Self>){
        let replaced=self.data.catalog.as_ref().map(|w|w.id)!=data.catalog.as_ref().map(|w|w.id);
        if replaced{self.filter=Filter::All;self.form=None;self.selected=None;self.focus_index=0;}
        self.data=data;
        cx.notify();
    }
    pub fn hide_dropdown(&mut self,win:&mut Window,cx:&mut Context<Self>){
        if self.pane!=Pane::Closed{self.set_pane(Pane::Closed,win,cx);}
    }
    pub fn height(&self)->i32{
        match self.pane{Pane::Closed=>native::BAR_HEIGHT,Pane::File=>325,Pane::View=>440,Pane::Settings=>286}
    }
    fn set_pane(&mut self,pane:Pane,win:&mut Window,cx:&mut Context<Self>){
        if self.pane==Pane::Settings && pane!=Pane::Settings{self.handle.send(Command::Preview(self.data.prefs.opacity));}
        self.pane=pane;self.form=None;self.selected=None;
        match pane{
            Pane::Settings=>{
                self.draft_opacity=self.data.prefs.opacity;self.draft_enabled=self.data.prefs.enabled;self.draft_login=self.data.prefs.login;
                self.field.update(cx,|field,c|{field.input=rolan_core::textinput::SearchInput::new(self.data.prefs.hotkey.clone());c.notify();});
                self.field.update(cx,|field,c|field.focus(win,c));
            }
            Pane::View=>{
                self.focus_index=0;self.search.update(cx,|field,c|field.focus(win,c));
            }
            _=>self.focus(win,cx),
        }
        self.handle.send(Command::BarResize);
        cx.notify();
    }
    fn select_pane(&mut self,pane:Pane,win:&mut Window,cx:&mut Context<Self>){
        self.set_pane(if self.pane==pane{Pane::Closed}else{pane},win,cx);
    }
    fn group(&self)->Option<Uuid>{if let Filter::Group(id)=self.filter{Some(id)}else{None}}
    fn ws(&self)->Option<Uuid>{self.data.catalog.as_ref().map(|w|w.id)}

    fn filter_rows(&self,cx:&gpui::App)->Vec<(Uuid,Meta)>{
        let value=self.search.read(cx).text().to_lowercase();
        let filter=self.filter;
        let Some(ws)=&self.data.catalog else{return vec![];};
        let mut notes:Vec<_>=ws.notes.iter().filter(|(_,note)|{
            (note.trashed==(filter==Filter::Trash)) &&
                (match filter{Filter::Ungrouped=>note.group.is_none(),Filter::Group(id)=>note.group==Some(id),_=>true}) &&
                (value.is_empty()||note.name().to_lowercase().contains(&value)||
                    note.group.and_then(|id|ws.groups.get(&id)).is_some_and(|name|name.to_lowercase().contains(&value)))
        }).map(|(id,note)|(*id,note.clone())).collect();
        notes.sort_unstable_by(|(ai,a),(bi,b)|(!a.pinned,!a.open,a.name(),ai).cmp(&(!b.pinned,!b.open,b.name(),bi)));
        notes
    }
    fn filter(&mut self,f:Filter,cx:&mut Context<Self>){
        self.filter=f;self.focus_index=0;self.selected=None;self.form=None;cx.notify();
    }
    fn open_row(&mut self,id:Uuid,win:&mut Window,cx:&mut Context<Self>){
        if let Some(ws)=self.ws(){
            if self.filter==Filter::Trash{self.handle.send(Command::Mutate(ws,id,Mutation::Restore));return;}
            self.handle.send(Command::Open(ws,id));
            self.set_pane(Pane::Closed,win,cx);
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
        self.handle.send(Command::Settings {enabled:self.draft_enabled,login:self.draft_enabled && self.draft_login,
            hotkey:self.field.read(cx).text().trim().to_owned(),opacity:self.draft_opacity});
    }
    fn key(&mut self,event:&KeyDownEvent,win:&mut Window,cx:&mut Context<Self>){
        match (event.keystroke.modifiers.control,event.keystroke.key.as_str()){
            (true,"n")=>self.handle.send(Command::New(self.ws(),self.group())),
            (_,"tab")=>if event.keystroke.modifiers.shift{win.focus_prev(cx);}else{win.focus_next(cx);},
            (false,"escape") if self.form.is_some()=>{self.form=None;cx.notify();},
            (false,"escape") if self.pane!=Pane::Closed=>self.set_pane(Pane::Closed,win,cx),
            (false,"escape")=>self.handle.send(Command::Collapse),
            (false,"enter") if self.form.is_some()=>self.commit_name(cx),
            (false,"enter") if self.pane==Pane::Settings && self.field.read(cx).focused(win)=>self.save_settings(cx),
            (false,k @ ("up"|"down"|"enter")) if self.pane==Pane::View && (self.search.read(cx).focused(win)||self.focus.is_focused(win))=>{
                let rows=self.filter_rows(cx);
                if rows.is_empty(){return;}
                let i=self.focus_index.min(rows.len()-1);
                match k{
                    "up"=>self.focus_index=i.saturating_sub(1),
                    "down"=>self.focus_index=(i+1).min(rows.len()-1),
                    _=>self.open_row(rows[i].0,win,cx),
                }
                cx.notify();
            }
            _=>return,
        }
        cx.stop_propagation();
    }

    fn file(&self,cx:&Context<Self>)->gpui::Div{
        let mut list=div().id("notes-workspaces").flex().flex_col().gap_1().flex_1().min_h_0().overflow_y_scroll();
        for loc in &self.data.prefs.workspaces{
            let id=loc.id;
            let label=if Some(id)==self.data.prefs.current{
                self.data.catalog.as_ref().map(|c|c.name.clone()).unwrap_or_else(||folder_label(&loc.path))
            }else{folder_label(&loc.path)};
            list=list.child(div().id(gpui::SharedString::from(format!("notes-location-{id}"))).child(
                button("notes-change-ws",label,cx,move|s,_,_|s.handle.send(Command::Switch(id)))));
        }
        div().flex_1().min_h_0().flex().flex_col().gap_2()
            .child(div().flex().gap_1()
                .child(button("notes-ws-create","新建工作区",cx,|s,_,_|s.handle.send(Command::Pick(Picker::Create))))
                .child(button("notes-ws-open","打开／重新定位",cx,|s,_,_|s.handle.send(Command::Pick(Picker::Open))))
                .child(button("notes-ws-explorer","打开目录",cx,|s,_,_|s.handle.send(Command::Reveal)))
                .child(button("notes-ws-backup","备份工作区",cx,|s,_,_|s.handle.send(Command::Pick(Picker::Backup)))))
            .child(if self.data.picker_pending{"正在选择文件夹…"}else{"工作区"})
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
            .child("所有便签纸张不透明度，文字与图片保持清晰")
            .child(div().flex().items_center().gap_2()
                .child(button("notes-opacity-less","−",cx,|s,_,c|{
                    s.draft_opacity=s.draft_opacity.saturating_sub(5).max(60);
                    s.handle.send(Command::Preview(s.draft_opacity));c.notify();
                }))
                .child(rolan_ui::slider::slider("notes-opacity",60,5,self.draft_opacity,cx,|s,value,_|{
                    if s.draft_opacity!=value{s.draft_opacity=value;s.handle.send(Command::Preview(value));}
                }))
                .child(button("notes-opacity-more","＋",cx,|s,_,c|{
                    s.draft_opacity=(s.draft_opacity+5).min(100);
                    s.handle.send(Command::Preview(s.draft_opacity));c.notify();
                })))
            .child(button("notes-save-settings","保存设置",cx,|s,_,c|s.save_settings(c)))
    }

    fn view(&self,cx:&Context<Self>)->gpui::Div{
        let rows=Rc::new(self.filter_rows(cx));
        let len=rows.len();
        let mut groups=div().id("notes-groups").flex().items_center().gap_1().overflow_x_scroll().h(px(34.)).flex_none()
            .child(button("notes-all",if self.filter==Filter::All{"▸ 全部"}else{"全部"},cx,|s,_,c|s.filter(Filter::All,c)))
            .child(button("notes-ungrouped",if self.filter==Filter::Ungrouped{"▸ 未分组"}else{"未分组"},cx,|s,_,c|s.filter(Filter::Ungrouped,c)));
        if let Some(ws)=&self.data.catalog{
            for (&id,name) in &ws.groups{
                let label=if self.filter==Filter::Group(id){format!("▸ {name}")}else{name.clone()};
                groups=groups.child(div().id(gpui::SharedString::from(format!("notes-filter-group-{id}"))).flex_none()
                    .child(button("notes-filter",label,cx,move|s,_,c|s.filter(Filter::Group(id),c))));
            }
        }
        groups=groups.child(button("notes-trash",if self.filter==Filter::Trash{"▸ 回收区"}else{"回收区"},cx,|s,_,c|s.filter(Filter::Trash,c)));
        let mut head=div().flex().items_center().gap_1()
            .child(button("notes-new-group","＋ 分组",cx,|s,w,c|s.edit_name(Form::AddGroup,String::new(),w,c)))
            .child(button("notes-hide-all","隐藏全部（含固定）",cx,|s,_,_|s.handle.send(Command::HideAll)));
        if let Filter::Group(id)=self.filter{
            head=head.child(button("notes-rename-group","改分组名",cx,move|s,w,c|{
                let value=s.data.catalog.as_ref().and_then(|w|w.groups.get(&id)).cloned().unwrap_or_default();
                s.edit_name(Form::RenameGroup(id),value,w,c);
            })).child(button("notes-remove-group","删除分组（保留便签）",cx,move|s,_,c|{
                if let Some(ws)=s.ws(){s.handle.send(Command::Group(ws,Some(id),None));}
                s.filter(Filter::Ungrouped,c);
            }));
        }
        let mut panel=div().flex_1().min_h_0().flex().flex_col().gap_1()
            .child(groups).child(self.search.clone()).child(head);
        if let Some(id)=self.selected.filter(|_|self.filter!=Filter::Trash){
            panel=panel.child(self.note_ops(id,cx));
        }
        if self.form.is_some(){
            panel=panel.child(div().flex().items_center().gap_2()
                .child(div().flex_1().child(self.edit.clone())).child(button("notes-apply-name","确定",cx,|s,_,c|s.commit_name(c))));
        }
        if len==0{return panel.child("当前没有便签。");}
        panel.child(uniform_list("notes-selector",len,cx.processor(move|s,items:Range<usize>,_,c|{
            items.map(|i|{
                let (id,note)=&rows[i];let id=*id;
                let info=if note.trashed{"待恢复"}else if note.open && note.pinned{"固定 · 已打开"}
                    else if note.open{"已打开"}else{"已关闭"};
                let name=note.name().to_owned();
                div().id(("notes-list-row",i)).h(px(30.)).flex().items_center().w_full()
                    .when(i==s.focus_index,|el|el.bg(rgb(0xe2ebf8)))
                    .child(div().flex_1().overflow_hidden().child(
                        button("notes-open-row",format!("{name} · {info}"),c,move|s,w,c|s.open_row(id,w,c))))
                    .when(!note.trashed,|el|el.child(button("notes-note-options","⋯",c,move|s,_,c|{
                        s.selected=(s.selected!=Some(id)).then_some(id);s.form=None;c.notify();
                    })))
            }).collect::<Vec<_>>()
        })).flex_1().min_h_0())
    }

    fn note_ops(&self,id:Uuid,cx:&Context<Self>)->gpui::Div{
        let note=self.data.catalog.as_ref().and_then(|w|w.notes.get(&id));
        let mut area=div().flex().flex_col().gap_1().p_1().bg(rgb(0xe7edf6));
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

impl Render for Bar {
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let workspace=self.data.catalog.as_ref().map(|catalog|catalog.name.clone()).unwrap_or_else(||{
            if self.data.loading{"正在打开工作区…".into()}
            else if self.data.prefs.enabled{"未打开工作区".into()}else{"便签未启用".into()}
        });
        let caption=canvas(|_,_,_|(),|bounds,_,win,_|native::paint_caption(win,bounds)).absolute().size_full();
        let high=native::high_contrast();
        let banner=div().text_sm().text_color(rgb(0x18263a)).bg(rgb(if high{0xffffff}else{0xe4ebf7})).px_1()
            .h(px((native::BAR_HEIGHT-2) as f32)).flex_none().flex().items_center().gap_1()
            .child(div().relative().h_full().w(px(22.)).flex_none().child(caption).child(" ⠿"))
            .child(button("notes-file","文件 ▾",cx,|s,w,c|s.select_pane(Pane::File,w,c)))
            .child(button("notes-view","查看 ▾",cx,|s,w,c|s.select_pane(Pane::View,w,c)))
            .child(button("notes-new","＋ 新增",cx,|s,_,_|s.handle.send(Command::New(s.ws(),s.group()))))
            .child(button("notes-settings","设置 ▾",cx,|s,w,c|s.select_pane(Pane::Settings,w,c)))
            .child(div().flex_1().min_w_0().overflow_hidden().child(workspace))
            .child(button("notes-hide","收起",cx,|s,_,_|s.handle.send(Command::Collapse)));
        let mut root=div().id("pa-notes-bar").tab_group().track_focus(&self.focus).size_full().flex().flex_col()
            .bg(rgb(0xf1f5fc)).text_color(rgb(0x18263a)).on_key_down(cx.listener(Self::key)).child(banner);
        if self.pane!=Pane::Closed{
            let panel=match self.pane{Pane::File=>self.file(cx),Pane::View=>self.view(cx),Pane::Settings=>self.settings(cx),Pane::Closed=>unreachable!()};
            let warning=self.data.feedback.clone().or_else(||self.data.read_only.then(||"工作区只读，可打开原文或备份。".into()));
            root=root.child(div().flex_1().min_h_0().flex().flex_col().gap_1().p_2().child(panel)
                .when_some(warning,|el,text|el.child(div().text_xs().bg(rgb(0xffebc5)).child(text))));
        }
        root
    }
}
