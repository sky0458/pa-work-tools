//! Independent GPUI notes. Disabled by default; no window, filesystem scan, or periodic job until use.
#[path = "notes_assets.rs"]
mod assets;
#[path = "notes_capture.rs"]
mod capture;
#[path = "notes_clipboard.rs"]
mod clipboard;
#[path = "notes_bar.rs"]
pub(crate) mod bar;
#[path = "notes_document.rs"]
mod document;
#[path = "notes_editing.rs"]
mod editing;
#[path = "notes_editor.rs"]
mod editor;
#[path = "notes_layout.rs"]
mod layout;
#[path = "notes_native.rs"]
mod native;
#[path = "notes_prefs.rs"]
pub(crate) mod prefs;
#[path = "notes_theme.rs"]
mod theme;
#[path = "notes_workspace.rs"]
mod workspace;

use anyhow::{anyhow, ensure, Result};
use gpui::{px,size,App,AppContext,AsyncApp,Bounds,Entity,WindowHandle};
use std::{cell::{Cell,RefCell},collections::{BTreeMap,BTreeSet},path::PathBuf,rc::Rc,
    sync::{Arc,atomic::{AtomicU64,AtomicU8,Ordering}},time::{Duration,Instant}};
use uuid::Uuid;
use crate::desk::Desk;
use rolan_core::geometry::{Rect,MonitorSet};
use self::{bar::{Bar,BarMode,Data,Flyout,Pane},editor::NoteView,prefs::{Frame,Location,Prefs},
    workspace::{Catalog,ImageSize,Meta,Paper,Visibility,Workspace,MAX_VISIBLE}};

#[derive(Clone,Copy)]
pub enum Picker { Create, Open, Backup }

pub enum Mutation {
    Open, Close, Pin(bool), Trash, Restore, Title(String), Summary(String),
    Group(Option<Uuid>), Paper(Paper), ImageSize(String,ImageSize),
}

pub enum Command {
    Show, Toggle, HideAll, Topology,
    BarFold(bool), BarContact, BarIdle(u64),
    Flyout(Pane,Rect), MenuLayout(u64), DismissMenu(u64,bool), ManageInWorkbench,
    New(Option<Uuid>,Option<Uuid>),
    Open(Uuid,Uuid),
    Mutate(Uuid,Uuid,Mutation),
    Purge(Uuid,Vec<Uuid>),
    Group(Uuid,Option<Uuid>,Option<String>),
    Settings{enabled:bool,login:bool,hotkey:String,opacity:u8,auto_collapse_bar:bool,delete_line_hotkey:bool,indent_spaces:u8,indent_tabs:bool,lease:u64,revision:u64},
    Preview{lease:u64,revision:u64,value:u8}, CancelPreview(u64), Switch(Uuid),
    Pick(Picker), Picked(Picker,Option<PathBuf>), Reveal,
    NoteFrame(Uuid,Uuid,Frame), BarFrame(Frame),
    Flush(async_channel::Sender<bool>), Resume,
}

fn purge_trace(ws:Uuid,stage:&'static str){
    if ws.as_u128()==0x9681a67e_5e0f_4036_b7e6_2f349cb87e17&&native::fixture_opt_in(){crate::startup_trace::mark(stage);}
}

const HIDDEN:u8=0;
const SUMMONED:u8=1;
const MANUAL:u8=2;

#[derive(Clone)]
pub struct Handle {
    tx:async_channel::Sender<(u64,Command)>,
    fence:Arc<AtomicU64>,
    wants:Arc<AtomicU8>,
    visibility_signal:async_channel::Sender<()>,
    priority_hide:async_channel::Sender<()>,
    leases:Arc<AtomicU64>,
}
impl Handle {
    pub fn shown(&self)->bool{self.wants.load(Ordering::Acquire)!=HIDDEN}
    fn attachment_fence(&self)->Arc<AtomicU64>{self.fence.clone()}
    pub fn lease(&self)->u64{self.leases.fetch_add(1,Ordering::Relaxed)+1}
    pub fn send(&self,command:Command){
        let visibility=match &command{
            Command::Show=>{self.wants.store(MANUAL,Ordering::Release);true}
            Command::HideAll=>{self.wants.store(HIDDEN,Ordering::Release);true}
            Command::Toggle=>{
                let _=self.wants.fetch_update(Ordering::AcqRel,Ordering::Acquire,|state|
                    Some(if state==HIDDEN{SUMMONED}else{HIDDEN}));
                true
            }
            _=>false,
        };
        if visibility{
            self.fence.fetch_add(1,Ordering::AcqRel);
            if !self.shown(){let _=self.priority_hide.try_send(());}
            let _=self.visibility_signal.try_send(());
            return;
        }
        let next=matches!(&command,Command::Switch(_)|Command::Picked(Picker::Open|Picker::Create,Some(_))|Command::Flush(_)|
            Command::Mutate(_,_,Mutation::Close|Mutation::Trash)|Command::Purge(_, _));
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

#[derive(Default)]
struct Surfaces {
    bar:Option<WindowHandle<Bar>>,
    menu:Option<WindowHandle<Flyout>>,
    notes:BTreeMap<Uuid,WindowHandle<NoteView>>,
}

#[derive(Clone,Copy)]
struct Preview { lease:u64,value:u8 }

#[derive(Clone)]
pub struct Link {
    pub state:Entity<Data>,
    host:Rc<Cell<Option<WindowHandle<crate::home::Home>>>>,
}
impl Link {
    pub fn bind(&self,host:WindowHandle<crate::home::Home>){self.host.set(Some(host));}
    fn update(&self,cx:&mut AsyncApp,apply:impl FnOnce(&mut Data,&mut gpui::Context<Data>))->bool{
        self.host.get().is_some_and(|host|
            host.update(cx,|_,_,c|self.state.update(c,apply)).is_ok())
    }

    /// Acquire the fallible window context before creating a Notes surface.
    /// GPUI can poll this task inside a native modal loop; do not call its
    /// panicking AsyncApp::update/open_window wrappers across that borrow.
    async fn open<T:gpui::Render+'static>(
        &self,cx:&mut AsyncApp,role:native::Role,width:f32,height:f32,
        make:impl FnOnce(&mut gpui::Window,&mut App)->Entity<T>+'static,
    )->Result<WindowHandle<T>>{
        let mut make=Some(make);
        let until=Instant::now()+Duration::from_secs(2);
        let mut delay=8;
        loop{
            if let Some(host)=self.host.get(){
                if let Ok(task)=gpui::AnyWindowHandle::from(host).update(cx,|_,_,app|{
                    let initial=Bounds::centered(None,size(px(width),px(height)),app);
                    app.open_window(native::options(initial,role),make.take().expect("owned notes builder"))
                }){
                    return task.await;
                }
            }
            ensure!(Instant::now()<until,"便签界面暂不可用");
            cx.background_executor().timer(Duration::from_millis(delay)).await;
            delay=(delay*2).min(128);
        }
    }
}

pub fn start(desk:Arc<Desk>,cx:&mut App)->(Handle,Link){
    let(tx,rx)=async_channel::bounded(128);
    let(visibility_signal,vis)=async_channel::bounded(1);
    let(priority_hide,hide)=async_channel::bounded(1);
    let handle=Handle{tx,fence:Arc::new(AtomicU64::new(0)),wants:Arc::new(AtomicU8::new(HIDDEN)),
        visibility_signal,priority_hide,leases:Arc::new(AtomicU64::new(0))};
    let prefs=desk.locked().notes_prefs.clone();
    let issue=desk.locked().notes_settings_error.clone();
    let effective_opacity=prefs.opacity;
    let data=Link{state:cx.new(|_|Data{prefs:Rc::new(prefs.clone()),effective_opacity,feedback:issue.clone(),..Default::default()}),
        host:Rc::new(Cell::new(None))};
    let surfaces=Rc::new(RefCell::new(Surfaces::default()));
    let visible_surfaces=surfaces.clone();
    let visibility=handle.clone();
    let visible_data=data.clone();
    let mut session=Controller{
        pref_snapshot:Rc::new(prefs.clone()),prefs,desk,handle:handle.clone(),io:Io::new(),bar:None,bar_screen:None,
        menu:None,anchor:None,menu_serial:0,pref_revision:0,preview_epoch:0,
        windows:BTreeMap::new(),ws:None,surfaces,data:data.clone(),
        mode:Visibility::Hidden,preview:None,error:issue,opening:false,picker_pending:false,readonly_open:BTreeSet::new(),
        frozen:false,fence:0,snapshot:None,
    };
    cx.spawn(async move |cx|{
        // A folder or image job can be awaiting disk on the controller.
        // All-hide still runs on the owner UI thread without waiting for I/O.
        while hide.recv().await.is_ok(){
            let mut delay=8;
            while !visibility.shown(){
                let (bar,menu,notes)={let live=visible_surfaces.borrow();
                    (live.bar,live.menu,live.notes.values().copied().collect::<Vec<_>>())};
                let mut busy=false;
                if let Some(w)=menu{busy|=w.update(cx,|menu,_,c|{native::hide(menu.hwnd);menu.end(c);}).is_err();}
                if let Some(w)=bar{busy|=w.update(cx,|bar,_,_|bar.hide()).is_err();}
                for w in notes{busy|=w.update(cx,|note,_,c|note.hide(c)).is_err();}
                if !busy{
                    // Do not publish an older hidden state over a new Show.
                    if !visibility.shown(){
                        let _=visible_data.update(cx,|data,c|{if data.visible{data.visible=false;c.notify();}});
                    }
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(delay)).await;
                delay=(delay*2).min(128);
            }
        }
    }).detach();
    cx.spawn(async move |cx|{
        loop {
            let intent=vis.recv();let ordinary=rx.recv();
            futures::pin_mut!(intent,ordinary);
            let result=match futures::future::select(intent,ordinary).await{
                futures::future::Either::Left((Ok(()),_))=>{
                    session.fence=session.handle.fence.load(Ordering::Acquire);
                    session.visibility(cx).await
                }
                futures::future::Either::Right((Ok((fence,command)),_))=>{
                    session.fence=fence;
                    session.command(command,cx).await
                }
                _=>break,
            };
            if result.is_err() && session.error.is_none(){
                session.error=Some("便签操作未完成；原文件已保留。".into());
            }
            session.refresh_bar(cx);
        }
    }).detach();
    (handle,data)
}

struct Controller{
    prefs:Prefs,
    pref_snapshot:Rc<Prefs>,
    pref_revision:u64,
    preview_epoch:u64,
    desk:Arc<Desk>,
    handle:Handle,
    io:Io,
    bar:Option<WindowHandle<Bar>>,
    bar_screen:Option<String>,
    menu:Option<WindowHandle<Flyout>>,
    anchor:Option<Rect>,
    menu_serial:u64,
    windows:BTreeMap<Uuid,WindowHandle<NoteView>>,
    ws:Option<Workspace>,
    data:Link,
    surfaces:Rc<RefCell<Surfaces>>,
    mode:Visibility,
    preview:Option<Preview>,
    error:Option<String>,
    opening:bool,
    picker_pending:bool,
    readonly_open:BTreeSet<Uuid>,
    frozen:bool,
    fence:u64,
    snapshot:Option<Rc<Catalog>>,
}

impl Controller{
    fn eager(&self)->bool{self.handle.shown() && self.fence==self.handle.fence.load(Ordering::Acquire)}
    fn shade(&self)->u8{self.preview.map_or(self.prefs.opacity,|p|p.value)}
    fn refresh_bar(&self,cx:&mut AsyncApp){
        let next=Data{
            prefs:self.pref_snapshot.clone(),catalog:self.snapshot.clone(),visible:self.handle.shown() && self.mode==Visibility::Expanded,
            effective_opacity:self.shade(),pref_revision:self.pref_revision,
            read_only:self.ws.as_ref().is_some_and(|w|w.read_only),feedback:self.error.clone(),loading:self.opening,
            bound:self.desk.locked().bound.values().any(|(_,action)|action==prefs::ACTION),
            picker_pending:self.picker_pending,
        };
        let _=self.data.update(cx,|data,c|{if *data!=next{*data=next;c.notify();}});
    }

    async fn save_prefs(&mut self,next:Prefs,manual:bool,cx:&mut AsyncApp)->Result<()>{
        let desk=self.desk.clone();
        let next_saved=next.clone();
        cx.background_executor().spawn(async move{desk.set_notes_prefs(next_saved,manual)}).await?;
        if next!=self.prefs{self.pref_snapshot=Rc::new(next.clone());}
        self.prefs=next;
        Ok(())
    }

    async fn ensure_bar(&mut self,focus:bool,cx:&mut AsyncApp)->Result<()>{
        if self.bar.is_none(){
            let screen=rolan_platform_windows::monitors::monitor_at_cursor()
                .or_else(||rolan_platform_windows::monitors::enumerate().primary().cloned()).ok_or_else(||anyhow!("没有显示器"))?;
            let rect=native::place_bar(&screen,self.prefs.bar_frames.get(&screen.key),native::BAR_HEIGHT);
            self.bar_screen=Some(screen.key);
            let api=self.handle.clone();
            let data=self.data.state.clone();
            let bar=self.data.open(cx,native::Role::Bar,584.,native::BAR_HEIGHT as f32,move|win,cx|{
                win.set_window_title("PA Work Tools · 便签工具栏");
                cx.new(|cx:&mut gpui::Context<Bar>|{
                    let hwnd=native::raw(win).unwrap_or_default();
                    let notify=api.clone();
                    let drag=api.clone();
                    let ready=native::install(hwnd,native::Role::Bar,move|frame|notify.send(Command::BarFrame(frame)),
                        move||drag.send(Command::DismissMenu(0,false))).is_ok() && native::set_bounds(hwnd,rect);
                    let contact=api.clone();
                    if ready{native::watch_bar(hwnd,move||contact.send(Command::BarContact));}
                    let close=api.clone();
                    win.on_window_should_close(cx,move|_,_|{close.send(Command::BarFold(true));false});
                    win.bounds_changed(cx);
                    Bar::new(if ready{hwnd}else{0},rect,api,data,cx)
                })
            }).await?;
            if bar.update(cx,|view,w,_|{if view.hwnd==0{w.remove_window();false}else{true}})?{
                self.bar=Some(bar);self.surfaces.borrow_mut().bar=Some(bar);
            }else{return Err(anyhow!("无法创建独立便签工具栏"));}
        }
        self.refresh_bar(cx);
        if let Some(bar)=self.bar.filter(|_|self.mode==Visibility::Expanded && self.eager()){
            let _=bar.update(cx,|view,w,c|{
                if !native::is_topmost(view.hwnd){native::top(view.hwnd,true);}
                let activate=focus&&!view.mode().folded();
                native::show(view.hwnd,activate);
                if activate{view.focus(w,c);}
            });
        }
        Ok(())
    }

    fn topology_bar(&mut self,cx:&mut AsyncApp){
        let Some(bar)=self.bar else{return;};
        let screens=rolan_platform_windows::monitors::enumerate();
        let Some(screen)=self.bar_screen.as_deref().and_then(|key|screens.by_key(key)).or_else(||screens.primary())else{return;};
        let _=bar.update(cx,|root,w,c|{
            root.set_frame(native::place_bar(screen,self.prefs.bar_frames.get(&screen.key),native::BAR_HEIGHT),w,c);
            root.appearance(native::high_contrast(),native::transparency(),w,c);
        });
        self.layout_menu(0,&screens,cx);
    }

    fn layout_menu(&self,serial:u64,screens:&MonitorSet,cx:&mut AsyncApp){
        let (Some(menu),Some(anchor))=(self.menu,self.anchor)else{return;};
        let _=menu.update(cx,|root,w,c|{
            if root.serial==0 || serial!=0 && root.serial!=serial{return;}
            let (width,height)=root.dimensions();
            if let Some(bounds)=native::place_menu(screens,anchor,width,height){
                root.set_flip(bounds.left<anchor.left,c);
                native::set_bounds(root.hwnd,bounds);
                w.bounds_changed(c);
            }
        });
    }

    fn dismiss_menu(&mut self,serial:u64,focus:bool,cx:&mut AsyncApp){
        if serial!=0 && serial!=self.menu_serial{return;}
        let was_open=self.anchor.take().is_some();
        if let Some(menu)=self.menu{let _=menu.update(cx,|root,_,c|{native::hide(root.hwnd);root.end(c);});}
        if let Some(bar)=self.bar{
            let _=bar.update(cx,|root,w,c|{
                if focus && self.handle.shown() && !root.mode().folded(){
                    native::show(root.hwnd,true);root.focus(w,c);
                }
                if was_open{root.contact(self.prefs.auto_collapse_bar,c);}
            });
        }
    }

    async fn open_menu(&mut self,pane:Pane,anchor:Rect,cx:&mut AsyncApp)->Result<()>{
        if !self.eager(){return Ok(());}
        let Some(bar)=self.bar else{return Ok(());};
        let owner=bar.update(cx,|root,_,_|{root.stop_leave();if root.mode().folded(){0}else{root.hwnd}})?;
        if owner==0{return Ok(());}
        if self.menu.is_none(){
            let data=self.data.state.clone();
            let api=self.handle.clone();
            let menu=self.data.open(cx,native::Role::Menu,199.,120.,move|win,cx|{
                win.set_window_title("PA Work Tools · 便签菜单");
                cx.new(|cx:&mut gpui::Context<Flyout>|{
                    let raw=native::raw(win).unwrap_or_default();
                    let ok=native::install(raw,native::Role::Menu,|_|{},||{}).is_ok() && native::owner(raw,owner).is_ok();
                    let close=api.clone();
                    let id=cx.weak_entity();
                    win.on_window_should_close(cx,move|_,c|{
                        let _=id.update(c,|menu,_|close.send(Command::DismissMenu(menu.serial,false)));
                        false
                    });
                    let hide=api.clone();
                    cx.observe_window_activation(win,move|menu,_,_|{
                        if menu.serial!=0 && !native::foreground(menu.hwnd){hide.send(Command::DismissMenu(menu.serial,false));}
                    }).detach();
                    Flyout::new(if ok{raw}else{0},api,data,cx)
                })
            }).await?;
            ensure!(menu.update(cx,|root,w,_|{if root.hwnd==0{w.remove_window();false}else{true}})?,"无法建立便签菜单");
            self.menu=Some(menu);self.surfaces.borrow_mut().menu=Some(menu);
        }
        if !self.eager(){return Ok(());}
        self.menu_serial=self.menu_serial.wrapping_add(1).max(1);
        self.anchor=Some(anchor);
        let menu=self.menu.expect("created menu");
        menu.update(cx,|root,w,c|root.present(pane,self.menu_serial,w,c))?;
        self.layout_menu(self.menu_serial,&rolan_platform_windows::monitors::enumerate(),cx);
        if self.eager(){menu.update(cx,|root,_,_|native::show(root.hwnd,true))?;}
        Ok(())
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
        self.surfaces.borrow_mut().notes.clear();
        for (_,window) in std::mem::take(&mut self.windows){
            let _=window.update(cx,|note,w,c|{note.hide(c);w.remove_window();});
        }
        self.io.reset();
        self.readonly_open.clear();
        self.snapshot=Some(Rc::new(work.catalog.clone()));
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
        if result.is_ok(){self.snapshot=Some(Rc::new(updated.catalog.clone()));}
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
        if result.is_ok(){self.snapshot=Some(Rc::new(work.catalog.clone()));}
        self.ws=Some(work);
        match result{
            Ok(id)=>self.reconcile(Some(id),cx).await,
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
        let api=self.handle.clone();
        let io=self.io.clone();
        let alpha=self.shade();
        let delete_line_hotkey=self.prefs.delete_line_hotkey;
        let indent=(self.prefs.indent_spaces,self.prefs.indent_tabs);
        let opened=self.data.open(cx,native::Role::Note,328.,254.,move|win,cx|{
            win.set_window_title("PA Work Tools · 独立便签");
            cx.new(|cx:&mut gpui::Context<NoteView>|{
                let raw=native::raw(win).unwrap_or_default();
                let move_api=api.clone();
                let ready=native::install(raw,native::Role::Note,move|frame|move_api.send(Command::NoteFrame(ws,id,frame)),||{}).is_ok()
                    && native::set_bounds(raw,rect);
                let close=api.clone();
                win.on_window_should_close(cx,move|_,_|{close.send(Command::Mutate(ws,id,Mutation::Close));false});
                cx.observe_window_activation(win,|note,win,cx|{
                    if !win.is_window_active(){note.deactivated(cx);}
                }).detach();
                win.bounds_changed(cx);
                let note=NoteView::new(ws,id,root,app_root,api,io,meta,if ready{raw}else{0},read_only,text,recovery,alpha,delete_line_hotkey,indent,cx);
                note.bind_editor_focus(win,cx);
                note
            })
        }).await?;
        ensure!(opened.update(cx,|note,w,_|{if note.raw_hwnd==0{w.remove_window();false}else{true}})?,"不能创建便签窗口");
        Ok(opened)
    }

    async fn reconcile(&mut self,focus:Option<Uuid>,cx:&mut AsyncApp){
        let Some(work)=self.ws.as_ref()else{return;};
        let entries:Vec<_>=work.catalog.notes.iter().filter_map(|(id,meta)|{
            if self.handle.shown() && (self.mode.shows(meta) ||
                self.mode==Visibility::Expanded && work.read_only && self.readonly_open.contains(id)){
                Some((*id,meta.clone()))
            }else{None}
        }).collect();
        for (id,window) in &self.windows{
            let visible=entries.iter().any(|(i,_)|i==id) && self.prefs.enabled;
            let _=window.update(cx,|note,_,c|{
                note.set_delete_line_hotkey(self.prefs.delete_line_hotkey,c);
                note.set_indent(self.prefs.indent_spaces,self.prefs.indent_tabs,c);
                if !visible{note.hide(c);}
            });
        }
        if !self.prefs.enabled{return;}
        for (index,(id,meta)) in entries.into_iter().enumerate(){
            if !self.eager(){break;}
            let window=if let Some(window)=self.windows.get(&id){*window}
                else{match self.note_window(id,meta.clone(),index,cx).await{
                    Ok(window)=>{self.windows.insert(id,window);self.surfaces.borrow_mut().notes.insert(id,window);window}
                    Err(_)=>{self.error=Some("部分便签内容无法读取；文件没有改动。".into());continue;}
                }};
            if !self.eager(){break;}
            let alpha=self.shade();
            let _=window.update(cx,|note,win,cx|{
                // SW_HIDE retains the style. Avoid delivering a redundant
                // SetWindowPos/position notification to every warm paper.
                let adjust_z=note.meta.pinned!=meta.pinned || !note.visible && native::is_topmost(note.raw_hwnd)!=meta.pinned;
                note.apply_meta(meta.clone(),cx);
                note.set_opacity(alpha,cx);
                if adjust_z{native::top(note.raw_hwnd,meta.pinned);}
                let requested=focus==Some(id);
                if !note.visible || requested{
                    if requested{note.cancel_import(false);}
                    note.visible=true;
                    native::show(note.raw_hwnd,requested);
                    if requested{note.focus(win,cx);}
                    cx.notify();
                }
            });
        }
    }

    async fn visibility(&mut self,cx:&mut AsyncApp)->Result<()>{
        let demand=self.handle.wants.load(Ordering::Acquire);
        if demand==HIDDEN {
            self.mode=Visibility::Hidden;
            self.dismiss_menu(0,false,cx);
            if let Some(bar)=self.bar{let _=bar.update(cx,|root,_,_|root.hide());}
            self.reconcile(None,cx).await;
            return Ok(());
        }
        if self.frozen{return Ok(());}
        if demand==MANUAL{
            if !self.prefs.enabled{
                let mut next=self.prefs.clone();next.enabled=true;
                if self.save_prefs(next,true,cx).await.is_err(){
                    self.error=Some("默认热键可能被占用。可以在「设置」改键或清空，再启用便签。".into());
                }else{self.pref_revision=self.pref_revision.wrapping_add(1);}
            }else{
                let desk=self.desk.clone();let next=self.prefs.clone();
                if cx.background_executor().spawn(async move{desk.set_notes_prefs(next,true)}).await.is_err(){
                    self.error=Some("便签可手动打开；当前热键未成功注册。".into());
                }
            }
        }else if !self.prefs.enabled{return Ok(());}
        if !self.eager(){return Ok(());}
        self.mode=Visibility::Expanded;
        self.ensure_bar(true,cx).await?;
        if !self.eager(){return Ok(());}
        self.ensure_workspace(cx).await?;
        self.reconcile(None,cx).await;
        if self.eager(){
            if let Some(bar)=self.bar{let _=bar.update(cx,|root,_,_|native::top(root.hwnd,true));}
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
            if let Some(w)=self.windows.remove(&id){
                self.surfaces.borrow_mut().notes.remove(&id);let _=w.update(cx,|_,win,_|win.remove_window());
            }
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

    async fn purge_trash(&mut self,ws:Uuid,ids:Vec<Uuid>,cx:&mut AsyncApp)->Result<()>{
        purge_trace(ws,"notes-purge-controller-enter");
        let Some(work)=self.ws.as_ref().filter(|w|w.catalog.id==ws&&!w.read_only)else{purge_trace(ws,"notes-purge-unavailable");return Ok(());};
        let selected:std::collections::BTreeSet<_>=ids.iter().copied().collect();
        if selected.is_empty()||selected.len()!=ids.len()||!selected.iter().all(|id|
            work.catalog.notes.get(id).is_some_and(|m|m.trashed&&!m.open)){
            purge_trace(ws,"notes-purge-selection-changed");
            self.error=Some("选择已变化；请重新选择当前回收区便签。".into());return Ok(());
        }
        // A normal trashed note has no live window. If an earlier close
        // retained a recovery writer, quiesce it before any physical move.
        for id in &selected{
            if let Some(w)=self.windows.get(id){let _=w.update(cx,|note,_,c|{note.hold_edits(true,c);note.hide(c);});}
        }
        for id in &selected{
            if !self.flush_writes(Some(*id),true,cx).await{
                for id in &selected{if let Some(w)=self.windows.get(id){let _=w.update(cx,|note,_,c|note.hold_edits(false,c));}}
                purge_trace(ws,"notes-purge-writes-incomplete");
                self.error=Some("有选中便签的未结束写入；保留原稿，请稍后重试。".into());return Ok(());
            }
        }
        for id in &selected{
            if let Some(w)=self.windows.remove(id){
                self.surfaces.borrow_mut().notes.remove(id);
                let _=w.update(cx,|_,win,_|win.remove_window());
            }
        }
        let Some(mut work)=self.ws.take()else{return Ok(());};
        let app=self.desk.root.clone();
        purge_trace(ws,"notes-purge-transaction-start");
        let (work,result)=cx.background_executor().spawn(async move{
            let result=work.purge(&app,&ids);(work,result)
        }).await;
        if result.is_ok(){self.snapshot=Some(Rc::new(work.catalog.clone()));}
        self.ws=Some(work);
        match result{
            Ok(report)=>{
                purge_trace(ws,if report.residual{"notes-purge-committed-residual"}else{"notes-purge-committed"});
                let mut next=self.prefs.clone();
                if let Some(frames)=next.note_frames.get_mut(&ws){for id in &selected{frames.remove(id);}}
                let prefs_ok=if next!=self.prefs{self.save_prefs(next,false,cx).await.is_ok()}else{true};
                self.error=Some(if report.residual{format!("已移出 {} 张；部分暂存文件未清理，请检查 .pa-notes-purge-*。",report.count)}
                    else if !prefs_ok{format!("已永久删除 {} 张；窗口位置记录未清理。",report.count)}
                    else{format!("已永久删除 {} 张便签；保留共享附件。",report.count)});
            }
            Err(error)=>{
                // Error text is intentionally bounded to the product's
                // own recovery guidance, never OS paths or note contents.
                let detail=error.to_string();
                purge_trace(ws,if detail.contains("暂存"){"notes-purge-failed-staging"}else if detail.contains("索引"){"notes-purge-failed-index"}else{"notes-purge-failed-preflight"});
                self.error=Some(if detail.contains(".pa-notes-purge-")||detail.contains("暂存原稿"){
                    "未完成删除；原稿仍在原位或 .pa-notes-purge-* 暂存目录，请勿清理。".into()
                }else{"未完成永久删除；索引或文件不可写，已保留原记录。".into()});
            }
        }
        Ok(())
    }

    fn opacity(&mut self,cx:&mut AsyncApp){
        let alpha=self.shade();
        for w in self.windows.values(){
            let _=w.update(cx,|note,_,c|{note.set_opacity(alpha,c);});
        }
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
            Command::Show|Command::Toggle|Command::HideAll=>unreachable!("separate visibility mailbox"),
            Command::BarFold(fold)=>{
                if !self.eager(){return Ok(());}
                self.dismiss_menu(0,false,cx);
                if let Some(bar)=self.bar{
                    let accepted=bar.update(cx,|root,w,c|{
                        root.change_mode(if fold{BarMode::Manual}else{BarMode::Expanded},w,c);
                        root.mode().folded()==fold
                    })?;
                    if !accepted{return Ok(());}
                    if self.prefs.bar_manually_collapsed!=fold{
                        let mut next=self.prefs.clone();next.bar_manually_collapsed=fold;
                        self.save_prefs(next,false,cx).await?;
                    }
                }
            }
            Command::BarContact=>{
                if let Some(bar)=self.bar{
                    let eligible=self.eager()&&self.anchor.is_none();
                    let auto=eligible&&self.prefs.auto_collapse_bar;
                    let manual=bar.update(cx,|root,w,c|{
                        if eligible&&root.mode().folded()&&native::take_bar_reveal(root.hwnd){
                            let manual=root.mode()==BarMode::Manual;
                            // Same HWND; SetWindowPos NOACTIVATE/NOZORDER,
                            // never activate, show notes or open Workbench.
                            root.change_mode(BarMode::Expanded,w,c);
                            manual&&root.mode()==BarMode::Expanded
                        }else{root.contact(auto,c);false}
                    })?;
                    // Only the first reveal of a persisted manual collapse
                    // writes its updated preference. Automatic hover never does.
                    if manual&&self.prefs.bar_manually_collapsed{
                        let mut next=self.prefs.clone();next.bar_manually_collapsed=false;
                        self.save_prefs(next,false,cx).await?;
                    }
                }
            }
            Command::BarIdle(epoch)=>{
                if self.eager()&&self.prefs.auto_collapse_bar&&self.anchor.is_none(){
                    if let Some(bar)=self.bar{
                        let _=bar.update(cx,|root,w,c|if root.may_fold(epoch){root.change_mode(BarMode::Automatic,w,c);});
                    }
                }
            }
            Command::Flyout(pane,anchor)=>self.open_menu(pane,anchor,cx).await?,
            Command::MenuLayout(serial)=>self.layout_menu(serial,&rolan_platform_windows::monitors::enumerate(),cx),
            Command::DismissMenu(serial,focus)=>self.dismiss_menu(serial,focus,cx),
            Command::ManageInWorkbench=>{
                if !self.eager(){return Ok(());}
                self.dismiss_menu(0,false,cx);
                if let Some(home)=self.data.host.get(){let _=home.update(cx,|root,w,c|root.command("notes",w,c));}
            }
            Command::Preview{lease,revision,value}=>{
                if revision==self.pref_revision && lease>=self.preview_epoch{
                    self.preview_epoch=lease;
                    self.preview=Some(Preview{lease,value:value.clamp(prefs::OPACITY_MIN,100)});
                    self.opacity(cx);
                }
            }
            Command::CancelPreview(lease)=>{
                if self.preview.is_some_and(|p|p.lease==lease){self.preview=None;self.opacity(cx);}
            }
            Command::Settings{enabled,login,hotkey,opacity,auto_collapse_bar,delete_line_hotkey,indent_spaces,indent_tabs,lease,revision}=>{
                if revision!=self.pref_revision || self.preview.is_some_and(|p|p.lease>lease){
                    self.error=Some("另一处已更新便签设置；请使用当前值重新保存。".into());
                    return Ok(());
                }
                let mut next=self.prefs.clone();
                next.enabled=enabled;next.login=login;next.hotkey=hotkey;next.opacity=opacity;
                next.auto_collapse_bar=auto_collapse_bar;next.delete_line_hotkey=delete_line_hotkey;
                next.indent_spaces=indent_spaces;next.indent_tabs=indent_tabs;
                match self.save_prefs(next,true,cx).await{
                    Ok(())=>{
                        self.error=Some("便签设置已保存。".into());
                        self.pref_revision=self.pref_revision.wrapping_add(1);
                        self.preview_epoch=self.preview_epoch.max(lease).saturating_add(1);
                        self.preview=None;self.opacity(cx);
                        if let Some(bar)=self.bar{
                            if !auto_collapse_bar{let _=bar.update(cx,|root,w,c|{
                                root.stop_leave();
                                if root.mode()==BarMode::Automatic{root.change_mode(BarMode::Expanded,w,c);}
                            });}
                        }
                        if enabled && self.mode==Visibility::Expanded && self.eager(){self.ensure_workspace(cx).await?;}
                        if !enabled && self.handle.shown(){self.handle.send(Command::HideAll);}
                        self.reconcile(None,cx).await;
                    }
                    Err(_)=>{
                        if self.preview.is_some_and(|p|p.lease==lease){self.preview=None;self.opacity(cx);}
                        self.error=Some("无法保存（快捷键冲突、格式不受支持或配置不可写）；旧值保留。".into());
                    }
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
            Command::Purge(ws,ids)=>self.purge_trash(ws,ids,cx).await?,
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
            Command::Topology=>{
                if self.bar.is_none(){return Ok(());}
                self.topology_bar(cx);
                let screens=rolan_platform_windows::monitors::enumerate();
                let opacity=self.shade();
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
