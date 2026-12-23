//! The workbench routes all entry points through the same dispatch and services.
//! Entries are fields or typed actions, never shell fragments from a WebView.
use crate::{desk::{Desk,login_enabled},store::{Settings,TrayLeftClick,MODULES},remote::{Authentication,Options,Profile,Snapshot,Vault},migration,shortcuts};
use anyhow::{Result,ensure,Context as _};
use gpui::{prelude::*,div,px,rgb,rgba,App,Window,Context,Entity,FocusHandle,WindowHandle,AnyElement,uniform_list};
use rolan_core::model::{Id,SystemAction,BackdropMaterial};
use rolan_platform::TrayCommand;
use rolan_ui::{RolanApp,Screen,field::Field};
use serde_json::{json,Value};
use std::{sync::{Arc,atomic::{AtomicBool,Ordering}},collections::BTreeSet};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use rolan_platform_windows::{wake,backdrop::transparency_allowed};

#[path = "home_vault.rs"]
mod vault_ui;
use vault_ui::{CatalogEdit, Picker};

pub type Panel=WindowHandle<RolanApp>;
type Ctx<'a>=Context<'a,Home>;
pub(crate) type TraySettingsProbe=std::rc::Rc<std::cell::Cell<[Option<gpui::Point<gpui::Pixels>>;2]>>;
type GridProbe=std::rc::Rc<std::cell::RefCell<[Option<(Id,gpui::Bounds<gpui::Pixels>)>;3]>>;
const PAGES:[(&str,&str);6]=[("remote","远程会话"),("launcher","启动台"),("notes","便签"),("wheel","罗技设备"),("power","保持唤醒"),("settings","设置")];
fn initial_page(prefs: &Settings) -> &'static str {
    PAGES.iter().find(|v| prefs.remember_page && v.0 == prefs.last_page).map_or(PAGES[0].0, |p|p.0)
}
#[test]
fn remote_is_first_unless_the_user_explicitly_remembers_a_known_page() {
    let mut prefs = Settings::default();
    assert_eq!(initial_page(&prefs), "remote");
    assert_eq!(PAGES[1].0, "launcher");
    prefs.last_page = "launcher".into();
    assert_eq!(initial_page(&prefs), "remote");
    prefs.remember_page = true;
    assert_eq!(initial_page(&prefs), "launcher");
    prefs.last_page = "unknown".into();
    assert_eq!(initial_page(&prefs), "remote");
}

fn page_name(key:&str)->&'static str{PAGES.iter().find(|(k,_)|*k==key).map_or("启动台",|p|p.1)}
const KEYS:[(&str,&str);9]=[
    ("home","主窗"),("settings","设置"),("remote","远程会话"),("host","本机桌面"),
    ("previous","上个会话"),("next","下个会话"),("power-toggle","切换保活"),("wheel-pause","暂停 / 恢复滚轮"),("wheel-fix","恢复滚轮")
];
const PARAMETERS:[(&str,&str);8]=[("resolution","模式 · captured / low / high"),("detection_mode","检测 · hybrid / polling"),("poll_ms","轮询 ms"),("offline_poll_ms","离线 ms"),("timeout_ms","超时 ms"),("settle_ms","稳定等待 ms"),("fast_retry_budget_ms","快重试总时长 ms"),("event_probe_timeout_ms","事件探测 ms")];
const SWITCHES:[(&str,&str);5]=[("dry_run","只读演练"),("auto_repair_enabled","自动恢复"),("force_on_reconnect","重连强制恢复"),("usb_event_enabled","USB 事件"),("hidpp_event_enabled","HID++ 事件")];

#[derive(Clone)]
enum Editor {
    Catalog(CatalogEdit),
    Profile(Option<Profile>),RemoveProfile(Profile),ImportProfiles(Vault),ExportProfiles,BindCredential(Profile),UnbindCredential(Profile),
    Power,Tune,Hotkey(String),Group(Option<Id>),Url,Accent,Previous,Migration(migration::Preview),Defaults,
}
struct Form {mode:Editor,picker:Picker,title:String,fields:Vec<(String,Entity<Field>)>,flags:Vec<(String,bool)>}
impl Form {
    fn new(title:&str,mode:Editor)->Self{Self{title:title.into(),mode,picker:Picker::default(),fields:vec![],flags:vec![]}}
    fn field(mut self,cx:&mut Ctx<'_>,name:&str,value:impl Into<String>)->Self{
        let value=value.into();
        self.fields.push((name.into(),cx.new(|cx|Field::new(name,value,cx))));self
    }
    fn flag(mut self,name:&str,value:bool)->Self{self.flags.push((name.to_owned(),value));self}
    fn text(&self,n:usize,cx:&App)->String{self.fields[n].1.read(cx).text().trim().to_owned()}
    fn checked(&self,n:usize)->bool{self.flags[n].1}
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RemotePage { #[default] Saved, Settings, Controller, Vault }
impl RemotePage {
    fn back(self) -> Self {
        match self {
            Self::Saved | Self::Settings => Self::Saved,
            Self::Controller | Self::Vault => Self::Settings,
        }
    }
}
pub struct Home {
    pub panel:Panel,pub desk:Arc<Desk>,pub prefs:Settings,pub login:bool,pub shown:bool,
    pub pending_refresh:bool,pub quit:bool,pub restart:Arc<AtomicBool>,pub alpha:u8,
    pub display_changed:bool,pub tray_ready:bool,
    page:&'static str,focus:FocusHandle,capture_focus:FocusHandle,recording:bool,capture_waiting:bool,
    status:String,rev:u64,os_login:bool,busy:bool,
    glass:bool,contrast:bool,monitor:Value,vault:Snapshot,remote_page:RemotePage,refresh_epoch:u64,form:Option<Form>,selected:BTreeSet<Id>,
    sources:migration::Sources,dirty_position:Option<(i32,i32)>,
    grid_probe:Option<GridProbe>,
    tray_settings_probe:Option<TraySettingsProbe>,
    account_groups:bool,
    notes_handle:crate::notes::Handle,
    notes_state:Entity<crate::notes::bar::Data>,
    notes_hub:Option<Entity<crate::notes::bar::Flyout>>,

}
fn native(win:&Window)->windows_sys::Win32::Foundation::HWND{rolan_ui::window::native_handle(win).unwrap_or_default() as _}
impl Home {
    pub fn new(desk:Arc<Desk>,panel:Panel,restart:Arc<AtomicBool>,sources:migration::Sources,
        notes_handle:crate::notes::Handle,notes_state:Entity<crate::notes::bar::Data>,cx:&mut Ctx<'_>)->Self{
        let (prefs,login,rev,status)={let rt=desk.locked();(rt.prefs.clone(),rt.login_only,rt.revision,rt.error.clone().unwrap_or_default())};
        let page=initial_page(&prefs);
        let alpha=prefs.controller.floating_opacity_percent;
        Self{desk,panel,prefs,login,shown:false,pending_refresh:true,quit:false,restart,page,focus:cx.focus_handle(),capture_focus:cx.focus_handle(),recording:false,capture_waiting:false,status,rev,os_login:login_enabled(),
            busy:false,glass:false,contrast:crate::workbench_caption::high_contrast(),monitor:Value::Null,vault:Snapshot::default(),remote_page:RemotePage::Saved,refresh_epoch:0,form:None,selected:BTreeSet::new(),sources,alpha,dirty_position:None,display_changed:false,tray_ready:false,grid_probe:None,tray_settings_probe:None,account_groups:false,notes_handle,notes_state,notes_hub:None}
    }
    fn leave_notes(&mut self,next:&str,cx:&mut Ctx<'_>){
        if self.page=="notes" && next!="notes" {
            if let Some(hub)=self.notes_hub.as_ref(){hub.update(cx,|hub,c|hub.end(c));}
        }
    }
    fn notes_view(&mut self,cx:&mut Ctx<'_>)->Entity<crate::notes::bar::Flyout>{
        if self.notes_hub.is_none(){
            let handle=self.notes_handle.clone();
            let state=self.notes_state.clone();
            self.notes_hub=Some(cx.new(|c|crate::notes::bar::Flyout::new(0,handle,state,c)));
        }
        self.notes_hub.clone().expect("notes hub")
    }
    pub fn active(&self,key:&str)->bool{self.prefs.active(key,self.login)}
    /// GPUI may use CW_USEDEFAULT for a window initially created hidden.
    /// Set explicit physical bounds once; never reset a user's move on show.
    pub fn place_initial(&self,win:&Window,cx:&mut Ctx<'_>){
        let handle=native(win) as u64;
        let _=self.panel.update(cx,|p,_,_|{
            let Some(m)=p.monitors.primary() else{return;};
            let work=m.work_rect;
            let width=(m.to_physical(1010.).round() as i32).min(work.width());
            let height=(m.to_physical(704.).round() as i32).min(work.height());
            let (x,y)=work.center();
            p.services.window.set_bounds(handle,rolan_core::geometry::Rect::from_size(x-width/2,y-height/2,width,height));
        });
    }
    pub fn mounted_visible(&mut self,win:&mut Window,cx:&mut Ctx<'_>){
        self.shown=true;
        win.focus(&self.focus,cx);
        cx.notify();
    }

    pub fn show(&mut self,win:&mut Window,cx:&mut Ctx<'_>){
        if self.quit{return;}
        crate::workbench_caption::present(native(win) as u64, false);
        self.mounted_visible(win,cx);
        self.refresh(cx);
    }
    pub fn hide(&mut self,win:&mut Window,cx:&mut Ctx<'_>){
        self.leave_notes("",cx);
        self.end_capture(cx);
        if !self.tray_ready{
            unsafe{ShowWindow(native(win),SW_MINIMIZE);}
            return;
        }
        crate::startup_trace::mark("hide-to-tray");
        unsafe{ShowWindow(native(win),SW_HIDE);}
        self.shown=false;self.form=None;
        if self.prefs.remember_page && self.prefs.last_page!=self.page{
            let mut next=self.prefs.clone();next.last_page=self.page.into();self.save(next,false,cx);
        }
    }
    pub fn feedback(&mut self,msg:impl Into<String>,cx:&mut Ctx<'_>){
        self.status=msg.into();
        if !self.shown{
            let message=self.status.clone();
            let _=self.panel.update(cx,|p,_,_|p.services.tray.notify("PA Work Tools",&message));
        }
        cx.notify();
    }
    pub fn reconfigure(&mut self,win:&mut Window,cx:&mut Ctx<'_>){
        self.pending_refresh=false;
        let enabled=self.active("launcher");
        self.contrast=crate::workbench_caption::high_contrast();
        let requested=self.prefs.glass && !self.contrast && transparency_allowed();
        let handle=native(win) as u64;
        let summon=self.prefs.keys.get("launcher").and_then(|s|shortcuts::parse(s).ok());
        let registered=self.desk.locked().bound.values().find(|(_,action)|action=="launcher").map(|(key,_)|key.display());
        let availability=rolan_platform::tray::Availability {
            launcher:enabled,remote:self.active("remote"),power:self.active("power"),wheel:self.active("wheel"),controller:self.prefs.floating
        };
        self.glass=self.panel.update(cx,|p,_,cx|{
            p.services.tray.set_availability(availability);p.jobs.bound_summon=registered;
            let material=if requested && p.services.capabilities.os.supports_documented_backdrop(){BackdropMaterial::Acrylic}else{BackdropMaterial::SolidTranslucent};
            let result=p.services.backdrop.apply_material(handle,material);
            let actual=result.applied==BackdropMaterial::Acrylic;
            p.jobs.glass=actual;
            if let Some(h)=p.native_window{
                p.services.backdrop.apply_material(h,if actual{material}else{BackdropMaterial::SolidTranslucent});
                p.services.backdrop.apply_rounded_corners(h,true);
                p.services.backdrop.set_tool_window(h,true);
                p.services.backdrop.set_exclude_from_capture(h,p.store.settings().general.exclude_from_capture);
            }
            if enabled!=p.jobs.enabled {
                p.jobs.enabled=enabled;
                p.register_hotkeys();
                if !enabled {p.hide_panel();}else {p.jobs.verifier_status();if p.store.settings().search.search_installed_apps{p.jobs.scan(false);}}
            }
            if let Some(flag)=&p.favicon_switch{flag.store(enabled&&p.store.settings().general.fetch_favicons,Ordering::Relaxed);}
            if let Some(key)=summon{p.update_settings(|s|s.summon.hotkey=key);}
            cx.notify();actual
        }).unwrap_or(false);
        if !self.active("remote"){self.vault=Snapshot::default();self.remote_page=RemotePage::Saved;}
        if !enabled{self.selected.clear();}
        self.refresh(cx);cx.notify();
    }
    pub fn refresh_status(&mut self,cx:&mut Ctx<'_>){if matches!(self.page,"power"|"wheel"){self.refresh(cx);}}
    fn refresh(&mut self,cx:&mut Ctx<'_>){
        if self.quit || !self.shown{return;}
        let page=self.page;
        let desk=self.desk.clone();
        let rev=self.rev;
        let remote=page=="remote" && self.active("remote");
        self.refresh_epoch=self.refresh_epoch.wrapping_add(1);
        let epoch=self.refresh_epoch;
        cx.spawn(async move |weak,cx|{
            let result=cx.background_executor().spawn(async move{
                let mon=desk.monitor(page)?;
                let profiles=if remote{Some(desk.vault()?)}else{None};
                Ok::<_,anyhow::Error>((mon,profiles,login_enabled()))
            }).await;
            let _=weak.update(cx,|this,cx|{
                if this.quit || this.page!=page || this.rev!=rev || this.refresh_epoch!=epoch{return;}
                match result {
                    Ok((mon,p,registered))=>{this.monitor=mon;this.os_login=registered;if let Some(p)=p{this.vault=p;}},
                    Err(e)=>this.status=e.to_string()
                }
                cx.notify();
            });
        }).detach();
    }
    fn run<F>(&mut self,cx:&mut Ctx<'_>,task:F) where F:FnOnce(&Desk)->Result<String>+Send+'static{
        if self.quit{return;}
        if self.busy{self.feedback("上一操作尚未完成，请稍后重试",cx);return;}
        self.busy=true;
        let desk=self.desk.clone();
        cx.spawn(async move |weak,cx|{
            let (result,prefs,rev,login,registered)=cx.background_executor().spawn(async move{
                let out=task(&desk);
                let rt=desk.locked();
                (out,rt.prefs.clone(),rt.revision,rt.login_only,login_enabled())
            }).await;
            let _=weak.update(cx,|this,cx|{
                this.busy=false;
                if this.rev!=rev || this.login!=login{
                    this.prefs=prefs;this.rev=rev;this.login=login;this.os_login=registered;
                    this.alpha=this.prefs.controller.floating_opacity_percent;
                    this.pending_refresh=true;wake();
                }
                match result {
                    Ok(msg)=>{this.form=None;if !msg.is_empty(){this.status=msg;}}
                    Err(e)=>this.feedback(format!("未完成 · {e}"),cx)
                }
                if let Some(pos)=this.dirty_position.take(){this.moved(pos,cx);}
                this.refresh(cx);cx.notify();
            });
        }).detach();
        cx.notify();
    }
    pub fn moved(&mut self,pos:(i32,i32),cx:&mut Ctx<'_>){
        if self.busy{self.dirty_position=Some(pos);return;}
        let mut next=self.prefs.clone();next.controller.position=Some(pos);self.save(next,false,cx);
    }
    fn save(&mut self,next:Settings,sync_login:bool,cx:&mut Ctx<'_>){
        let rev=self.rev;
        self.run(cx,move|d|{d.save(next,rev,sync_login)?;Ok("已保存".into())});
    }
    fn edit(&mut self,cx:&mut Ctx<'_>,change:impl FnOnce(&mut Settings)){
        let mut next=self.prefs.clone();
        change(&mut next);
        let sync_login=next.login()!=self.prefs.login()||next.modules!=self.prefs.modules;
        self.save(next,sync_login,cx);
    }
    fn set_tray_left_click(&mut self, choice:TrayLeftClick, cx:&mut Ctx<'_>){
        if self.prefs.tray_left_click==choice{return;}
        let revision=self.rev;
        self.run(cx,move|desk|{desk.set_tray_left_click(choice,revision)?;Ok("已保存托盘左键动作".into())});
    }
    fn wheel(&mut self,key:&'static str,data:Value,cx:&mut Ctx<'_>){
        self.run(cx,move|d|{d.wheel_op(key,data)?;Ok("已提交设备操作，等待状态回报".into())});
    }
    fn summon(&mut self,cx:&mut Ctx<'_>,action:impl FnOnce(&mut RolanApp,&mut Window,&mut Context<RolanApp>)){
        if !self.active("launcher"){self.feedback("请先启用启动台或结束仅登录模式",cx);return;}
        let _=self.panel.update(cx,|p,w,cx|{
            if !p.session.is_visible(){p.show_panel(None);}
            if p.session.is_visible(){p.focus_panel(w,cx);if !p.restricted(){action(p,w,cx);}cx.notify();}
        });
    }

    fn show_quick_launcher(&mut self,cx:&mut Ctx<'_>){
        let _=self.panel.update(cx,|p,w,cx|p.open_quick_launcher(w,cx));
    }

    pub fn controller_click(&mut self, target:crate::floating::LeftClick, win:&mut Window,cx:&mut Ctx<'_>){
        use crate::floating::LeftClick;
        if self.quit {return;}
        match target {
            LeftClick::Workbench=>self.show(win,cx),
            LeftClick::Remote=>self.command("remote",win,cx),
            LeftClick::QuickLauncher=>{
                if !self.active("launcher"){
                    self.feedback("启动台未启用，请在工作台设置中启用",cx);
                    return;
                }
                self.show_quick_launcher(cx);
            }
        }
    }

    pub fn global_hotkey(&mut self,key:&str,win:&mut Window,cx:&mut Ctx<'_>){
        if self.quit{return;}
        if key=="launcher" {
            let _=self.panel.update(cx,|p,w,cx|p.toggle_from_hotkey(w,cx));
        } else {
            self.command(key,win,cx);
        }
    }

    pub fn command(&mut self,key:&str,win:&mut Window,cx:&mut Ctx<'_>){
        if self.quit{return;}
        self.end_capture(cx);
        match key {
            "launcher"=>{
                if !self.active("launcher"){self.show(win,cx);self.feedback("启动台当前停用，请检查模块设置",cx);return;}
                let _=self.panel.update(cx,|p,w,cx|{p.toggle_panel(None);if p.session.is_visible(){p.focus_panel(w,cx);}cx.notify();});
            }
            "choose-summon"=>{
                self.form=None;self.selected.clear();
                self.leave_notes("settings",cx);self.page="settings";self.show(win,cx);
                self.edit_launcher_hotkey(win,cx);
            }
            "settings"|"remote"|"home"|"wheel"|"power"|"notes"|"workbench-launcher"=>{
                if key!="home"{
                    self.form=None;self.selected.clear();self.status.clear();self.remote_page=RemotePage::Saved;
                    self.alpha=self.prefs.controller.floating_opacity_percent;
                }
                if key!="home"{self.leave_notes(key,cx);}
                if key=="workbench-launcher"{self.page="launcher";}
                else if key!="home"{self.page=PAGES.iter().find(|v|v.0==key).unwrap().0;}
                self.show(win,cx);
            }
            "power-toggle"=>self.run(cx,|d|{d.toggle_power()?;Ok("保活状态已更新".into())}),
            "wheel-fix"=>self.wheel("fix",Value::Null,cx),
            "wheel-pause"=>self.wheel("pause",Value::Null,cx),
            "controller"=>if self.active("remote"){self.edit(cx,|p|p.floating=!p.floating);}else{self.page="remote";self.show(win,cx);},
            _ if key.starts_with("slot:")||matches!(key,"host"|"previous"|"next")||key.contains(':')=>{
                if !self.active("remote"){self.feedback("请先启用远程会话",cx);return;}
                let key=key.to_owned();
                if key=="host"{
                    self.shown=!self.tray_ready;unsafe{ShowWindow(native(win),if self.tray_ready{SW_HIDE}else{SW_MINIMIZE});}
                    let _=self.panel.update(cx,|p,_,_|{if p.session.is_visible(){p.session.note_launch();p.hide_panel();}});
                }
                self.run(cx,move|d|{d.remote(&key)?;Ok(String::new())});
            }
            _=>self.feedback("未知操作",cx)
        }
    }
    pub fn tray(&mut self,command:TrayCommand,win:&mut Window,cx:&mut Ctx<'_>){
        if self.quit {
            if command==TrayCommand::Quit{self.restart.store(false,Ordering::Release);}
            return;
        }
        let action=match command{
            TrayCommand::Presence(ready)=>{
                self.tray_ready=ready;
                if !ready{
                    self.show(win,cx);
                    self.feedback("Windows 未接受托盘图标，关闭主窗将退出",cx);
                }
                return;
            }
            TrayCommand::LeftClick=>match self.prefs.tray_left_click{
                TrayLeftClick::Workbench=>"home",
                TrayLeftClick::QuickLauncher=>{
                    if self.active("launcher"){
                        self.show_quick_launcher(cx);
                    }else{
                        self.command("home",win,cx);
                        self.feedback("Rolan 启动台当前不可用，已显示工作台",cx);
                    }
                    return;
                }
            },
            TrayCommand::Toggle=>"launcher",TrayCommand::Workbench=>"home",TrayCommand::Controller=>"controller",
            TrayCommand::Host=>"host",TrayCommand::Power=>"power-toggle",TrayCommand::Wheel=>"wheel",TrayCommand::OpenSettings=>"settings",
            // These two entries are consumed by the independent notes controller.
            TrayCommand::Notes | TrayCommand::HideNotes => return,
            TrayCommand::Refresh=>{self.pending_refresh=true;self.display_changed=true;return;}
            TrayCommand::OpenDataFolder=>{let _=self.panel.update(cx,|p,_,_|p.open_data_folder());return;}
            TrayCommand::Restart|TrayCommand::Quit=>{
                self.quit=true;
                self.end_capture(cx);
                self.refresh_epoch=self.refresh_epoch.wrapping_add(1);
                self.restart.store(command==TrayCommand::Restart,Ordering::Release);
                wake();
                return;
            }
        };
        self.command(action,win,cx);
    }
    fn edit_launcher_hotkey(&mut self,win:&mut Window,cx:&mut Ctx<'_>){
        let current=self.prefs.keys.get("launcher").cloned().unwrap_or_default();
        let form=Form::new("显示／隐藏启动台热键",Editor::Hotkey("launcher".into()))
            .field(cx,"如 Ctrl+Alt+Space",current);
        self.present(form,win,cx);
    }

    pub fn ready_to_exit(&self)->bool{self.quit && !self.busy}
    pub fn check_page(&self)->&'static str{self.page}
    pub fn check_capture_begin(&mut self, win:&mut Window,cx:&mut Ctx<'_>){
        self.page="settings";
        let form=Form::new("Synthetic shortcut",Editor::Hotkey("home".into())).field(cx,"Shortcut","Ctrl+Alt+Shift+F10");
        self.present(form,win,cx);
    }
    pub fn check_capture_record(&mut self, win:&mut Window,cx:&mut Ctx<'_>)->bool{
        self.begin_capture(win,cx);
        self.recording && self.capture_focus.is_focused(win)
    }
    pub fn check_capture_value(&self,cx:&App)->bool{
        self.check_recorded_shortcut(cx,"Ctrl+Alt+Shift+F10")
    }
    pub(crate) fn check_recorded_shortcut(&self,cx:&App,expected:&str)->bool{
        self.recording && !self.capture_waiting && self.form.as_ref().is_some_and(|form|form.text(0,cx)==expected)
    }
    pub(crate) fn check_commit_hotkey(&mut self,win:&mut Window,cx:&mut Ctx<'_>)->Result<()>{
        ensure!(self.form.as_ref().is_some_and(|f|matches!(&f.mode,Editor::Hotkey(id) if id=="launcher")),
            "qualification requires the real launcher hotkey editor");
        self.confirm(win,cx)
    }
    pub(crate) fn check_shortcut_save_rejected(&self)->bool{
        !self.busy && self.status.starts_with("未完成") && self.status.contains("占用")
    }
    pub fn check_capture_cancelled(&self)->bool{!self.recording && self.form.is_none()}

    pub fn bind_capture_lifecycle(&self,win:&mut Window,cx:&mut Ctx<'_>){
        cx.on_blur(&self.capture_focus,win,|h,_,cx|h.end_capture(cx)).detach();
        cx.observe_window_activation(win,|h,w,cx|{
            if !w.is_window_active(){h.end_capture(cx);}
        }).detach();
    }

    fn begin_capture(&mut self,win:&mut Window,cx:&mut Ctx<'_>){
        if self.busy || self.recording || !self.form.as_ref().is_some_and(|f|matches!(f.mode,Editor::Hotkey(_))){return;}
        if let Err(e)=self.desk.begin_capture(){self.feedback(e.to_string(),cx);return;}
        if let Err(e)=self.panel.update(cx,|p,_,_|p.pause_shortcuts()).and_then(|r|r){
            let _=self.desk.end_capture();
            self.feedback(format!("未开始录制：{e}"),cx);return;
        }
        self.recording=true;self.capture_waiting=true;
        crate::workbench_caption::shortcut_capture(true);
        self.status.clear();
        win.focus(&self.capture_focus,cx);cx.notify();
    }

    pub fn end_capture(&mut self,cx:&mut Ctx<'_>){
        if !std::mem::take(&mut self.recording){return;}
        self.capture_waiting=false;
        crate::workbench_caption::shortcut_capture(false);
        let restored=self.desk.end_capture();
        let _=self.panel.update(cx,|p,_,cx|{p.resume_shortcuts();cx.notify();});
        if let Err(e)=restored{self.feedback(e.to_string(),cx);}
        cx.notify();
    }

    fn capture_key(&mut self,event:&gpui::KeyDownEvent,win:&mut Window,cx:&mut Ctx<'_>){
        if !self.recording || !self.capture_focus.is_focused(win){return;}
        cx.stop_propagation();win.prevent_default();
        if event.keystroke.key=="escape"{
            self.end_capture(cx);self.form=None;win.focus(&self.focus,cx);cx.notify();return;
        }
        if !self.capture_waiting || event.is_held{return;}
        let mods=&event.keystroke.modifiers;
        let Some(hk)=rolan_ui::editor::hotkey_from_keystroke(event.keystroke.key.as_str(),mods.control,mods.alt,mods.shift,mods.platform) else{return;};
        let value=hk.display();
        if let Err(e)=shortcuts::parse(&value){self.feedback(e.to_string(),cx);return;}
        if let Some(field)=self.form.as_ref().and_then(|f|f.fields.first()).map(|(_,field)|field.clone()){
            field.update(cx,|field,cx|{field.input=rolan_core::textinput::SearchInput::new(value);cx.notify();});
        }
        self.capture_waiting=false;
        self.feedback("已录入，点确定试注册。Esc 取消，原绑定不变。",cx);
    }
    fn present(&mut self,f:Form,win:&mut Window,cx:&mut Ctx<'_>){
        if self.busy{return;}
        self.end_capture(cx);
        if let Some((_,v))=f.fields.first(){let focus=v.clone();focus.update(cx,|v,cx|v.focus(win,cx));}
        self.status.clear();self.form=Some(f);cx.notify();
    }
    fn confirm(&mut self,win:&mut Window,cx:&mut Ctx<'_>)->Result<()>{
        if self.busy{return Ok(());}
        self.end_capture(cx);
        let form=self.form.as_ref().context("未打开表单")?;
        match form.mode.clone(){
            Editor::Hotkey(id)=>{
                let value=form.text(0,cx);
                if !value.is_empty(){
                    let hk=shortcuts::parse(&value)?;
                    let p=self.panel.read(cx)?;
                    ensure!(!p.store.item_hotkeys().iter().any(|(_,k)|*k==hk) && p.store.settings().summon.search_hotkey!=Some(hk),"该组合已绑定启动台项目或搜索");
                }
                self.edit(cx,|s|{if value.is_empty(){s.keys.remove(&id);}else{s.keys.insert(id,value);}});
            }
            Editor::Catalog(edit)=>self.confirm_catalog(edit,win,cx)?,
            Editor::Profile(old)=>{
                let desktop_size = |field, label: &str| -> Result<Option<u16>> {
                    let text=form.text(field,cx);
                    if text.is_empty() { Ok(None) }
                    else { Ok(Some(text.parse().with_context(|| format!("{label}应在 200–8192 之间"))?)) }
                };
                let authentication=[
                    (5,Authentication::Prompt),(6,Authentication::RestrictedAdmin),(7,Authentication::RemoteGuard)
                ].into_iter().filter_map(|(i,kind)|form.checked(i).then_some(kind)).collect::<Vec<_>>();
                ensure!(authentication.len() <= 1,"只能选一种认证方式");
                let previously_blocked=old.as_ref().is_some_and(|p|p.options.review_required);
                ensure!(!previously_blocked || form.checked(8),"请先确认按当前显示的选项保存，不沿用未受支持的旧参数");
                let profile=Profile{connection_id:old.as_ref().map_or_else(uuid::Uuid::new_v4,|p|p.connection_id),name:form.text(0,cx),host:form.text(1,cx),port:form.text(2,cx).parse().context("端口须为 1–65535")?,
                    username:form.text(3,cx),binding:None,fullscreen:form.checked(0),multimon:form.checked(1),admin:form.checked(2),
                    options:Options{span:form.checked(3),public:form.checked(4),width:desktop_size(4,"宽度")?,height:desktop_size(5,"高度")?,
                        authentication:authentication.first().copied().unwrap_or_default(),review_required:false}};
                let selected=form.picker.choice()?;
                let confirmed=form.picker.confirmed;
                self.run(cx,move|d|{
                    d.change_vault(|v|v.edit_selected(old.as_ref(),profile,selected.as_ref(),confirmed))?;
                    Ok("连接已保存到本机 Vault".into())
                });
            }
            Editor::RemoveProfile(old)=>{
                self.run(cx,move|d|{d.change_vault(|v|v.remove(&old))?;Ok("已移除连接及其 Vault 绑定；不会中断已打开的会话".into())});
            }
            Editor::ImportProfiles(vault)=>{
                let with_passwords=form.flags.first().is_some_and(|(_,checked)|*checked);
                self.run(cx,move|d|{
                    let (added,skipped,passwords)=d.change_vault(|v|v.merge(vault,with_passwords))?;
                    Ok(format!("Vault 已合并：新增 {added} 条，跳过 {skipped} 条同名连接，写入 {passwords} 个加密凭据"))
                });
            }
            Editor::ExportProfiles=>{
                self.run(cx,move|d|{
                    let Some(path)=rfd::FileDialog::new().add_filter("DPAPI 加密连接",&["dpapi"])
                        .set_file_name("mstsc-connections.dpapi").save_file()else{return Ok("已取消导出".into());};
                    d.export_vault(&path)?;Ok("已导出同一 Windows 用户可解密的连接资料；无密码".into())
                });
            }
            Editor::BindCredential(profile)=>{
                let owner=native(win) as usize;
                self.run(cx,move|d|{
                    let Some(protected)=crate::remote::native::prompt_password(owner,&profile)? else{return Ok("已取消，原有凭据未更改".into());};
                    d.change_vault(|v|v.bind(&profile,Some(protected)))?;
                    Ok("凭据已绑定，仅在你点选使用 Vault 连接时提交给 Windows".into())
                });
            }
            Editor::UnbindCredential(profile)=>{
                self.run(cx,move|d|{
                    d.change_vault(|v|v.bind(&profile,None))?;
                    Ok("已解绑 Vault 凭据；未删除 Windows 中的既有凭据".into())
                });
            }
            Editor::Power=>{
                let periods=form.text(0,cx).split([',','，',';','；']).map(str::trim).filter(|s|!s.is_empty()).map(str::to_owned).collect();
                let plan=crate::power::Plan{periods,display:form.checked(0)};plan.validate()?;
                self.edit(cx,|s|s.plan=plan);
            }
            Editor::Defaults=>self.edit(cx,|s|s.keys=Settings::default().keys),
            Editor::Previous=>{let rev=self.rev;self.run(cx,move|d|{d.restore(rev)?;Ok("已还原上一份工作台设置".into())});}
            Editor::Migration(preview)=>{
                let mut s=self.prefs.clone();
                match preview{
                    migration::Preview::Controller(opts,enabled)=>{s.controller=opts;s.floating=enabled;}
                    migration::Preview::Workbench(mut old)=>{
                        // Importing a settings file is not authorisation to register
                        // new login entries or start a receiver/power workflow.
                        old.modules=s.modules;old.library=Default::default();s=old;
                    }
                }
                self.save(s,false,cx);
            }
            Editor::Tune=>{
                let mut data=json!({});
                for (i,(key,_)) in PARAMETERS.iter().enumerate(){
                    let text=form.text(i,cx);
                    data[*key]=if i<2 {Value::String(text)}else{json!(text.parse::<u64>().context("请输入毫秒数")?)};
                }
                for (i,(key,_)) in SWITCHES.iter().enumerate(){data[*key]=json!(form.checked(i));}
                self.wheel("save",data,cx);
            }
            mode @ (Editor::Url|Editor::Group(_)|Editor::Accent)=>{
                let value=form.text(0,cx);
                let is_group=matches!(mode,Editor::Group(_));
                if is_group{ensure!(crate::launcher::clean(&value,40),"请输入 1–40 字的名称");}
                self.panel.update(cx,|p,_,cx|->Result<()>{
                    ensure!(!p.restricted(),"请先解锁启动台");
                    ensure!(!p.store.settings().general.layout_locked||matches!(mode,Editor::Accent),"请先解除布局锁");
                    match mode{
                        Editor::Url=>{
                            let uri=url::Url::parse(&value)?;
                            ensure!(matches!(uri.scheme(),"http"|"https")&&uri.host().is_some()&&uri.username().is_empty()&&uri.password().is_none()&&p.intake_text(&value),"仅支持无内嵌账号的 HTTP(S) 网址");
                        }
                        Editor::Group(id)=>{
                            ensure!(!p.store.groups().iter().any(|g|g.name==value && Some(&g.id)!=id.as_ref()),"分组重名");
                            if let Some(id)=id{p.store.rename_group(&id,value);}else{p.store.add_group(value);}
                        }
                        Editor::Accent=>{
                            let color=value.trim_start_matches('#');
                            ensure!(value.is_empty() || (color.len()==6&&u32::from_str_radix(color,16).is_ok()),"请输入十六进制颜色，例如 #345CE1");
                            p.update_settings(|s|s.appearance.accent_override=(!value.is_empty()).then_some(value));
                        }
                        _=>unreachable!()
                    }
                    p.save_if_changed(false);cx.notify();Ok(())
                })??;
                self.form=None;win.focus(&self.focus,cx);cx.notify();
            }
        }
        Ok(())
    }
    fn profile_form(&mut self,old:Option<Profile>,win:&mut Window,cx:&mut Ctx<'_>){
        let p=old.clone().unwrap_or_else(|| Profile{connection_id:uuid::Uuid::new_v4(),name:String::new(),host:String::new(),port:3389,username:String::new(),
            binding:None,fullscreen:false,multimon:false,admin:false,options:Options::default()});
        let picker=Picker::new(&p,&self.vault);
        let mut f=Form::new(if old.is_some(){"编辑远程连接"}else{"新增远程连接"},Editor::Profile(old))
            .field(cx,"连接名（留空用主机）",p.name).field(cx,"主机或 IP",p.host).field(cx,"端口",p.port.to_string()).field(cx,"登录用户名（可选）",p.username)
            .field(cx,"桌面宽度（可选）",p.options.width.map(|n|n.to_string()).unwrap_or_default())
            .field(cx,"桌面高度（可选）",p.options.height.map(|n|n.to_string()).unwrap_or_default())
            .flag("全屏",p.fullscreen).flag("多屏 /multimon",p.multimon).flag("管理会话 /admin",p.admin)
            .flag("跨屏 /span",p.options.span).flag("公共会话 /public",p.options.public)
            .flag("每次询问 /prompt",p.options.authentication==Authentication::Prompt)
            .flag("受限管理员 /restrictedAdmin",p.options.authentication==Authentication::RestrictedAdmin)
            .flag("远程凭据保护 /remoteGuard",p.options.authentication==Authentication::RemoteGuard);
        f.picker=picker;
        if p.options.review_required {
            f=f.flag("已核对，仅使用上方明确选项；不沿用未识别的旧参数",false);
        }
        self.present(f,win,cx);
    }
    fn import(&mut self,what:&'static str,cx:&mut Ctx<'_>){
        if self.busy{return;}
        let source=self.sources.clone();
        self.busy=true;
        cx.spawn(async move |weak,cx|{
            let preview=cx.background_executor().spawn(async move{ (|| -> Result<Option<(Option<(String,Editor)>,Option<rolan_core::model::Database>)>>{
                let form=match what{
                    "pa"|"mstsc"=>{
                        let path=if what=="pa"{source.pa}else{source.mstsc}.context("没有找到旧配置")?;
                        let preview=migration::preview(&path,what=="mstsc")?;
                        let title=match &preview{
                            migration::Preview::Workbench(s)=>format!("PA v1 · 导入 {} 个快捷键及外观、时段和浮窗设置？不改变当前模块启用与自启状态。",s.keys.len()),
                            migration::Preview::Controller(s,enabled)=>format!("MSTSC · 浮窗 {} · 不透明度 {}% · 常显 {}。不读取凭据。",yn(*enabled),s.floating_opacity_percent,yn(s.always_show_tabs))
                        };
                        (title,Editor::Migration(preview))
                    }
                    "library"|"library-file"=>{
                        let path=if what=="library"{source.pa}else{rfd::FileDialog::new().add_filter("JSON",&["json"]).pick_file()};
                        return path.map(|p|migration::launcher(&p).map(|db|(None,Some(db)))).transpose();
                    }
                    _=>{
                        let Some(path)=(if what=="vault"{source.vault}else{rfd::FileDialog::new().add_filter("Windows 同账户加密连接",&["dat","dpapi"]).pick_file()})else{return Ok(None);};
                        let vault=Vault::load(&path)?;
                        let summary=vault.snapshot();
                        (format!("共 {} 条连接；{} 条要核对原选项后才能连接。{} 个凭据可选迁移。默认只导入连接和受支持选项，跳过同名项。勾选迁移密码时，将新增连接引用的共享账号导入独立的自定义 Vault。",
                            summary.profiles.connections.len(),vault.review_count(),summary.bound.len()),Editor::ImportProfiles(vault))
                    }
                };
                Ok(Some((Some(form),None)))
            })()}).await;
            let _=weak.update(cx,|this,cx|{
                this.busy=false;
                if this.quit {return;}
                match preview{
                    Ok(Some((Some((title,mode)),_)))=>{
                        let include=matches!(&mode,Editor::ImportProfiles(v) if !v.snapshot().bound.is_empty());
                        let mut f=Form::new(&title,mode);
                        if include { f=f.flag("同时转入已绑定密码（本机 DPAPI；仅主动选择使用 Vault 连接时交给 Windows）",false); }
                        this.form=Some(f);
                    },
                    Ok(Some((_,Some(db))))=>this.summon(cx,|p,_,cx|{p.preview_import(db,true);cx.notify();}),
                    Ok(_)=>{},Err(e)=>this.status=e.to_string(),
                }
                cx.notify();
            });
        }).detach();
    }
}

fn yn(v:bool)->&'static str{if v{"开"}else{"关"}}
fn tag(v:impl Into<String>)->AnyElement{div().text_sm().text_color(rgb(0x506782)).child(v.into()).into_any_element()}
fn strip()->gpui::Div{div().flex().w_full().items_center().flex_wrap().gap_2()}
fn section(title:&str)->gpui::Div{div().w_full().p_4().flex().flex_col().gap_3().rounded(px(13.)).bg(rgb(0xffffff)).border_1().border_color(rgb(0xe1e8f2)).child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title.to_string()))}
fn button(cx:&Ctx<'_>,id:impl Into<String>,label:impl Into<String>,accent:bool,click:impl Fn(&mut Home,&mut Window,&mut Ctx<'_>)+'static)->AnyElement{
    let bg=if accent{0x235fc9}else{0xeaf0f9};
    let id:String=id.into();
    let label=gpui::SharedString::from(label.into());
    div().id(gpui::SharedString::from(id)).role(gpui::Role::Button).aria_label(label.clone()).px_3().py_2().text_sm().rounded(px(8.)).bg(rgb(bg))
        .text_color(rgb(if accent{0xffffff}else{0x264463})).cursor_pointer().hover(move |b|b.bg(rgb(if accent{0x11459c}else{0xd7e5fa})))
        .child(label).on_click(cx.listener(move |this,_,win,cx|{click(this,win,cx);cx.notify();})).into_any_element()
}
fn setting(cx:&Ctx<'_>,id:&'static str,name:&str,on:bool,set:impl Fn(&mut Settings)+'static)->AnyElement{
    button(cx,id,format!("{} · {}",name,yn(on)),on,move |this,_,cx|this.edit(cx,|p|set(p)))
}
impl Home{
    fn render_form(&self,form:&Form,cx:&Ctx<'_>)->AnyElement{
        let mut d=section(&form.title);
        if matches!(&form.mode,Editor::Hotkey(_)){
            let message=if self.capture_waiting{"按下组合键，Esc 取消"}else if self.recording{"已录入，点确定试注册"}else{"点录制，或在下方手动填写"};
            d=d.child(div().track_focus(&self.capture_focus).child(strip()
                .child(button(cx,"record-key","录制按键",true,|s,w,c|s.begin_capture(w,c)))
                .child(tag(message))))
                .child(tag("只暂停本应用的快捷键。如果系统或其他程序先收走按键，可改一组或手动输入。留空解除。"));
        }
        for (i,(label,field)) in form.fields.iter().enumerate(){
            d=d.child(strip().child(div().w(px(205.)).child(tag(label))).child(div().flex_1().child(field.clone())));
            if i==2 && matches!(&form.mode, Editor::Profile(_)){
                d=d.child(self.picker_view(form,cx));
            }
        }
        if matches!(&form.mode, Editor::Profile(_)) {
            d=d.child(tag("连接名用于列表和会话窗口。默认端口不显示。"));
        }
        let mut flags=strip();
        for (i,(name,on)) in form.flags.iter().enumerate(){
            flags=flags.child(button(cx,format!("flag-{i}"),format!("{} · {}",name,yn(*on)),*on,move|this,_,_|{if let Some(f)=this.form.as_mut(){f.flags[i].1=!f.flags[i].1;}}));
        }
        d.child(flags).child(strip()
            .child(button(cx,"confirm","确定",true,|s,w,c|if let Err(e)=s.confirm(w,c){s.feedback(e.to_string(),c);}))
            .child(button(cx,"cancel","取消",false,|s,w,c|{if !s.busy{s.end_capture(c);s.form=None;w.focus(&s.focus,c);}})))
            .into_any_element()
    }
    fn render_settings(&self,cx:&Ctx<'_>)->Vec<AnyElement>{
        let mut target=strip().child(tag("托盘左键单击"));
        for (index,(id,choice,label)) in [
            ("tray-left-home",TrayLeftClick::Workbench,"显示工作台（默认）"),
            ("tray-left-rolan",TrayLeftClick::QuickLauncher,"显示 Rolan 启动台"),
        ].into_iter().enumerate(){
            let control=button(cx,id,label,self.prefs.tray_left_click==choice,move|s,_,cx|s.set_tray_left_click(choice,cx));
            target=target.child(div().relative().child(control).when_some(self.tray_settings_probe.clone(),|el,probe|{
                el.child(gpui::canvas(|bounds,_,_|bounds.center(),move|_,center,_,_|{
                    let mut points=probe.get();
                    points[index]=Some(center);
                    probe.set(points);
                }).absolute().left_0().top_0().size_full())
            }));
        }
        let tray=section("系统托盘").child(target)
            .child(tag("单击立即显示所选窗口，不会把它关闭。若启动台未启用，则显示工作台。"));
        let launcher_key=self.prefs.keys.get("launcher").map(String::as_str).filter(|key|!key.is_empty());
        let active_key=self.panel.read(cx).ok().and_then(|p|p.jobs.bound_summon.as_deref());
        let launcher_hotkey=section("启动台热键")
            .child(strip()
                .child(button(cx,"key-launcher",launcher_key.unwrap_or("未设置 · 点击配置"),true,
                    |s,w,c|s.edit_launcher_hotkey(w,c)))
                .child(tag(match (launcher_key,active_key) {
                    (Some(_),Some(_))=>"已注册",
                    (Some(_),None) if !self.active("launcher")=>"当前未启用启动台",
                    (Some(_),None)=>"未注册 · 请检查组合键占用",
                    _=>"全局绑定已关闭",
                })))
            .child(tag("按一次显示独立启动台，再按一次隐藏。可录入、手动填写或清空；不打开工作台。"));
        let mut startup=section("模块和登录项")
            .child(tag(format!("当前用户登录项 · {}　 启用模块不等于开机自启。全局只注册一个宿主。",if self.os_login{"已注册"}else{"未注册"})));
        for id in MODULES{
            let m=&self.prefs.modules[id];
            startup=startup.child(strip().child(div().w(px(110.)).child(page_name(id)))
                .child(button(cx,format!("enable-{id}"),format!("启用 · {}",yn(m.enabled)),m.enabled,move|s,_,c|s.edit(c,|p|{let m=p.modules.get_mut(id).unwrap();m.enabled=!m.enabled;if !m.enabled{m.login=false;}})))
                .child(button(cx,format!("login-{id}"),format!("登录自启 · {}",yn(m.login)),m.login,move|s,_,c|s.edit(c,|p|{let m=p.modules.get_mut(id).unwrap();m.login=!m.login;if m.login{m.enabled=true;}}))));
        }
        startup=startup.child(strip()
            .child(setting(cx,"startup","登录时显示主窗",self.prefs.login_visible,|p|p.login_visible=!p.login_visible))
            .child(setting(cx,"page","恢复上次页面",self.prefs.remember_page,|p|p.remember_page=!p.remember_page))
            .child(button(cx,"sync","同步系统登录项",false,|s,_,c|s.save(s.prefs.clone(),true,c))));
        let look=section("外观").child(strip()
            .child(setting(cx,"glass","流动玻璃风格",self.prefs.glass,|p|p.glass=!p.glass))
            .child(tag(if self.glass{"Windows 合成背景 · 非 Apple 原生材质"}else if self.prefs.glass{"已回退扁平 · 系统版本、辅助功能或合成不支持"}else{"扁平 · 无背景模糊"})))
            .child(strip()
                .child(button(cx,"panel-theme","启动台外观",false,|s,_,c|s.summon(c,|p,_,_|{p.screen=Screen::Settings;p.settings_tab=rolan_core::model::SettingsTab::Appearance;})))
                .child(button(cx,"accent","启动台强调色",false,|s,w,c|{let f=Form::new("自选强调色 · 留空跟随系统",Editor::Accent).field(c,"#RRGGBB","");s.present(f,w,c);})));
        let mut keys=section("全局快捷键").child(tag("更改前先试注册；若被占用保留原键。编辑后留空可解除绑定。"));
        for (k,label) in KEYS.iter().map(|(k,label)|(k.to_string(),label.to_string())).chain((1..=9).map(|n|(format!("slot:{n}"),format!("切换会话 {n}")))){
            let value=self.prefs.keys.get(&k).cloned().unwrap_or_default();
            keys=keys.child(strip().child(div().w(px(200.)).child(label.clone()))
                .child(button(cx,format!("key-{k}"),if value.is_empty(){"未绑定".to_string()}else{value.clone()},false,move|s,w,c|{
                    let f=Form::new(&label,Editor::Hotkey(k.clone())).field(c,"如 Ctrl+Alt+Space",&value);
                    s.present(f,w,c);
                })));
        }
        keys=keys.child(strip().child(button(cx,"reset","恢复默认快捷键",false,|s,w,c|s.present(Form::new("恢复默认快捷键？自定义键位将被替换。",Editor::Defaults),w,c)))
            .child(button(cx,"item-keys","启动台单项热键",false,|s,_,c|s.summon(c,|p,_,_|p.overlay=Some(rolan_ui::app::Overlay::HotkeyManager)))));
        let mut migration=section("迁移与还原").child(tag("只读发现旧工具资料。预览确认后写入新目录，不修改旧版配置。"));
        if self.sources.pa.is_some(){migration=migration.child(strip()
            .child(button(cx,"old-pa","预览 PA v1 设置",false,|s,_,c|s.import("pa",c)))
            .child(button(cx,"old-library","预览 PA v1 启动台",false,|s,_,c|s.import("library",c))));}
        if self.sources.mstsc.is_some(){migration=migration.child(button(cx,"old-remote","预览 MSTSC 浮窗设置",false,|s,_,c|s.import("mstsc",c)));}
        if let Some(path)=self.sources.rolan.clone(){migration=migration.child(button(cx,"old-rolan","预览旧 Rolan 分组",false,move|s,_,c|s.summon(c,|p,_,_|p.import_file(path.clone(),true))));}
        migration=migration.child(strip()
            .child(button(cx,"other-library","选择旧 PA 启动台 JSON",false,|s,_,c|s.import("library-file",c)))
            .child(button(cx,"restore","还原工作台设置",false,|s,w,c|s.present(Form::new("恢复上一份设置？如文件受损，先隔离坏文件并禁用后台模块。",Editor::Previous),w,c)))
            .child(button(cx,"data","启动台数据和快照",false,|s,_,c|s.summon(c,|p,_,_|{p.screen=Screen::Settings;p.settings_tab=rolan_core::model::SettingsTab::Data;}))));
        let revision = crate::startup_trace::BUILD_REVISION;
        let short = &revision[..revision.len().min(12)];
        let about=section("关于与诊断").child(tag(format!("PA Work Tools {} · {} · Windows x64 · GPUI / D3D11 · 最低 17763",env!("CARGO_PKG_VERSION"),short)))
            .child(tag(format!("Windows build {} · 登录项 {} · 不自动上传诊断",rolan_platform_windows::capability::os_version().build,yn(self.os_login))))
            .child(strip().child(button(cx,"folder","打开本机数据目录",false,|s,_,_|{
                let path=s.desk.root.clone();std::thread::spawn(move||{let _=std::process::Command::new("explorer.exe").arg(path).spawn();});
            })).child(button(cx,"startup-trace","导出启动拖动诊断",false,|s,_,c|{
                // Snapshot BEFORE the save picker changes the foreground.
                let report=crate::startup_trace::export_text();
                s.run(c,move|_|{
                    let Some(path)=rfd::FileDialog::new()
                        .add_filter("文本诊断", &["txt"]).set_file_name("PA-Work-Tools-启动拖动.txt").save_file()
                    else {return Ok("已取消导出".into());};
                    crate::store::atomic_new(&path,report.as_bytes()).context("无法新建诊断文件，已有文件不会被覆盖")?;
                    Ok("启动拖动诊断已导出。没有标题、连接、配置或凭据；不自动上传。".into())
                });
            })).child(button(cx,"quit","退出工作台",false,|s,w,c|{s.tray(TrayCommand::Quit,w,c);wake();})));
        vec![tray.into_any_element(),launcher_hotkey.into_any_element(),startup.into_any_element(),look.into_any_element(),keys.into_any_element(),migration.into_any_element(),about.into_any_element()]
    }
    fn remote_view(&self,cx:&Ctx<'_>)->Vec<AnyElement>{
        let back=|from|strip().child(button(cx,"rdp-back","‹ 返回",false,move|s,_,_|s.remote_page=from));
        let view=match self.remote_page {
            RemotePage::Saved => {
                let mut list=section("保存的连接").child(strip()
                    .child(button(cx,"new-connection","＋ 新增连接",true,|s,w,c|s.profile_form(None,w,c)))
                    .child(button(cx,"manage-logins","管理保存的账号",false,|s,_,_|s.remote_page=RemotePage::Vault))
                    .child(button(cx,"remote-settings","远程设置",false,|s,_,_|s.remote_page=RemotePage::Settings)));
                if self.vault.profiles.connections.is_empty(){list=list.child(tag("尚无连接。可新增，或在「远程设置 → Vault 管理」导入旧版加密库。"));}
                for (i,p) in self.vault.profiles.connections.iter().enumerate(){
                    let edit=p.clone();let delete=p.clone();let connect=p.clone();let manual=p.clone();
                    let saved=self.vault.bound.contains(&p.connection_id);
                    let account=self.vault.account(p);
                    let usable=!p.options.review_required && account.is_ok();
                    let login=match &account{
                        Ok(Some(a))=>{
                            let book=self.vault.books.iter().find(|b| b.id==a.binding.vault).map_or("Vault",|b|b.name.as_str());
                            format!(" · {book} / {} · {}",a.name,a.username)
                        }
                        Err(e)=>format!(" · {e}"),
                        _ if !p.username.is_empty()=>format!(" · {}",p.username),
                        _=>String::new()
                    };
                    let expected=account.ok().flatten().cloned();
                    let launch_label=if expected.is_some(){"用保存的账号登录"}else if saved{"用旧版绑定登录"}else{"连接"};
                    let details=format!("{}{}{}",p.display_endpoint(),login,
                        if p.options.review_required{" · 待核对旧选项"}else{""});
                    list=list.child(strip().child(div().flex_1().min_w_0().overflow_hidden().child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(p.name.clone())).child(tag(details)))
                        .when(usable,|row|row.child(button(cx,format!("launch-{i}"),launch_label,true,move|s,_,c|{
                            let p=connect.clone();
                            let expected=expected.clone();
                            s.run(c,move|d|{d.connect(&p,saved,expected.as_ref())?;Ok("已交给 Microsoft 远程桌面".into())});
                        })))
                        .when(saved && !p.options.review_required, |row| row.child(button(cx,format!("manual-{i}"),"本次手动登录",false,move|s,_,c|{
                            let p=manual.clone();
                            s.run(c,move|d|{d.connect_manually(&p)?;Ok("已打开 Windows 登录，不使用保存账号".into())});
                        })))
                        .child(button(cx,format!("edit-{i}"),"编辑",false,move|s,w,c|s.profile_form(Some(edit.clone()),w,c)))
                        .child(button(cx,format!("delete-{i}"),"移除",false,move|s,w,c|{
                            let title=format!("移除“{}”及其 Vault 绑定？不会终止当前会话。",delete.session_title());
                            s.present(Form::new(&title,Editor::RemoveProfile(delete.clone())),w,c);
                        })));
                }
                list
            }
            RemotePage::Settings => section("远程设置").child(back(self.remote_page.back()))
                .child(strip()
                    .child(button(cx,"controller-settings","悬浮控制器 ›",false,|s,_,_|s.remote_page=RemotePage::Controller))
                    .child(button(cx,"vault-settings","Vault 管理 ›",false,|s,_,_|s.remote_page=RemotePage::Vault)))
                .child(tag("当前远程桌面和切换入口仅在悬浮控制器中显示。")),
            RemotePage::Controller => {
                let prefs=&self.prefs.controller;
                use crate::floating::LeftClick;
                let mut click=strip().child(tag("左击 RDP 浮球"));
                for (id,label,target) in [
                    ("click-home","显示工作台",LeftClick::Workbench),
                    ("click-quick","打开启动台",LeftClick::QuickLauncher),
                    ("click-remote","远程会话管理",LeftClick::Remote),
                ] {
                    click=click.child(button(cx,id,label,prefs.left_click==target,move|s,_,c|
                        s.edit(c,|p|p.controller.left_click=target)));
                }
                section("悬浮控制器").child(back(self.remote_page.back()))
                    .child(click).child(tag("左击不会影响悬停切换会话、拖动或右键菜单。打开启动台需要启用启动台模块。")).child(strip()
                    .child(setting(cx,"float","显示浮窗",self.prefs.floating,|p|p.floating=!p.floating))
                    .child(setting(cx,"always","常显列表",prefs.always_show_tabs,|p|p.controller.always_show_tabs=!p.controller.always_show_tabs))
                    .child(setting(cx,"remote-keys","远程快捷键",prefs.global_hotkeys,|p|p.controller.global_hotkeys=!p.controller.global_hotkeys)))
                    .child(strip().child(tag("不透明度"))
                        .child(rolan_ui::slider::slider("mstsc-alpha",10,5,self.alpha,cx,|s,n,_|s.alpha=n))
                        .child(button(cx,"alpha","确定",true,|s,_,c|{let n=s.alpha;s.edit(c,|p|p.controller.floating_opacity_percent=n);})))
                    .child(tag(format!("已应用 {}% · 只影响圆球与会话列表，不改变右键菜单。",prefs.floating_opacity_percent)))
            }
            RemotePage::Vault => {
                let mut vault=section("账号与连接 Vault").child(back(self.remote_page.back()))
                    .child(self.catalog_view(cx))
                    .child(tag("由当前 Windows 用户保护。导出只含连接和选项，不含密码。选择用保存的账号登录时，Windows 会更新该目标的当前登录会话凭据；不读取或删除系统现有条目。"))
                    .child(strip()
                        .child(button(cx,"import-profiles","导入加密库",true,|s,_,c|s.import("profiles",c)))
                        .child(button(cx,"export-profiles","导出连接（不含密码）",false,|s,w,c|s.present(Form::new("导出为同一 Windows 用户可解密的 Vault。不会导出密码或覆盖已有文件。",Editor::ExportProfiles),w,c))));
                if self.sources.vault.is_some(){vault=vault.child(button(cx,"import-known","导入本机旧 MSTSC Vault",false,|s,_,c|s.import("vault",c)));}
                for (i,p) in self.vault.profiles.connections.iter().enumerate(){
                    let bind=p.clone();let unbind=p.clone();
                    let is_bound=self.vault.bound.contains(&p.connection_id);
                    let status=match self.vault.account(p) {
                        Ok(Some(a))=>format!("共享 · {} · {}",a.name,a.username),
                        Err(e)=>e.to_string(),
                        _ if is_bound=>"单连接凭据已绑定".to_owned(),
                        _ if p.accepts_password()=>"未绑定".to_owned(),
                        _=>"可在编辑连接时选择保存的账号，或由 Windows 提示登录".to_owned(),
                    };
                    vault=vault.child(strip().child(div().flex_1().child(p.session_title()).child(tag(status)))
                        .when(p.binding.is_none() && p.accepts_password(),|row|row.child(button(cx,format!("vault-bind-{i}"),if is_bound{"重新绑定"}else{"绑定凭据"},false,move|s,w,c|{
                            s.present(Form::new("在 Windows 凭据窗口输入密码。保存后不会在工作台显示。",Editor::BindCredential(bind.clone())),w,c)
                        })))
                        .when(is_bound,|row|row.child(button(cx,format!("vault-unbind-{i}"),"解除绑定",false,move|s,w,c|{
                            s.present(Form::new("解除该连接的 Vault 凭据？系统凭据库不会被清理。",Editor::UnbindCredential(unbind.clone())),w,c)
                        }))));
                }
                vault
            }
        };
        vec![view.into_any_element()]
    }

    fn wheel_view(&self,cx:&Ctx<'_>)->Vec<AnyElement>{
        let w=&self.monitor["wheel"];
        let mut devices=section("HID++ 接收器").child(tag("请在滚轮正常时采集。首次绑定为只读演练，启用写入前核对设备与目标。"))
            .child(strip().child(button(cx,"scan","查找设备",true,|s,_,c|s.wheel("scan",Value::Null,c)))
            .child(button(cx,"recapture","重新采集",false,|s,_,c|s.wheel("recapture",Value::Null,c))));
        if let Some(list)=w["devices"].as_array(){
            let generation=w["generation"].clone();
            for (i,d) in list.iter().enumerate(){
                let generation=generation.clone();
                devices=devices.child(button(cx,format!("device-{i}"),format!("采集   {}",d.as_str().unwrap_or_default()),false,move|s,_,c|
                    s.wheel("capture",json!({"index":i,"generation":generation}),c)));
            }
        }
        let data=w["config"].clone();
        let mut status=section("恢复策略").child(tag(w["message"].as_str().unwrap_or("未绑定。找不到设备时，请确认接收器在线且未由旧程序占用。")));
        if data.is_object(){
            let summary=&w["summary"];
            status=status.child(tag(format!("{} · 当前模式 {} · 恢复 {} 次 · 写入失败 {} 次",
                summary["phase"].as_str().unwrap_or("等待设备"),summary["current"],summary["repairs"],summary["errors"])))
                .child(tag(if data["dry_run"]==true{"只读演练中，不改写鼠标设置"}else{"已允许按配置恢复滚轮"}))
                .child(strip()
                    .child(button(cx,"fix","恢复一次",true,|s,_,c|s.wheel("fix",Value::Null,c)))
                    .child(button(cx,"pause","暂停 / 恢复",false,|s,_,c|s.wheel("pause",Value::Null,c)))
                    .child(button(cx,"tune","参数与写入授权",false,move|s,w,c|{
                        let mut f=Form::new("恢复策略 · 关闭只读演练后可实际写入设备",Editor::Tune);
                        for (k,name) in PARAMETERS{f=f.field(c,name,data[k].as_str().map(str::to_string).unwrap_or_else(||data[k].to_string()));}
                        for (k,name) in SWITCHES{f=f.flag(name,data[k].as_bool().unwrap_or(false));}
                        s.present(f,w,c);
                    })));
        }
        vec![devices.into_any_element(),status.into_any_element()]
    }
    fn power_view(&self,cx:&Ctx<'_>)->Vec<AnyElement>{
        let p=&self.prefs.plan;
        let periods=if p.periods.is_empty(){"全天".to_string()}else{p.periods.join("、")};
        vec![section("本机电源请求").child(tag(self.monitor["power"].as_str().unwrap_or("已暂停")))
            .child(tag(format!("时段 · {}　 屏幕保持开启 · {}",periods,yn(p.display))))
            .child(strip().child(button(cx,"power","暂停 / 恢复",true,|s,w,c|s.command("power-toggle",w,c)))
            .child(button(cx,"plan","编辑时段",false,|s,w,c|{
                let f=Form::new("本机时段 · 逗号分隔，可跨午夜，留空全天",Editor::Power).field(c,"如 09:00-12:00",s.prefs.plan.periods.join(",")).flag("同时保持屏幕开启",s.prefs.plan.display);
                s.present(f,w,c);
            }))).child(tag("只使用 Windows 电源请求，不模拟键盘、鼠标或绕过锁屏策略。")).into_any_element()]
    }
    fn manage(&mut self,cx:&mut Ctx<'_>,task:impl FnOnce(&mut RolanApp)){
        let _=self.panel.update(cx,|p,_,cx|{
            if !p.restricted() && !p.store.settings().general.layout_locked && p.jobs.pending.is_none(){task(p);p.save_if_changed(false);cx.notify();}
        });
        cx.notify();
    }
    fn launcher(&self,cx:&mut Ctx<'_>)->Vec<AnyElement>{
        let Some(p)=self.panel.read(cx).ok().filter(|p|!p.restricted())else{
            return vec![section("启动台已锁定").child(button(cx,"unlock","验证后打开",true,|s,_,c|s.summon(c,|_,_,_|{}))).into_any_element()];
        };
        let selected=p.store.selected_group_id();
        let group=p.store.selected_group();
        let metrics=p.grid_metrics();
        let theme=p.theme;
        let settings=&p.store.settings().general;
        let locked=settings.layout_locked;
        let n=group.map_or(0,|g|g.items.len());
        let mut primary=section("快速启动").child(strip()
            .child(button(cx,"summon",format!("召唤面板   {}",p.jobs.bound_summon.as_deref().unwrap_or("未注册")),true,|s,w,c|s.command("launcher",w,c)))
            .child(button(cx,"rolan-desktop-entry",format!("启动台浮标 · {}",yn(p.store.settings().summon.desktop_entry)),false,|s,_,c|{
                let _=s.panel.update(c,|p,_,cx|{
                    p.update_settings(|s|s.summon.desktop_entry=!s.summon.desktop_entry);
                    cx.notify();
                });
            }))
            .child(button(cx,"preferences","面板设置",false,|s,_,c|s.summon(c,|p,_,_|p.screen=Screen::Settings)))
            .child(button(cx,"layout",if locked{"解除布局锁"}else{"锁定布局"},locked,|s,_,c|{
                let _=s.panel.update(c,|p,_,cx|{if !p.restricted(){p.update_settings(|settings|settings.general.layout_locked=!settings.general.layout_locked);cx.notify();}});
            })));
        if !locked{
            primary=primary.child(strip()
                .child(button(cx,"file","＋ 文件或文件夹",false,|s,_,c|s.summon(c,|p,w,c|p.pick_paths(w,c))))
                .child(button(cx,"url","＋ 网址",false,|s,w,c|{let f=Form::new("添加网址",Editor::Url).field(c,"HTTP(S)","https://");s.present(f,w,c);}))
                .child(button(cx,"apps","选择已安装应用",false,|s,_,c|s.summon(c,|p,_,_|p.open_app_import())))
                .child(button(cx,"new-group","＋ 分组",false,|s,w,c|{let f=Form::new("新建分组",Editor::Group(None)).field(c,"名称","");s.present(f,w,c);})));
        }
        let mut groups=div().id("workbench-launcher-groups").w_full().min_w_0()
            .flex().items_center().gap_1().overflow_x_scroll();
        for g in p.store.groups(){
            let id=g.id.clone();
            let active=selected.as_ref()==Some(&id);
            groups=groups.child(div().id(gpui::SharedString::from(format!("workbench-group-{id}")))
                .flex_none().rounded_full().px_3().py_1().cursor_pointer()
                .when(active,|tab|tab.bg(theme.tab_active_bg()).text_color(theme.tab_active_text()))
                .when(!active,|tab|tab.text_color(theme.tab_inactive_text()))
                .hover(move |tab|tab.bg(theme.cell_hover())).child(g.tab_label())
                .on_click(cx.listener(move|s,_,_,c|{
                    if s.panel.update(c,|p,_,cx|{
                        if p.restricted() || !p.select_group(&id){return false;}
                        p.save_if_changed(false);cx.notify();true
                    }).unwrap_or(false){s.selected.clear();c.notify();}
                })));
        }
        let mut controls=section("分组与项目").child(groups.bg(theme.panel_bg()).rounded(px(8.)));
        if let Some(g)=group.filter(|_|!locked){
            let id=g.id.clone();let name=g.name.clone();let delete=id.clone();let emoji=id.clone();
            let i=p.store.database().group_index(&id).unwrap_or(0);
            let len=p.store.groups().len();
            let mut tools=strip()
                .child(button(cx,"rename","改名",false,move|s,w,c|{let f=Form::new("分组改名",Editor::Group(Some(id.clone()))).field(c,"名称",&name);s.present(f,w,c);}))
                .child(button(cx,"emoji","图标",false,move|s,_,c|s.summon(c,|p,_,_|p.overlay=Some(rolan_ui::app::Overlay::EmojiPicker{group_id:emoji.clone()}))))
                .child(button(cx,"prev-group","← 前移",false,move|s,_,c|s.manage(c,|p|{p.store.move_group(i,i.saturating_sub(1));})))
                .child(button(cx,"next-group","后移 →",false,move|s,_,c|s.manage(c,|p|{p.store.move_group(i,(i+1).min(len-1));})));
            if len>1 {
                tools=tools.child(button(cx,"del-group","删除分组",false,move|s,_,c|{
                    s.summon(c,|p,_,_|{
                        p.jobs.pending=Some(rolan_ui::jobs::Pending::DeleteGroup(delete.clone()));
                    });
                }));
            }
            controls=controls.child(tools);
        }
        // Resolve selection against the current group, in actual launcher
        // order. Stale IDs from the other window cannot move or delete items.
        let chosen:Vec<_>=if self.selected.is_empty(){Vec::new()}else{
            group.into_iter().flat_map(|g|g.items.iter())
                .filter(|item|self.selected.contains(&item.id)).collect()
        };
        if !chosen.is_empty(){
            let mut tools=strip();
            if let [item]=chosen.as_slice(){
                let open=item.id.clone();let edit=item.id.clone();let pin=item.id.clone();
                let reason=if item.is_broken(){" · 失效"}else if item.needs_review{" · 待确认"}else{""};
                tools=tools.child(tag(format!("{} · {}{}",item.name,item.kind.display_name(),reason)))
                    .child(button(cx,"grid-open","打开",true,move|s,_,c|s.open_grid_item(&open,c)));
                if !locked{
                    tools=tools
                        .child(button(cx,"grid-edit","编辑",false,move|s,_,c|s.summon(c,|p,_,_|p.open_item_editor(&edit))))
                        .child(button(cx,"grid-pin",if item.pinned{"取消置顶"}else{"置顶到组首"},false,move|s,_,c|s.manage(c,|p|{
                            let Some(g)=p.store.selected_group_id()else{return;};
                            let Some(from)=p.store.selected_group().and_then(|g|g.items.iter().position(|i|i.id==pin))else{return;};
                            p.store.update_item(&pin,|it|it.pinned=!it.pinned);
                            if let Some(group)=p.store.selected_group(){
                                let target=if group.items[from].pinned{0}else{
                                    group.items.iter().rposition(|it|it.pinned).map_or(0,|i|i+1)
                                };
                                p.store.move_item_within_group(&g,from,target);
                            }
                        })));
                }
            }else{
                tools=tools.child(tag(format!("已选 {} 项",chosen.len())));
            }
            tools=tools.child(button(cx,"grid-clear","取消选择",false,|s,_,_|s.selected.clear()));
            if !locked{
                let ids:Vec<Id>=chosen.iter().map(|i|i.id.clone()).collect();
                let remove=ids.clone();
                let source=selected.clone();
                tools=tools.child(button(cx,"grid-remove","移除所选",false,move|s,_,c|{
                    s.summon(c,|p,_,_|{
                        if p.jobs.pending.is_none() && !p.store.settings().general.layout_locked
                            && p.store.selected_group_id()==source {
                            p.jobs.pending=Some(rolan_ui::jobs::Pending::Remove(remove.clone()));
                        }
                    });
                    s.selected.clear();
                }));
                if p.store.groups().len()>1{
                    let mut move_to=div().id("workbench-grid-destinations").w_full().min_w_0()
                        .flex().items_center().gap_2().overflow_x_scroll();
                    for dest in p.store.groups().iter().filter(|g|Some(&g.id)!=selected.as_ref()){
                        let id=dest.id.clone();let ids=ids.clone();let source=selected.clone();
                        move_to=move_to.child(div().flex_none().child(button(cx,format!("grid-move-{id}"),format!("移到 {}",dest.tab_label()),false,move|s,_,c|{
                            s.manage(c,|p|{
                                if p.store.selected_group_id()==source{p.store.move_items_to_group(&ids,&id);}
                            });
                            s.selected.clear();
                        })));
                    }
                    controls=controls.child(move_to);
                }
            }
            controls=controls.child(tools);
        }else if n>0{
            controls=controls.child(tag("单击选择，Ctrl 多选，双击打开。布局和独立启动台同步。"));
        }
        if n==0 {controls=controls.child(tag("还没有项目。召唤面板后可直接拖入文件、目录或快捷方式。"));}
        if n>200||p.store.database().over_soft_limit(){controls=controls.child(tag("建议每组不超过 200、全部不超过 1,000 项；可继续添加。"));}
        let mut actions=strip();
        for (index,&action) in SystemAction::ALL.iter().enumerate(){
            if p.services.system_actions.is_supported(action){
                actions=actions.child(button(cx,format!("sys-{index}"),format!("＋ {}",action.display_name()),false,move|s,_,c|s.manage(c,|p|{
                    if let Some(group)=p.store.selected_group_id(){p.store.add_system_action_items(&group,&[action]);}
                })));
            }
        }
        let mut body=vec![primary.into_any_element(),controls.into_any_element()];
        if let Some(group_id)=selected.filter(|_|n>0){
            if let Ok(model)=self.panel.entity(cx){
                // One virtual row contains the same indexed slots as the
                // panel; a narrow workbench scrolls, it never reflows them.
                let row_count=metrics.rows(n);
                let row_height=metrics.cell_height+metrics.gap_y;
                let row_width=2.*metrics.padding_x+(metrics.columns-1) as f32*metrics.stride_x()+metrics.cell_width;
                let viewport_height=metrics.content_height(n.min(metrics.columns.saturating_mul(4)));
                let list_id=gpui::SharedString::from(format!("workbench-launcher-grid-{group_id}"));
                body.push(uniform_list(list_id,row_count,cx.processor(move|s,rows:std::ops::Range<usize>,_,cx|{
                    let start=rows.start.saturating_mul(metrics.columns).min(n);
                    let end=rows.end.saturating_mul(metrics.columns).min(n);
                    let cells=model.update(cx,|p,_|{
                        if p.store.selected_group().is_some_and(|g|g.id==group_id && g.items.len()==n){
                            p.group_cells_range(start..end)
                        }else{Vec::new()}
                    });
                    let probe=s.grid_probe.clone();
                    let mut cells=cells.into_iter().enumerate().peekable();
                    rows.map(|row|{
                        let mut line=div().id(("workbench-grid-row",row)).relative()
                            .w(px(row_width)).h(px(row_height));
                        let row_end=(row+1).saturating_mul(metrics.columns).min(n);
                        while cells.peek().is_some_and(|(local,_)|start+*local<row_end){
                            let (local,cell)=cells.next().expect("non-empty cell iterator");
                            let index=start+local;
                            let id=cell.item_id.clone();
                            let group=group_id.clone();
                            let selected=s.selected.contains(&id);
                            let style=rolan_ui::app::CellStyleFlags{
                                hovered:false,selected,focused:false,broken:cell.broken,
                                reorder_mode:false,dragging:false,
                            };
                            let (x,y)=metrics.cell_origin(index);
                            let mark=probe.as_ref().and_then(|probe|{
                                [0,1,metrics.columns.max(2)].into_iter().position(|i|i==index)
                                    .map(|slot|(probe.clone(),slot))
                            });
                            line=line.child(rolan_ui::render::launcher_tile(&cell,theme,metrics,style)
                                .id(gpui::SharedString::from(format!("workbench-grid-tile-{id}")))
                                .absolute().left(px(x)).top(px(y-metrics.padding_y-row as f32*row_height))
                                .when(!selected,|tile|tile.hover(move|st|st.bg(theme.cell_hover())))
                                .when_some(mark,|tile,(probe,slot)|{
                                    let painted_id=id.clone();
                                    tile.child(gpui::canvas(|_,_,_|{},move|bounds,_,_,_|{
                                        probe.borrow_mut()[slot]=Some((painted_id.clone(),bounds));
                                    }).absolute().left_0().top_0().size_full())
                                })
                                .on_click(cx.listener(move|s,event:&gpui::ClickEvent,_,c|{
                                    if !s.panel.read(c).is_ok_and(|p|!p.restricted()
                                        && p.store.selected_group().is_some_and(|g|g.id==group
                                            && g.items.get(index).is_some_and(|item|item.id==id))) {return;}
                                    if event.modifiers().control{
                                        if !s.selected.remove(&id){s.selected.insert(id.clone());}
                                    }else{
                                        s.selected.clear();s.selected.insert(id.clone());
                                        if event.click_count()==2{s.open_grid_item(&id,c);}
                                    }
                                    c.notify();
                                })));
                        }
                        line
                    }).collect::<Vec<_>>()
                })).with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
                    .w_full().min_w_0().h(px(viewport_height)).flex_none()
                    .pt(px(metrics.padding_y)).pb(px((metrics.padding_y-metrics.gap_y).max(0.)))
                    .rounded(px(10.)).bg(theme.panel_bg()).into_any_element());
            }
        }
        if !locked{body.push(section("添加系统操作 · 这里只添加入口，不执行").child(actions).into_any_element());}
        body
    }

    fn open_grid_item(&mut self,id:&Id,cx:&mut Ctx<'_>){
        let _=self.panel.update(cx,|p,w,cx|{
            if p.restricted() || p.jobs.pending.is_some() ||
                !p.store.selected_group().is_some_and(|g|g.items.iter().any(|item|&item.id==id)){return;}
            p.activate_item(id);
            if p.jobs.pending.is_some(){p.show_panel(None);p.focus_panel(w,cx);}
            cx.notify();
        });
    }
}

/// Observe three real painted GPUI elements in the disposable package profile.
/// No screenshot parsing, physical input, process activation or real data.
pub async fn check_workbench_grid(main:WindowHandle<Home>,cx:&mut gpui::AsyncApp)->Result<String>{
    let probe:GridProbe=Default::default();
    let (metrics,expected,count)=main.update(cx,|h,_,cx|->Result<_>{
        ensure!(h.shown && h.page=="launcher","Workbench launcher page is not visible");
        let p=h.panel.read(cx)?;
        let g=p.store.selected_group().context("no isolated group")?;
        let metrics=p.grid_metrics();
        let count=g.items.len();
        ensure!(metrics.columns>1 && count>metrics.columns,"isolated group must span multiple columns and rows");
        let expected=[0,1,metrics.columns.max(2)].map(|i|g.items[i].id.clone());
        h.grid_probe=Some(probe.clone());
        cx.notify();
        Ok((metrics,expected,count))
    })??;
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(3);
    let marks=loop{
        let painted=probe.borrow().clone();
        if let [Some(a),Some(b),Some(c)]=painted{break [a,b,c];}
        ensure!(std::time::Instant::now()<deadline,"the three shared grid tiles were not painted");
        cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
    };
    let origin=marks[0].1.origin;
    let expected_origin=metrics.cell_origin(0);
    for ((index,(id,bounds)),expected_id) in [0,1,metrics.columns.max(2)].into_iter().zip(marks).zip(expected){
        let (x,y)=metrics.cell_origin(index);
        ensure!(id==expected_id &&
            (f32::from(bounds.origin.x-origin.x)-(x-expected_origin.0)).abs()<1.0 &&
            (f32::from(bounds.origin.y-origin.y)-(y-expected_origin.1)).abs()<1.0 &&
            (f32::from(bounds.size.width)-metrics.cell_width).abs()<1.0 &&
            (f32::from(bounds.size.height)-metrics.cell_height).abs()<1.0,
            "painted Workbench tile differed from the shared launcher slot {index}");
    }
    main.update(cx,|h,_,_|h.grid_probe=None)?;
    Ok(format!("Workbench launcher grid: {count} synthetic items, {} shared columns; three painted tiles match Rolan order, positions and size",metrics.columns))
}

impl Home {
    fn caption(&self, win: &Window) -> gpui::Div {
        use crate::workbench_caption::{self as caption, Part};
        let colors = caption::colors(win.is_window_active(), self.contrast);
        let max = caption::maximized(win);
        let control = |id: &'static str, text: &'static str, label: &'static str, part: Part| {
            let hover = if matches!(part, Part::Close) { colors.close_hover } else { colors.hover };
            let hover_text = colors.hover_text;
            div().id(id).role(gpui::Role::Button).aria_label(label).tab_index(0)
                .relative().flex_none().w(px(43.)).h_full().flex().items_center().justify_center()
                .border_1().border_color(rgb(if self.contrast { colors.border } else { colors.button }))
                .bg(rgb(colors.button)).text_color(rgb(colors.button_text)).text_size(px(16.))
                .hover(move |s| s.bg(rgb(hover)).text_color(rgb(hover_text)))
                .focus_visible(move |s| s.border_color(rgb(hover_text)).bg(rgb(hover)))
                .cursor_pointer().child(text).child(caption::mark(part))
                .on_click(move |_, w, _| caption::command(w, part))
        };
        div().w_full().h(px(caption::HEIGHT)).flex_none().pt(px(10.)).flex().tab_group()
            .bg(rgb(colors.bar)).border_b_1().border_color(rgb(colors.border))
            .child(control("window-menu", "☰", "窗口系统菜单", Part::Menu))
            .child(div().flex_1().min_w_0().h_full().px_3().relative().flex().items_center()
                .overflow_hidden().text_color(rgb(colors.label)).text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD).child("PA Work Tools")
                .child(caption::mark(Part::Title)))
            .child(control("window-minimize", "−", "最小化", Part::Minimize))
            .child(control("window-maximize", if max { "❐" } else { "□" },
                if max { "还原" } else { "最大化" }, Part::Maximize))
            .child(control("window-close", "×", "关闭工作台", Part::Close))
    }
}

impl Render for Home {
    fn render(&mut self,win:&mut Window,cx:&mut Ctx<'_>)->impl IntoElement {
        let mut rail=div().w(px(178.)).flex_none().h_full().p_4().flex().flex_col().gap_2()
            .bg(if self.glass{rgba(0xe1eeffb3)}else{rgba(0xecf2fbff)})
            .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(0x4c6481)).pt_1().pb_2().child("模块"));
        for (page,name) in PAGES {
            rail=rail.child(button(cx,page,name,self.page==page,move|s,w,c|{
                if s.busy{return;}
                s.end_capture(c);s.leave_notes(page,c);s.page=page;s.form=None;s.status.clear();s.selected.clear();s.remote_page=RemotePage::Saved;
                s.alpha=s.prefs.controller.floating_opacity_percent;
                w.focus(&s.focus,c);s.refresh(c);
            }));
        }
        rail=rail.child(div().flex_1()).child(tag(if self.login{"仅登录模块"}else{"工作台已就绪"}))
            .child(button(cx,"hide",if self.tray_ready{"收至托盘"}else{"最小化"},false,|s,w,c|s.hide(w,c)));
        let restricted=self.page=="launcher" && self.panel.read(cx).map_or(true,|p|p.restricted());
        if restricted{
            self.selected.clear();
            if self.form.as_ref().is_some_and(|f|matches!(&f.mode,Editor::Group(_)|Editor::Url|Editor::Accent)){self.form=None;}
        }
        let lock=self.page=="launcher" && restricted;
        let notes_page=self.page=="notes";
        let mut content=if notes_page{Vec::new()}
        else if lock && self.active("launcher"){self.launcher(cx)}
        else if let Some(form)=&self.form{vec![self.render_form(form,cx)]}
        else if self.page!="settings" && !self.active(self.page){
            let page=self.page;
            let configured=self.prefs.modules[page].enabled;
            vec![section(&format!("{}尚未启用",page_name(page))).child(tag(if self.login && configured{"此模块未设为登录自启，可手动进入完整工作台。"}else{"默认不开启后台服务。启用后仍可单独设置登录自启。"}))
                .child(button(cx,"start",if self.login{"进入完整工作台"}else{"启用模块"},true,move|s,_,c|{
                    if s.login{s.run(c,|d|{d.activate(true);Ok("已进入工作台".into())});}
                    else{s.edit(c,|p|p.modules.get_mut(page).unwrap().enabled=true);}
                })).into_any_element()]
        }else{match self.page{
            "launcher"=>self.launcher(cx),"remote"=>self.remote_view(cx),"wheel"=>self.wheel_view(cx),"power"=>self.power_view(cx),_=>self.render_settings(cx)
        }};
        if self.login{
            content.insert(0,strip().child(tag("登录启动只加载勾选的模块")).child(button(cx,"activate","进入完整工作台",false,|s,_,c|s.run(c,|d|{d.activate(true);Ok("已进入完整工作台".into())}))).into_any_element());
        }
        let hub=notes_page.then(||self.notes_view(cx));
        let message=if self.busy{"正在处理…"}else{&self.status};
        div().size_full().flex().flex_col().track_focus(&self.focus).text_color(rgb(0x183452)).text_size(px(15.))
            .capture_key_down(cx.listener(Self::capture_key))
            .on_key_down(cx.listener(|s,e:&gpui::KeyDownEvent,w,c|{
                if e.keystroke.key=="escape" && !s.busy{if s.form.take().is_some(){s.end_capture(c);w.focus(&s.focus,c);c.notify();}else{s.hide(w,c);}}
                if e.keystroke.key=="tab" && s.form.is_none(){
                    if e.keystroke.modifiers.shift { w.focus_prev(c); } else { w.focus_next(c); }
                    c.stop_propagation();
                }
                if e.keystroke.key=="tab" && s.form.is_some(){
                    if let Some(form)=&s.form{
                        if !form.fields.is_empty(){
                            let count=form.fields.len();
                            let index=form.fields.iter().position(|(_,f)|f.read(c).focused(w)).unwrap_or(count-1);
                            let next=if e.keystroke.modifiers.shift{(index+count-1)%count}else{(index+1)%count};
                            form.fields[next].1.update(c,|v,c|v.focus(w,c));
                        }
                    }
                }
            }))
            .child(self.caption(win))
            .child(div().w_full().min_h_0().flex_1().flex()
            .child(rail)
            .child(div().flex_1().h_full().min_w_0().flex().flex_col().bg(rgb(0xf5f8fc))
                .child(div().w_full().flex().items_center().gap_3().px_5().py_4()
                    .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child(page_name(self.page)))
                    // A native hit only in this passive flex strip. Buttons
                    // are siblings, not overlays on a draggable container.
                    .child(div().flex_1().min_w_0().self_stretch().relative().flex().items_center()
                        .overflow_hidden().child(tag(message))
                        .child(crate::workbench_caption::mark(crate::workbench_caption::Part::Page)))
                    .child(div().flex_none().relative()
                        .child(button(cx,"refresh","刷新",false,|s,_,c|s.refresh(c)))
                        .child(crate::workbench_caption::mark(crate::workbench_caption::Part::Refresh))))
                .child(div().id(gpui::SharedString::from(format!("page-{}-{}",self.page,self.form.is_some()))).flex_1().min_h_0()
                    .when(!notes_page,|el|el.overflow_y_scroll().child(div().flex().flex_col().gap_3().px_5().pb_5().children(content)))
                    .when_some(hub,|el,hub|el.child(div().size_full().p_3().child(hub))))))
    }
}

impl Home {
    pub(crate) fn check_refresh_epoch(&self)->u64{ self.refresh_epoch }

    pub(crate) fn check_tray_settings_begin(&mut self, win:&mut Window,cx:&mut Ctx<'_>)->TraySettingsProbe{
        self.command("settings",win,cx);
        let probe=TraySettingsProbe::default();
        self.tray_settings_probe=Some(probe.clone());
        cx.notify();
        probe
    }
    pub(crate) fn check_tray_settings_end(&mut self){
        self.tray_settings_probe=None;
    }

    pub(crate) fn check_text_begin(&mut self, value: &str, win: &mut Window, cx: &mut Ctx<'_>) {
        self.present(Form::new("Isolated field input", Editor::Hotkey("home".into()))
            .field(cx, "Synthetic text", value), win, cx);
    }
    pub(crate) fn check_text_state(&self, byte: usize, cx: &App) -> Option<(gpui::Point<gpui::Pixels>, String, usize)> {
        let field = self.form.as_ref()?.fields.first()?.1.read(cx);
        Some((field.qualification_point(byte)?, field.text(), field.input.cursor()))
    }
    pub(crate) fn check_text_end(&mut self, win: &mut Window, cx: &mut Ctx<'_>) {
        self.form = None;
        win.focus(&self.focus, cx);
        cx.notify();
    }
}
