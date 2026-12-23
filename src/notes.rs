//! Independent GPUI notes. Disabled by default; no window, filesystem scan, or periodic job until use.
#[path = "notes_assets.rs"]
mod assets;
#[path = "notes_bar.rs"]
mod bar;
#[path = "notes_document.rs"]
mod document;
#[path = "notes_editor.rs"]
mod editor;
#[path = "notes_layout.rs"]
mod layout;
#[path = "notes_native.rs"]
mod native;
#[path = "notes_prefs.rs"]
pub(crate) mod prefs;
#[path = "notes_workspace.rs"]
mod workspace;

use anyhow::{anyhow, ensure, Result};
use gpui::{px,size,App,AppContext,AsyncApp,Bounds,WindowHandle};
use std::{cell::RefCell,collections::{BTreeMap,BTreeSet},path::PathBuf,rc::Rc,
    sync::{Arc,atomic::{AtomicU64,Ordering}},time::{Duration,Instant}};
use uuid::Uuid;
use crate::desk::Desk;
use self::{bar::{Bar,Data},editor::NoteView,prefs::{Frame,Location,Prefs},
    workspace::{Catalog,ImageSize,Meta,Paper,Visibility,Workspace,MAX_VISIBLE}};

#[derive(Clone,Copy)]
pub enum Picker { Create, Open, Backup }

pub enum Mutation {
    Open, Close, Pin(bool), Trash, Restore, Title(String), Summary(String),
    Group(Option<Uuid>), Paper(Paper), ImageSize(String,ImageSize),
}

pub enum Command {
    Show, Toggle, Collapse, HideAll, Topology, BarResize,
    New(Option<Uuid>,Option<Uuid>),
    Open(Uuid,Uuid),
    Mutate(Uuid,Uuid,Mutation),
    Group(Uuid,Option<Uuid>,Option<String>),
    Settings{enabled:bool,login:bool,hotkey:String,opacity:u8},
    Preview(u8), Switch(Uuid),
    Pick(Picker), Picked(Picker,Option<PathBuf>), Reveal,
    NoteFrame(Uuid,Uuid,Frame), BarFrame(Frame),
    Flush(async_channel::Sender<bool>), Resume,
}

#[derive(Clone)]
pub struct Handle {
    tx:async_channel::Sender<(u64,Command)>,
    fence:Arc<AtomicU64>,
}
impl Handle {
    pub fn send(&self,command:Command){
        let next=matches!(&command,Command::Show|Command::Toggle|Command::Collapse|Command::HideAll|
            Command::Switch(_)|Command::Picked(Picker::Open|Picker::Create,Some(_))|Command::Flush(_)|
            Command::Mutate(_,_,Mutation::Close|Mutation::Trash));
        let fence=if next{self.fence.fetch_add(1,Ordering::AcqRel)+1}else{self.fence.load(Ordering::Acquire)};
        let _=self.tx.try_send((fence,command));
    }
    pub async fn flush(&self,cx:&mut AsyncApp)->bool{
        let (tx,rx)=async_channel::bounded(1);
        self.send(Command::Flush(tx));
        let response=rx.recv();
        let timeout=cx.background_executor().timer(Duration::from_millis(3400));
        futures::pin_mut!(response,timeout);
        matches!(futures::future::select(response,timeout).await,futures::future::Either::Left((Ok(true),_)))
    }
}

#[derive(Clone)]
pub struct Gate {
    permit:async_channel::Receiver<()>,
    release:async_channel::Sender<()>,
}
pub struct Permit(async_channel::Sender<()>);
impl Drop for Permit{fn drop(&mut self){let _=self.0.try_send(());}}
impl Gate{
    fn new()->Self{
        let(tx,rx)=async_channel::bounded(1);
        let _=tx.try_send(());
        Self{permit:rx,release:tx}
    }
    pub async fn acquire(&self)->Permit{
        self.permit.recv().await.expect("owned notes semaphore");
        Permit(self.release.clone())
    }
}

#[derive(Clone)]
pub struct Io {
    pub saves:Gate,
    pub images:Gate,
    cache:Rc<RefCell<assets::Cache>>,
}
impl Io{
    fn new()->Self{Self{saves:Gate::new(),images:Gate::new(),cache:Rc::new(RefCell::new(assets::Cache::default()))}}
    fn key(ws:Uuid,target:&str)->String{format!("{ws}/{target}")}
    pub fn get(&self,ws:Uuid,target:&str)->Option<Option<assets::Picture>>{
        self.cache.borrow_mut().get(&Self::key(ws,target))
    }
    pub fn put(&self,ws:Uuid,target:String,data:Option<assets::Picture>){
        self.cache.borrow_mut().put(Self::key(ws,&target),data);
    }
    fn reset(&self){*self.cache.borrow_mut()=assets::Cache::default();}
}

pub fn start(desk:Arc<Desk>,cx:&mut App)->Handle{
    let(tx,rx)=async_channel::bounded(128);
    let handle=Handle{tx,fence:Arc::new(AtomicU64::new(0))};
    let prefs=desk.locked().notes_prefs.clone();
    let issue=desk.locked().notes_settings_error.clone();
    let mut session=Controller{
        prefs,desk,handle:handle.clone(),io:Io::new(),bar:None,bar_screen:None,windows:BTreeMap::new(),ws:None,
        mode:Visibility::Hidden,preview:None,error:issue,opening:false,picker_pending:false,readonly_open:BTreeSet::new(),
        frozen:false,fence:0,snapshot:None,
    };
    cx.spawn(async move |cx|{
        while let Ok((fence,command))=rx.recv().await{
            session.fence=fence;
            if let Err(_) = session.command(command,cx).await{
                // Handler-specific errors are surfaced with fixed user-facing text. Never log a note,
                // filename, absolute path, selection, title or attachment bytes on this path.
                if session.error.is_none(){session.error=Some("便签操作未完成；原文件已保留。".into());}
            }
            session.refresh_bar(cx);
        }
    }).detach();
    handle
}

struct Controller{
    prefs:Prefs,
    desk:Arc<Desk>,
    handle:Handle,
    io:Io,
    bar:Option<WindowHandle<Bar>>,
    bar_screen:Option<String>,
    windows:BTreeMap<Uuid,WindowHandle<NoteView>>,
    ws:Option<Workspace>,
    snapshot:Option<Rc<Catalog>>,
    mode:Visibility,
    preview:Option<u8>,
    error:Option<String>,
    opening:bool,
    picker_pending:bool,
    readonly_open:BTreeSet<Uuid>,
    frozen:bool,
    fence:u64,
}

impl Controller{
    fn eager(&self)->bool{self.fence==self.handle.fence.load(Ordering::Acquire)}
    fn refresh_bar(&mut self,cx:&mut AsyncApp){
        let Some(bar)=self.bar else{return;};
        if self.snapshot.as_deref()!=self.ws.as_ref().map(|ws|&ws.catalog){
            self.snapshot=self.ws.as_ref().map(|ws|Rc::new(ws.catalog.clone()));
        }
        let data=Data{
            prefs:self.prefs.clone(),catalog:self.snapshot.clone(),read_only:self.ws.as_ref().is_some_and(|w|w.read_only),
            feedback:self.error.clone(),loading:self.opening,
            bound:self.desk.locked().bound.values().any(|(_,action)|action==prefs::ACTION),
            picker_pending:self.picker_pending,
        };
        let _=bar.update(cx,|root,_,cx|root.update(data,cx));
    }

    async fn save_prefs(&mut self,next:Prefs,manual:bool,cx:&mut AsyncApp)->Result<()>{
        let desk=self.desk.clone();
        let next_saved=next.clone();
        cx.background_executor().spawn(async move{desk.set_notes_prefs(next_saved,manual)}).await?;
        self.prefs=next;
        Ok(())
    }

    async fn ensure_bar(&mut self,focus:bool,cx:&mut AsyncApp)->Result<()>{
        if self.bar.is_none(){
            let screen=rolan_platform_windows::monitors::monitor_at_cursor()
                .or_else(||rolan_platform_windows::monitors::enumerate().primary().cloned()).ok_or_else(||anyhow!("没有显示器"))?;
            let rect=native::place_bar(&screen,self.prefs.bar_frames.get(&screen.key),native::BAR_HEIGHT);
            self.bar_screen=Some(screen.key);
            let initial=cx.update(|app|Bounds::centered(None,size(px(584.),px(native::BAR_HEIGHT as f32)),app));
            let api=self.handle.clone();
            let bar=cx.open_window(native::options(initial,native::Role::Bar),move|win,cx|{
                win.set_window_title("PA Work Tools · 便签工具栏");
                cx.new(|cx:&mut gpui::Context<Bar>|{
                    let hwnd=native::raw(win).unwrap_or_default();
                    let notify=api.clone();
                    let ready=native::install(hwnd,native::Role::Bar,move|frame|notify.send(Command::BarFrame(frame))).is_ok()
                        && native::set_bounds(hwnd,rect);
                    let close=api.clone();
                    win.on_window_should_close(cx,move|_,_|{close.send(Command::Collapse);false});
                    win.bounds_changed(cx);
                    Bar::new(if ready{hwnd}else{0},api,cx)
                })
            }).await?;
            if bar.update(cx,|view,w,_|{if view.hwnd==0{w.remove_window();false}else{true}})?{self.bar=Some(bar);}
            else{return Err(anyhow!("无法创建独立便签工具栏"));}
        }
        self.refresh_bar(cx);
        if let Some(bar)=self.bar.filter(|_|self.mode==Visibility::Expanded && self.eager()){
            let _=bar.update(cx,|view,w,c|{
                native::top(view.hwnd,true);
                native::show(view.hwnd,focus);
                if focus{view.focus(w,c);}
            });
        }
        Ok(())
    }
    fn resize_bar(&mut self,cx:&mut AsyncApp,topology:bool){
        let Some(bar)=self.bar else{return;};
        let screens=rolan_platform_windows::monitors::enumerate();
        let Some(screen)=self.bar_screen.as_deref().and_then(|key|screens.by_key(key)).or_else(||screens.primary())else{return;};
        let default=self.prefs.bar_frames.get(&screen.key);
        let _=bar.update(cx,|root,w,c|{
            let remembered=if !topology{
                native::actual(root.hwnd).map(|r|Frame{monitor:screen.key.clone(),
                    x:screen.to_dip((r.left-screen.work_rect.left)as f32).round()as i32,
                    y:screen.to_dip((r.top-screen.work_rect.top)as f32).round()as i32,width:584,height:root.height()})
            }else{None};
            native::set_bounds(root.hwnd,native::place_bar(screen,remembered.as_ref().or(default),root.height()));
            root.monitor=Some(screen.key.clone());w.bounds_changed(c);c.notify();
        });
    }

    async fn ensure_workspace(&mut self,cx:&mut AsyncApp)->Result<()>{
        if self.ws.is_some() || !self.prefs.enabled{return Ok(());}
        self.opening=true;
        self.refresh_bar(cx);
        let known=self.prefs.location().cloned();
        let root=self.desk.root.join("Notes").join("Workspaces");
        let result=cx.background_executor().spawn(async move{
            if let Some(location)=known{Workspace::open(location.path,Some(location.id))}
            else{
                std::fs::create_dir_all(&root)?;
                let path=root.join("默认便签");
                if path.try_exists()?{Workspace::open(path,None)}else{Workspace::create(path)}
            }
        }).await;
        self.opening=false;
        match result{
            Ok(work)=>self.adopt(work,cx).await,
            Err(_)=>{
                self.error=Some("便签工作区不可用；请从「文件」重新定位，未创建替代空目录。".into());Ok(())
            }
        }
    }

    async fn adopt(&mut self,work:Workspace,cx:&mut AsyncApp)->Result<()>{
        let id=work.catalog.id;
        let mut next=self.prefs.clone();
        if let Some(previous)=next.workspaces.iter_mut().find(|loc|loc.id==id){
            if previous.path!=work.root{
                ensure!(!previous.path.try_exists()?,"工作区 ID 已登记在另一个仍可访问的目录");
                previous.path=work.root.clone();
            }
        }else{
            ensure!(next.workspaces.len()<64,"登记的便签工作区已达上限");
            next.workspaces.push(Location{id,path:work.root.clone()});
        }
        next.current=Some(id);
        if next!=self.prefs{
            self.save_prefs(next,false,cx).await.context("无法登记便签工作区")?;
        }
        for (_,window) in std::mem::take(&mut self.windows){
            let _=window.update(cx,|note,w,c|{note.hide(c);w.remove_window();});
        }
        self.io.reset();
        self.readonly_open.clear();
        self.ws=Some(work);
        self.error=None;
        Ok(())
    }

    async fn save_catalog(&mut self,next:Catalog,cx:&mut AsyncApp)->Result<()>{
        let mut work=self.ws.take().ok_or_else(||anyhow!("没有打开的工作区"))?;
        let (updated,result)=cx.background_executor().spawn(async move{
            let original=std::mem::replace(&mut work.catalog,next);
            let result=work.save_index();
            if result.is_err(){work.catalog=original;}
            (work,result)
        }).await;
        self.ws=Some(updated);
        if result.is_err(){self.error=Some("索引保存失败或被外部修改；已保留原工作区状态。".into());}
        result
    }

    async fn make_note(&mut self,group:Option<Uuid>,cx:&mut AsyncApp)->Result<()>{
        ensure!(self.prefs.enabled,"便签未启用");
        self.ensure_workspace(cx).await?;
        let mut work=self.ws.take().ok_or_else(||anyhow!("工作区不可用"))?;
        let (work,result)=cx.background_executor().spawn(async move{
            let group=group.filter(|id|work.catalog.groups.contains_key(id));
            let made=work.new_note(group);
            (work,made)
        }).await;
        self.ws=Some(work);
        match result{
            Ok(id)=>{self.mode=Visibility::Expanded; self.reconcile(Some(id),cx).await;}
            Err(_)=>{self.error=Some("没能新增便签。请检查写权限，或先关闭一张便签（最多同时打开 12 张）。".into());}
        }
        Ok(())
    }

    async fn note_window(&mut self,id:Uuid,meta:Meta,index:usize,cx:&mut AsyncApp)->Result<WindowHandle<NoteView>>{
        let work=self.ws.as_ref().ok_or_else(||anyhow!("没有打开的工作区"))?;
        let ws=work.catalog.id;
        let root=work.root.clone();
        let app_root=self.desk.root.clone();
        let read_only=work.read_only;
        let select_root=root.clone();
        let read_root=app_root.clone();
        let (text,recovery)=cx.background_executor().spawn(async move{
            (workspace::read_note(&select_root,id),workspace::pending_recovery(&read_root,ws,id).ok().flatten())
        }).await;
        let text=text?;
        let screens=rolan_platform_windows::monitors::enumerate();
        let frame=self.prefs.note_frames.get(&ws).and_then(|all|all.get(&id));
        let rect=native::place_note(&screens,frame,index,self.bar_screen.as_deref()).ok_or_else(||anyhow!("没有便签显示器"))?;
        let initial=cx.update(|app|Bounds::centered(None,size(px(328.),px(254.)),app));
        let api=self.handle.clone();
        let io=self.io.clone();
        let alpha=self.preview.unwrap_or(self.prefs.opacity);
        let opened=cx.open_window(native::options(initial,native::Role::Note),move|win,cx|{
            win.set_window_title("PA Work Tools · 独立便签");
            cx.new(|cx:&mut gpui::Context<NoteView>|{
                let raw=native::raw(win).unwrap_or_default();
                let move_api=api.clone();
                let ready=native::install(raw,native::Role::Note,move|frame|move_api.send(Command::NoteFrame(ws,id,frame))).is_ok()
                    && native::set_bounds(raw,rect);
                let close=api.clone();
                win.on_window_should_close(cx,move|_,_|{close.send(Command::Mutate(ws,id,Mutation::Close));false});
                cx.observe_window_activation(win,|note,win,cx|{
                    if !win.is_window_active(){note.flush(cx);}
                }).detach();
                win.bounds_changed(cx);
                NoteView::new(ws,id,root,app_root,api,io,meta,if ready{raw}else{0},read_only,text,recovery,alpha,cx)
            })
        }).await?;
        ensure!(opened.update(cx,|note,w,_|{if note.raw_hwnd==0{w.remove_window();false}else{true}})?,"不能创建便签窗口");
        Ok(opened)
    }

    async fn reconcile(&mut self,focus:Option<Uuid>,cx:&mut AsyncApp){
        let Some(work)=self.ws.as_ref()else{return;};
        let entries:Vec<_>=work.catalog.notes.iter().filter_map(|(id,meta)|{
            if self.mode.shows(meta) || self.mode==Visibility::Expanded && work.read_only && self.readonly_open.contains(id){
                Some((*id,meta.clone()))
            }else{None}
        }).collect();
        for (id,window) in &self.windows{
            let visible=entries.iter().any(|(i,_)|i==id) && self.prefs.enabled;
            let _=window.update(cx,|note,_,c|{if !visible{note.hide(c);}});
        }
        if !self.prefs.enabled{return;}
        for (index,(id,meta)) in entries.into_iter().enumerate(){
            if !self.eager(){break;}
            let window=if let Some(window)=self.windows.get(&id){*window}
                else{match self.note_window(id,meta.clone(),index,cx).await{
                    Ok(window)=>{self.windows.insert(id,window);window}
                    Err(_)=>{self.error=Some("部分便签内容无法读取；文件没有改动。".into());continue;}
                }};
            if !self.eager(){break;}
            let alpha=self.preview.unwrap_or(self.prefs.opacity);
            let _=window.update(cx,|note,win,cx|{
                let adjust_z=note.meta.pinned!=meta.pinned || !note.visible;
                note.apply_meta(meta.clone(),cx);
                note.set_opacity(alpha,cx);
                if adjust_z{native::top(note.raw_hwnd,meta.pinned);}
                let requested=focus==Some(id);
                if !note.visible || requested{
                    note.visible=true;
                    native::show(note.raw_hwnd,requested);
                    if requested{note.focus(win,cx);}
                    cx.notify();
                }
            });
        }
    }

    async fn transition(&mut self,mode:Visibility,focus_bar:bool,cx:&mut AsyncApp)->Result<()>{
        self.mode=mode;
        if mode==Visibility::Expanded {
            self.ensure_bar(focus_bar,cx).await?;
            if self.eager(){self.ensure_workspace(cx).await?;}
        }else if let Some(bar)=self.bar{
            let _=bar.update(cx,|view,w,c|{view.hide_dropdown(w,c);native::hide(view.hwnd);});
        }
        self.reconcile(None,cx).await;
        // A pinned reference can overlap the toolbar. Raise the toolbar only
        // on an explicit reveal, without refocusing or raising every note.
        if mode==Visibility::Expanded && focus_bar && self.eager(){
            if let Some(bar)=self.bar {let _=bar.update(cx,|view,_,_|native::top(view.hwnd,true));}
        }
        Ok(())
    }

    fn hold_all_edits(&self,held:bool,cx:&mut AsyncApp){
        for window in self.windows.values(){let _=window.update(cx,|note,_,c|note.hold_edits(held,c));}
    }

    async fn flush_writes(&mut self,only:Option<Uuid>,allow_recovery:bool,cx:&mut AsyncApp)->bool{
        let ends=Instant::now()+Duration::from_secs(3);
        loop{
            let complete=self.windows.iter().filter(|(id,_)|only.is_none_or(|one|**id==one))
                .all(|(_,win)|win.update(cx,|note,_,c|{
                    note.flush(c);
                    if allow_recovery{note.terminal_ready()}else{note.durable()}
                }).unwrap_or(false));
            if complete{return true;}
            if Instant::now()>=ends{return false;}
            cx.background_executor().timer(Duration::from_millis(18)).await;
        }
    }

    async fn close_window(&mut self,id:Uuid,cx:&mut AsyncApp){
        if let Some(window)=self.windows.get(&id){
            let _=window.update(cx,|note,_,c|note.hide(c));
        }
        if self.flush_writes(Some(id),true,cx).await{
            if let Some(w)=self.windows.remove(&id){let _=w.update(cx,|_,win,_|win.remove_window());}
        }else{
            self.error=Some("有未落盘的便签，编辑稿仍保留。请重新打开后重试或另存。".into());
        }
    }

    async fn edit(&mut self,ws:Uuid,id:Uuid,change:Mutation,cx:&mut AsyncApp)->Result<()>{
        let Some(work)=self.ws.as_ref().filter(|w|w.catalog.id==ws)else{return Ok(());};
        if work.read_only{
            if matches!(&change,Mutation::Close){self.readonly_open.remove(&id);self.close_window(id,cx).await;}
            return Ok(());
        }
        let mut next=work.catalog.clone();
        let opened=next.notes.values().filter(|m|m.open).count();
        let Some(meta)=next.notes.get_mut(&id)else{return Ok(());};
        let mut focus=None;
        let mut close=false;
        match change{
            Mutation::Open=>{ensure!(!meta.trashed,"请先恢复回收区便签");ensure!(meta.open||opened<MAX_VISIBLE,"已打开 12 张；先关闭一张");meta.open=true;focus=Some(id);}
            Mutation::Close=>{meta.open=false;close=true;}
            Mutation::Trash=>{meta.trashed=true;meta.open=false;close=true;}
            Mutation::Restore=>{meta.trashed=false;meta.open=false;}
            Mutation::Pin(pinned)=>meta.pinned=pinned,
            Mutation::Title(title)=>meta.title=title.chars().filter(|c|!c.is_control()).take(80).collect(),
            Mutation::Summary(summary)=>meta.summary=summary,
            Mutation::Group(group)=>meta.group=group.filter(|g|next.groups.contains_key(g)),
            Mutation::Paper(paper)=>meta.paper=paper,
            Mutation::ImageSize(key,size)=>{if !key.is_empty()&&(meta.image_sizes.len()<128||meta.image_sizes.contains_key(&key)){meta.image_sizes.insert(key,size);}}
        }
        if next!=work.catalog{self.save_catalog(next,cx).await?;}
        if close{self.close_window(id,cx).await;}
        else{self.reconcile(focus,cx).await;}
        Ok(())
    }

    fn opacity(&mut self,value:u8,cx:&mut AsyncApp){
        let alpha=value.clamp(prefs::OPACITY_MIN,100);
        self.preview=(alpha!=self.prefs.opacity).then_some(alpha);
        for window in self.windows.values(){let _=window.update(cx,|note,_,c|note.set_opacity(alpha,c));}
    }

    async fn command(&mut self,command:Command,cx:&mut AsyncApp)->Result<()>{
        if self.frozen && !matches!(&command,Command::Flush(_)|Command::Resume|Command::HideAll){return Ok(());}
        match command{
            Command::Flush(reply)=>{
                self.frozen=true;
                self.hold_all_edits(true,cx);
                let success=self.flush_writes(None,true,cx).await;
                let _=reply.try_send(success);
            }
            Command::Resume=>{self.frozen=false;self.hold_all_edits(false,cx);}
            Command::Show=>{
                if !self.prefs.enabled{
                    let mut next=self.prefs.clone();next.enabled=true;
                    if self.save_prefs(next,true,cx).await.is_err(){
                        self.error=Some("默认热键可能被占用。可以在「设置」改键或清空，再启用便签。".into());
                    }
                }else{
                    let desk=self.desk.clone();let next=self.prefs.clone();
                    if cx.background_executor().spawn(async move{desk.set_notes_prefs(next,true)}).await.is_err(){
                        self.error=Some("便签可手动打开；当前热键未成功注册。".into());
                    }
                }
                self.transition(Visibility::Expanded,true,cx).await?;
            }
            Command::Toggle=>if self.prefs.enabled{self.transition(self.mode.toggle(),true,cx).await?;},
            Command::Collapse=>self.transition(Visibility::References,false,cx).await?,
            Command::HideAll=>self.transition(Visibility::Hidden,false,cx).await?,
            Command::Preview(value)=>self.opacity(value,cx),
            Command::Settings{enabled,login,hotkey,opacity}=>{
                let mut next=self.prefs.clone();
                next.enabled=enabled;next.login=login;next.hotkey=hotkey;next.opacity=opacity;
                match self.save_prefs(next,true,cx).await{
                    Ok(())=>{
                        self.error=Some("便签设置已保存。".into());
                        self.opacity(self.prefs.opacity,cx);
                        if enabled && self.mode==Visibility::Expanded{self.ensure_workspace(cx).await?;}
                        self.reconcile(None,cx).await;
                    }
                    Err(_)=>self.error=Some("无法保存（热键冲突、格式不受支持或配置不可写）；旧设置保留。".into()),
                }
            }
            Command::New(origin,group)=>{
                if origin.is_some() && self.ws.as_ref().map(|target|target.catalog.id)!=origin{return Ok(());}
                if self.prefs.enabled{self.make_note(group,cx).await?;}
                else{self.error=Some("请先在「设置」启用便签。".into());}
            }
            Command::Open(ws,id)=>{
                if self.ws.as_ref().is_some_and(|work|work.catalog.id==ws && work.read_only){
                    if self.readonly_open.len()<MAX_VISIBLE{self.readonly_open.insert(id);self.reconcile(Some(id),cx).await;}
                }else if let Err(_)=self.edit(ws,id,Mutation::Open,cx).await{
                    if self.error.is_none(){self.error=Some("无法打开；如已打开 12 张，请先关闭一张。".into());}
                }
            }
            Command::Mutate(ws,id,change)=>self.edit(ws,id,change,cx).await?,
            Command::Group(ws,id,name)=>{
                if let Some(work)=self.ws.as_ref().filter(|w|w.catalog.id==ws && !w.read_only){
                    let mut next=work.catalog.clone();
                    if let Some(name)=name{
                        let name: String=name.chars().filter(|c|!c.is_control()).take(64).collect();
                        if !name.trim().is_empty(){next.groups.insert(id.unwrap_or_else(Uuid::new_v4),name);}
                    }else if let Some(id)=id{next.remove_group(id);}
                    if next!=work.catalog{self.save_catalog(next,cx).await?;self.reconcile(None,cx).await;}
                }
            }
            Command::Pick(picker)=>{
                if self.picker_pending{return Ok(());}
                self.picker_pending=true;
                let handle=self.handle.clone();
                cx.spawn(async move |_|{
                    let chosen=rfd::AsyncFileDialog::new().pick_folder().await.map(|file|file.path().to_owned());
                    handle.send(Command::Picked(picker,chosen));
                }).detach();
            }
            Command::Picked(picker,path)=>{
                self.picker_pending=false;
                let Some(path)=path else{return Ok(());};
                if matches!(picker,Picker::Backup){
                    self.hold_all_edits(true,cx);
                    if !self.flush_writes(None,false,cx).await{
                        self.hold_all_edits(false,cx);
                        self.error=Some("当前有未保存的稿件，请先保存再备份。".into());return Ok(());
                    }
                    if let Some(work)=self.ws.take(){
                        let (work,done)=cx.background_executor().spawn(async move{let done=work.backup_to(&path).is_ok();(work,done)}).await;
                        self.ws=Some(work);
                        self.error=Some(if done{"已备份到所选目录中的 PA-Notes 文件夹。"}else{"工作区备份未完成，原件未改动。"}.into());
                    }
                    self.hold_all_edits(false,cx);
                }else if !self.prefs.enabled{
                    self.error=Some("请先在「设置」启用便签。".into());
                }else{
                    let result=cx.background_executor().spawn(async move{
                        match picker{Picker::Create=>Workspace::create(path),_=>Workspace::open(path,None)}
                    }).await;
                    self.switch_to(result,cx).await?;
                }
            }
            Command::Switch(id)=>{
                if self.ws.as_ref().is_some_and(|w|w.catalog.id==id){return Ok(());}
                if let Some(location)=self.prefs.workspaces.iter().find(|w|w.id==id).cloned(){
                    let result=cx.background_executor().spawn(async move{Workspace::open(location.path,Some(location.id))}).await;
                    self.switch_to(result,cx).await?;
                }
            }
            Command::Reveal=>{
                if let Some(root)=self.ws.as_ref().map(|w|w.root.clone()){
                    if let Some(windows)=std::env::var_os("WINDIR"){
                        let path=PathBuf::from(windows).join("explorer.exe");
                        let _=std::process::Command::new(path).arg(root).spawn();
                    }
                }
            }
            Command::NoteFrame(ws,id,frame)=>{
                if self.ws.as_ref().is_some_and(|w|w.catalog.id==ws){
                    let mut next=self.prefs.clone();
                    let frames=next.note_frames.entry(ws).or_default();
                    if frames.get(&id)!=Some(&frame){frames.insert(id,frame);self.save_prefs(next,false,cx).await?;}
                }
            }
            Command::BarFrame(frame)=>{
                self.bar_screen=Some(frame.monitor.clone());
                let mut next=self.prefs.clone();
                if next.bar_frames.get(&frame.monitor)!=Some(&frame){
                    next.bar_frames.insert(frame.monitor.clone(),frame);self.save_prefs(next,false,cx).await?;
                }
            }
            Command::BarResize=>self.resize_bar(cx,false),
            Command::Topology=>{
                if self.bar.is_none(){return Ok(());}
                self.resize_bar(cx,true);
                let screens=rolan_platform_windows::monitors::enumerate();
                let opacity=self.preview.unwrap_or(self.prefs.opacity);
                let contrast=native::high_contrast();
                let alpha=native::transparency();
                let current=self.ws.as_ref().map(|ws|ws.catalog.id);
                for (index,(id,window)) in self.windows.iter().enumerate(){
                    let saved=current.and_then(|w|self.prefs.note_frames.get(&w)).and_then(|map|map.get(id));
                    let _=window.update(cx,|note,w,c|{
                        let offscreen=native::actual(note.raw_hwnd).is_none_or(|rect|!screens.monitors.iter().any(|monitor|{
                            let corner=monitor.work_rect;
                            corner.contains(rect.left+10,rect.top+10)&& corner.contains(rect.left+30,rect.top+22)
                        }));
                        if offscreen { if let Some(rect)=native::place_note(&screens,saved,index,self.bar_screen.as_deref()){
                            native::set_bounds(note.raw_hwnd,rect);
                        }}
                        note.appearance(contrast,alpha,w,c);
                        note.set_opacity(opacity,c);c.notify();
                    });
                }
            }
        }
        Ok(())
    }

    async fn switch_to(&mut self,work:Result<Workspace>,cx:&mut AsyncApp)->Result<()>{
        let Ok(work)=work else{
            self.error=Some("无法打开所选工作区；原目录和便签未改动。".into());return Ok(());
        };
        self.hold_all_edits(true,cx);
        if !self.flush_writes(None,false,cx).await{
            self.hold_all_edits(false,cx);
            self.error=Some("有未保存的便签，暂未切换工作区。可返回便签重试保存或另存。".into());return Ok(());
        }
        if let Err(_)=self.adopt(work,cx).await{
            self.hold_all_edits(false,cx);
            self.error=Some("不能登记该工作区，可能是已登记工作区的副本。当前工作区仍保留。".into());
            return Ok(());
        }
        self.reconcile(None,cx).await;
        Ok(())
    }
}

use anyhow::Context as _;
