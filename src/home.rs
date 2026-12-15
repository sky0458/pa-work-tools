//! The workbench routes all entry points through the same dispatch and services.
//! Entries are fields or typed actions, never shell fragments from a WebView.
use crate::{desk::{Desk,login_enabled},store::{Settings,MODULES},remote::{Profile,Profiles},migration,shortcuts};
use anyhow::{Result,ensure,Context as _};
use gpui::{prelude::*,div,px,rgb,rgba,App,Window,Context,Entity,FocusHandle,WindowHandle,AnyElement,uniform_list};
use rolan_core::model::{Id,SystemAction,BackdropMaterial};
use rolan_platform::TrayCommand;
use rolan_ui::{RolanApp,Screen,field::Field};
use serde_json::{json,Value};
use std::{sync::{Arc,atomic::{AtomicBool,Ordering}},collections::BTreeSet};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use rolan_platform_windows::{wake,backdrop::transparency_allowed};

pub type Panel=WindowHandle<RolanApp>;
type Ctx<'a>=Context<'a,Home>;
const PAGES:[(&str,&str);5]=[("launcher","启动台"),("remote","远程会话"),("wheel","罗技设备"),("power","保持唤醒"),("settings","设置")];
fn page_name(key:&str)->&'static str{PAGES.iter().find(|(k,_)|*k==key).map_or("启动台",|p|p.1)}
const KEYS:[(&str,&str);10]=[
    ("home","主窗"),("launcher","召唤启动台"),("settings","设置"),("remote","远程会话"),("host","本机桌面"),
    ("previous","上个会话"),("next","下个会话"),("power-toggle","切换保活"),("wheel-pause","暂停 / 恢复滚轮"),("wheel-fix","恢复滚轮")
];
const PARAMETERS:[(&str,&str);8]=[("resolution","模式 · captured / low / high"),("detection_mode","检测 · hybrid / polling"),("poll_ms","轮询 ms"),("offline_poll_ms","离线 ms"),("timeout_ms","超时 ms"),("settle_ms","稳定等待 ms"),("fast_retry_budget_ms","快重试总时长 ms"),("event_probe_timeout_ms","事件探测 ms")];
const SWITCHES:[(&str,&str);5]=[("dry_run","只读演练"),("auto_repair_enabled","自动恢复"),("force_on_reconnect","重连强制恢复"),("usb_event_enabled","USB 事件"),("hidpp_event_enabled","HID++ 事件")];

#[derive(Clone)]
enum Editor {
    Profile(Option<usize>),RemoveProfile(usize),ImportProfiles(Profiles),ExportProfiles,
    Power,Tune,Hotkey(String),Group(Option<Id>),Url,Accent,Previous,Migration(migration::Preview),Defaults,
}
struct Form {mode:Editor,title:String,fields:Vec<(String,Entity<Field>)>,flags:Vec<(String,bool)>}
impl Form {
    fn new(title:&str,mode:Editor)->Self{Self{title:title.into(),mode,fields:vec![],flags:vec![]}}
    fn field(mut self,cx:&mut Ctx<'_>,name:&str,value:impl Into<String>)->Self{
        let value=value.into();
        self.fields.push((name.into(),cx.new(|cx|Field::new(name,value,cx))));self
    }
    fn flag(mut self,name:&str,value:bool)->Self{self.flags.push((name.to_owned(),value));self}
    fn text(&self,n:usize,cx:&App)->String{self.fields[n].1.read(cx).text().trim().to_owned()}
    fn checked(&self,n:usize)->bool{self.flags[n].1}
}
pub struct Home {
    pub panel:Panel,pub desk:Arc<Desk>,pub prefs:Settings,pub login:bool,pub shown:bool,
    pub pending_refresh:bool,pub quit:bool,pub restart:Arc<AtomicBool>,pub alpha:u8,
    pub display_changed:bool,pub tray_ready:bool,
    page:&'static str,focus:FocusHandle,status:String,rev:u64,os_login:bool,busy:bool,
    glass:bool,monitor:Value,profiles:Profiles,form:Option<Form>,selected:BTreeSet<Id>,
    sources:migration::Sources,dirty_position:Option<(i32,i32)>,
}
fn native(win:&Window)->windows_sys::Win32::Foundation::HWND{rolan_ui::window::native_handle(win).unwrap_or_default() as _}
impl Home {
    pub fn new(desk:Arc<Desk>,panel:Panel,restart:Arc<AtomicBool>,sources:migration::Sources,cx:&mut Ctx<'_>)->Self{
        let (prefs,login,rev,status)={let rt=desk.locked();(rt.prefs.clone(),rt.login_only,rt.revision,rt.error.clone().unwrap_or_default())};
        let page=if prefs.remember_page{PAGES.iter().find(|v|v.0==prefs.last_page).map_or("launcher",|p|p.0)}else{"launcher"};
        let alpha=prefs.controller.floating_opacity_percent;
        Self{desk,panel,prefs,login,shown:false,pending_refresh:true,quit:false,restart,page,focus:cx.focus_handle(),status,rev,os_login:login_enabled(),
            busy:false,glass:false,monitor:Value::Null,profiles:Profiles::default(),form:None,selected:BTreeSet::new(),sources,alpha,dirty_position:None,display_changed:false,tray_ready:false}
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
    pub fn show(&mut self,win:&mut Window,cx:&mut Ctx<'_>){
        self.shown=true;
        unsafe{ShowWindow(native(win),SW_RESTORE);}
        win.activate_window();win.focus(&self.focus,cx);
        self.refresh(cx);cx.notify();
    }
    pub fn hide(&mut self,win:&mut Window,cx:&mut Ctx<'_>){
        if !self.tray_ready{
            unsafe{ShowWindow(native(win),SW_MINIMIZE);}
            return;
        }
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
        let requested=self.prefs.glass && transparency_allowed();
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
        if !self.active("remote"){self.profiles=Profiles::default();}
        if !enabled{self.selected.clear();}
        self.refresh(cx);cx.notify();
    }
    pub fn refresh_status(&mut self,cx:&mut Ctx<'_>){if matches!(self.page,"power"|"wheel"){self.refresh(cx);}}
    fn refresh(&mut self,cx:&mut Ctx<'_>){
        if !self.shown{return;}
        let page=self.page;
        let desk=self.desk.clone();
        let rev=self.rev;
        let remote=page=="remote" && self.active("remote");
        cx.spawn(async move |weak,cx|{
            let result=cx.background_executor().spawn(async move{
                let mon=desk.monitor(page)?;
                let profiles=if remote{Some(serde_json::from_value::<Profiles>(desk.remote("list",Value::Null)?)?)}else{None};
                Ok::<_,anyhow::Error>((mon,profiles,login_enabled()))
            }).await;
            let _=weak.update(cx,|this,cx|{
                if this.page!=page || this.rev!=rev{return;}
                match result {
                    Ok((mon,p,registered))=>{this.monitor=mon;this.os_login=registered;if let Some(p)=p{this.profiles=p;}},
                    Err(e)=>this.status=e.to_string()
                }
                cx.notify();
            });
        }).detach();
    }
    fn run<F>(&mut self,cx:&mut Ctx<'_>,task:F) where F:FnOnce(&Desk)->Result<String>+Send+'static{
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
    fn profile_save(&mut self,p:Profiles,cx:&mut Ctx<'_>){
        let previous=self.profiles.clone();
        self.run(cx,move|d|{p.validate()?;d.remote("save",json!({"profiles":p,"previous":previous}))?;Ok("连接已保存到本机加密库".into())});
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

    pub fn command(&mut self,key:&str,win:&mut Window,cx:&mut Ctx<'_>){
        match key {
            "launcher"=>{
                if !self.active("launcher"){self.show(win,cx);self.feedback("启动台当前停用，请检查模块设置",cx);return;}
                let _=self.panel.update(cx,|p,w,cx|{p.toggle_panel(None);if p.session.is_visible(){p.focus_panel(w,cx);}cx.notify();});
            }
            "choose-summon"=>{
                self.form=None;self.selected.clear();
                self.page="settings";self.show(win,cx);
                let current=self.prefs.keys.get("launcher").cloned().unwrap_or_default();
                let form=Form::new("召唤启动台 · 保存后按一下组合键测试",Editor::Hotkey("launcher".into())).field(cx,"如 Ctrl+Alt+Space",current);
                self.present(form,win,cx);
            }
            "settings"|"remote"|"home"|"wheel"|"power"|"workbench-launcher"=>{
                if key!="home"{
                    self.form=None;self.selected.clear();self.status.clear();
                    self.alpha=self.prefs.controller.floating_opacity_percent;
                }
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
                self.run(cx,move|d|{d.remote(&key,Value::Null)?;Ok(String::new())});
            }
            _=>self.feedback("未知操作",cx)
        }
    }
    pub fn tray(&mut self,command:TrayCommand,win:&mut Window,cx:&mut Ctx<'_>){
        let action=match command{
            TrayCommand::Presence(ready)=>{
                self.tray_ready=ready;
                if !ready{
                    self.show(win,cx);
                    self.feedback("Windows 未接受托盘图标，关闭主窗将退出",cx);
                }
                return;
            }
            TrayCommand::Toggle=>"launcher",TrayCommand::Workbench=>"home",TrayCommand::Controller=>"controller",
            TrayCommand::Host=>"host",TrayCommand::Power=>"power-toggle",TrayCommand::Wheel=>"wheel",TrayCommand::OpenSettings=>"settings",
            TrayCommand::Refresh=>{self.pending_refresh=true;self.display_changed=true;return;}
            TrayCommand::OpenDataFolder=>{let _=self.panel.update(cx,|p,_,_|p.open_data_folder());return;}
            TrayCommand::Restart|TrayCommand::Quit=>{
                if self.busy{self.feedback("正在保存，请稍后再退出",cx);return;}
                self.restart.store(command==TrayCommand::Restart,Ordering::Release);
                self.quit=true;return;
            }
        };
        self.command(action,win,cx);
    }
    fn present(&mut self,f:Form,win:&mut Window,cx:&mut Ctx<'_>){
        if self.busy{return;}
        if let Some((_,v))=f.fields.first(){let focus=v.clone();focus.update(cx,|v,cx|v.focus(win,cx));}
        self.status.clear();self.form=Some(f);cx.notify();
    }
    fn confirm(&mut self,win:&mut Window,cx:&mut Ctx<'_>)->Result<()>{
        if self.busy{return Ok(());}
        let form=self.form.as_ref().context("未打开表单")?;
        match form.mode.clone(){
            Editor::Hotkey(id)=>{
                let value=form.text(0,cx);
                if !value.is_empty(){
                    let hk=shortcuts::parse(&value)?;
                    ensure!(!hk.conflicts_with_ime(),"Ctrl+Space 由输入法保留");
                    let p=self.panel.read(cx)?;
                    ensure!(!p.store.item_hotkeys().iter().any(|(_,k)|*k==hk) && p.store.settings().summon.search_hotkey!=Some(hk),"该组合已绑定启动台项目或搜索");
                }
                self.edit(cx,|s|{if value.is_empty(){s.keys.remove(&id);}else{s.keys.insert(id,value);}});
            }
            Editor::Profile(index)=>{
                let profile=Profile{name:form.text(0,cx),host:form.text(1,cx),port:form.text(2,cx).parse().context("端口须为 1–65535")?,
                    username:form.text(3,cx),fullscreen:form.checked(0),multimon:form.checked(1),admin:form.checked(2)};
                let mut p=self.profiles.clone();
                if let Some(i)=index{*p.connections.get_mut(i).context("连接已改变")?=profile;}else{p.connections.push(profile);}
                p.validate()?;self.profile_save(p,cx);
            }
            Editor::RemoveProfile(index)=>{
                let mut p=self.profiles.clone();ensure!(index<p.connections.len(),"连接已改变");
                p.connections.remove(index);self.profile_save(p,cx);
            }
            Editor::ImportProfiles(mut p)=>{
                if !form.checked(0){
                    let mut combined=self.profiles.clone();
                    for profile in p.connections{
                        if !combined.connections.iter().any(|s|s.name.eq_ignore_ascii_case(&profile.name)){combined.connections.push(profile);}
                    }
                    p=combined;
                }
                p.validate()?;self.profile_save(p,cx);
            }
            Editor::ExportProfiles=>{
                self.run(cx,|d|{
                    let Some(path)=rfd::FileDialog::new().set_file_name("sessions.dat").save_file() else{return Ok("已取消".into())};
                    let p=crate::remote::native::load(&d.root.join("sessions.dat"))?;
                    crate::remote::native::save(&path,&p)?;
                    Ok("已导出 DPAPI 连接信息。未导出密码".into())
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
    fn profile_form(&mut self,i:Option<usize>,win:&mut Window,cx:&mut Ctx<'_>){
        let Some(p)=i.map_or_else(||Some(Profile{name:String::new(),host:String::new(),port:3389,username:String::new(),fullscreen:false,multimon:false,admin:false}),
                        |i|self.profiles.connections.get(i).cloned())else{return};
        let f=Form::new(if i.is_some(){"编辑远程连接"}else{"新增远程连接"},Editor::Profile(i))
            .field(cx,"名称",p.name).field(cx,"主机或 IP",p.host).field(cx,"端口",p.port.to_string()).field(cx,"登录用户名（可选）",p.username)
            .flag("全屏",p.fullscreen).flag("多屏",p.multimon).flag("管理会话 /admin",p.admin);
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
                        let p=crate::remote::native::load(&path)?;
                        (format!("检测到 {} 条记录，合并时跳过同名项。不会导入密码。",p.connections.len()),Editor::ImportProfiles(p))
                    }
                };
                Ok(Some((Some(form),None)))
            })()}).await;
            let _=weak.update(cx,|this,cx|{
                this.busy=false;
                match preview{
                    Ok(Some((Some((title,mode)),_)))=>{let replace=matches!(&mode,Editor::ImportProfiles(_)); let mut f=Form::new(&title,mode);if replace{f=f.flag("替换现有连接（默认合并）",false);}this.form=Some(f);},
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
    div().id(gpui::SharedString::from(id)).px_3().py_2().text_sm().rounded(px(8.)).bg(rgb(bg))
        .text_color(rgb(if accent{0xffffff}else{0x264463})).cursor_pointer().hover(move |b|b.bg(rgb(if accent{0x11459c}else{0xd7e5fa})))
        .child(label.into()).on_click(cx.listener(move |this,_,win,cx|{click(this,win,cx);cx.notify();})).into_any_element()
}
fn setting(cx:&Ctx<'_>,id:&'static str,name:&str,on:bool,set:impl Fn(&mut Settings)+'static)->AnyElement{
    button(cx,id,format!("{} · {}",name,yn(on)),on,move |this,_,cx|this.edit(cx,|p|set(p)))
}
impl Home{
    fn render_form(&self,form:&Form,cx:&Ctx<'_>)->AnyElement{
        let mut d=section(&form.title);
        for (label,field) in &form.fields{d=d.child(strip().child(div().w(px(205.)).child(tag(label))).child(div().flex_1().child(field.clone())));}
        let mut flags=strip();
        for (i,(name,on)) in form.flags.iter().enumerate(){
            flags=flags.child(button(cx,format!("flag-{i}"),format!("{} · {}",name,yn(*on)),*on,move|this,_,_|{if let Some(f)=this.form.as_mut(){f.flags[i].1=!f.flags[i].1;}}));
        }
        d.child(flags).child(strip()
            .child(button(cx,"confirm","确定",true,|s,w,c|if let Err(e)=s.confirm(w,c){s.feedback(e.to_string(),c);}))
            .child(button(cx,"cancel","取消",false,|s,w,c|{if !s.busy{s.form=None;w.focus(&s.focus,c);}})))
            .into_any_element()
    }
    fn render_settings(&self,cx:&Ctx<'_>)->Vec<AnyElement>{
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
        let about=section("关于与诊断").child(tag(format!("PA Work Tools {}  ·  Windows x64  ·  GPUI / D3D11  ·  最低 17763",env!("CARGO_PKG_VERSION"))))
            .child(tag(format!("Windows build {} · 登录项 {} · 不自动上传诊断",rolan_platform_windows::capability::os_version().build,yn(self.os_login))))
            .child(strip().child(button(cx,"folder","打开本机数据目录",false,|s,_,_|{
                let path=s.desk.root.clone();std::thread::spawn(move||{let _=std::process::Command::new("explorer.exe").arg(path).spawn();});
            })).child(button(cx,"quit","退出工作台",false,|s,w,c|{s.tray(TrayCommand::Quit,w,c);wake();})));
        vec![startup.into_any_element(),look.into_any_element(),keys.into_any_element(),migration.into_any_element(),about.into_any_element()]
    }
    fn remote_view(&self,cx:&Ctx<'_>)->Vec<AnyElement>{
        let prefs=&self.prefs.controller;
        let mut sessions=section("当前可见的远程桌面").child(strip()
            .child(button(cx,"host","本机桌面",true,|s,w,c|s.command("host",w,c)))
            .child(button(cx,"previous","上一会话",false,|s,w,c|s.command("previous",w,c)))
            .child(button(cx,"next","下一会话",false,|s,w,c|s.command("next",w,c))));
        if let Some(windows)=self.monitor["sessions"].as_array(){
            if windows.is_empty(){sessions=sessions.child(tag("没有可切换的 MSTSC 窗口。可先在下方添加连接。"));}
            for (i,w) in windows.iter().enumerate(){
                let key=format!("{}:{}",w["pid"],w["hwnd"]);
                sessions=sessions.child(button(cx,format!("window-{i}"),format!("{}  {}",i+1,w["title"].as_str().unwrap_or("MSTSC")),false,move|s,w,c|s.command(&key,w,c)));
            }
        }
        let control=section("悬浮控制器").child(strip()
            .child(setting(cx,"float","显示浮窗",self.prefs.floating,|p|p.floating=!p.floating))
            .child(setting(cx,"always","常显列表",prefs.always_show_tabs,|p|p.controller.always_show_tabs=!p.controller.always_show_tabs))
            .child(setting(cx,"remote-keys","远程快捷键",prefs.global_hotkeys,|p|p.controller.global_hotkeys=!p.controller.global_hotkeys)))
            .child(strip().child(tag("不透明度"))
              .child(rolan_ui::slider::slider("mstsc-alpha",10,5,self.alpha,cx,|s,n,_|s.alpha=n))
              .child(button(cx,"alpha","确定",true,|s,_,c|{let n=s.alpha;s.edit(c,|p|p.controller.floating_opacity_percent=n);})))
            .child(tag(format!("已应用 {}% · 只影响圆球与会话列表，不改变右键菜单。",prefs.floating_opacity_percent)));
        let mut entries=section("保存的连接").child(strip()
            .child(button(cx,"new-connection","＋ 新增连接",true,|s,w,c|s.profile_form(None,w,c)))
            .child(button(cx,"import-profiles","导入加密库",false,|s,_,c|s.import("profiles",c)))
            .child(button(cx,"export-profiles","导出加密库",false,|s,w,c|s.present(Form::new("仅同机同账户可解密。不会导出密码。",Editor::ExportProfiles),w,c))));
        if self.sources.vault.is_some(){entries=entries.child(button(cx,"import-known","预览旧连接库（只取连接信息）",false,|s,_,c|s.import("vault",c)));}
        for (i,p) in self.profiles.connections.iter().enumerate(){
            let name=p.name.clone();let prompt=format!("移除“{}”？不会终止当前会话。",p.name);
            entries=entries.child(strip().child(div().flex_1().overflow_hidden().child(name.clone()).child(tag(format!("{}:{}",p.host,p.port))))
                .child(button(cx,format!("launch-{i}"),"连接",true,move|s,_,c|{let name=name.clone();s.run(c,move|d|{d.remote("connect",json!(name))?;Ok("已交给 Microsoft 远程桌面".into())});}))
                .child(button(cx,format!("edit-{i}"),"编辑",false,move|s,w,c|s.profile_form(Some(i),w,c)))
                .child(button(cx,format!("delete-{i}"),"移除",false,move|s,w,c|s.present(Form::new(&prompt,Editor::RemoveProfile(i)),w,c))));
        }
        vec![sessions.into_any_element(),control.into_any_element(),entries.into_any_element()]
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
        let settings=&p.store.settings().general;
        let locked=settings.layout_locked;
        let compact=settings.compact;
        let n=group.map_or(0,|g|g.items.len());
        let mut primary=section("快速启动").child(strip()
            .child(button(cx,"summon",format!("召唤面板   {}",p.jobs.bound_summon.as_deref().unwrap_or("未注册")),true,|s,w,c|s.command("launcher",w,c)))
            .child(button(cx,"preferences","面板设置",false,|s,_,c|s.summon(c,|p,_,_|p.screen=Screen::Settings)))
            .child(button(cx,"layout",if locked{"解除布局锁"}else{"锁定布局"},locked,|s,_,c|{
                let _=s.panel.update(c,|p,_,cx|{if !p.restricted(){p.update_settings(|settings|settings.general.layout_locked=!settings.general.layout_locked);cx.notify();}});
            }))
            .child(button(cx,"compact",if compact{"标准列表"}else{"紧凑列表"},false,|s,_,c|{
                let _=s.panel.update(c,|p,_,cx|{if !p.restricted(){p.update_settings(|settings|settings.general.compact=!settings.general.compact);cx.notify();}});
            })));
        if !locked{
            primary=primary.child(strip()
                .child(button(cx,"file","＋ 文件或文件夹",false,|s,_,c|s.summon(c,|p,w,c|p.pick_paths(w,c))))
                .child(button(cx,"url","＋ 网址",false,|s,w,c|{let f=Form::new("添加网址",Editor::Url).field(c,"HTTP(S)","https://");s.present(f,w,c);}))
                .child(button(cx,"apps","选择已安装应用",false,|s,_,c|s.summon(c,|p,_,_|p.open_app_import())))
                .child(button(cx,"new-group","＋ 分组",false,|s,w,c|{let f=Form::new("新建分组",Editor::Group(None)).field(c,"名称","");s.present(f,w,c);})));
        }
        let mut groups=strip();
        for (i,g) in p.store.groups().iter().enumerate(){
            let id=g.id.clone();
            groups=groups.child(button(cx,format!("group-{i}"),g.tab_label(),selected.as_ref()==Some(&g.id),move|s,_,c|{
                if !s.selected.is_empty() && !locked{
                    let ids:Vec<_>=s.selected.iter().cloned().collect();
                    s.manage(c,|p|{p.store.move_items_to_group(&ids,&id);});
                    s.selected.clear();
                }else{let _=s.panel.update(c,|p,_,cx|{if !p.restricted(){p.select_group(&id);p.save_if_changed(false);cx.notify();}});}
            }));
        }
        let mut controls=section("分组与项目").child(groups);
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
        if !self.selected.is_empty(){
            controls=controls.child(strip().child(tag(format!("已选 {} 项 · 点击目标分组批量移入",self.selected.len())))
                .child(button(cx,"clear","取消选择",false,|s,_,_|s.selected.clear()))
                .child(button(cx,"remove","批量移除",false,|s,_,c|{let ids=s.selected.iter().cloned().collect();s.summon(c,|p,_,_|p.jobs.pending=Some(rolan_ui::jobs::Pending::Remove(ids)));s.selected.clear();})));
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
        if n>0{
            body.push(uniform_list("library-rows",n,cx.processor(move|s,range:std::ops::Range<usize>,_,cx|{
                let mut items=Vec::with_capacity(range.len());
                for i in range{
                    let Some(item): Option<&rolan_core::model::Item> = s.panel.read(cx).ok().filter(|p|!p.restricted()).and_then(|p|p.store.selected_group()).and_then(|g|g.items.get(i)) else{continue;};
                    let id=item.id.clone();let key=id.clone();let open=id.clone();let edit=id.clone();let pin=id.clone();
                    let on=s.selected.contains(&id);
                    let marked=if item.is_broken(){" · 失效"}else if item.needs_review{" · 待确认"}else{""};
                    let title=format!("{}{}{}",if item.pinned{"★  "}else{""},item.name,marked);
                    items.push(div().id(("row",i)).w_full().h(px(if compact{42.}else{54.})).flex().items_center().gap_2().bg(rgb(0xffffff)).px_2()
                        .when(!locked,|d|d.child(button(cx,format!("select-{i}"),if on{"✓"}else{"□"},on,move|s,_,_|{if !s.selected.remove(&key){s.selected.insert(key.clone());}})))
                        .child(div().flex_1().overflow_hidden().child(div().truncate().child(title)).when(!compact,|d|d.child(tag(item.kind.display_name()))))
                        .child(button(cx,format!("open-{i}"),"打开",false,move|s,_,c|{
                            let _=s.panel.update(c,|p,_,cx|{if !p.restricted(){p.activate_item(&open);if p.jobs.pending.is_some(){p.show_panel(None);}cx.notify();}});
                        }))
                        .when(!locked,|d|d
                            .child(button(cx,format!("pin-{i}"),if item.pinned{"取消置顶"}else{"置顶"},false,move|s,_,c|s.manage(c,|p|{
                                let Some(g)=p.store.selected_group_id()else{return};
                                p.store.update_item(&pin,|it|it.pinned=!it.pinned);
                                if let Some(group)=p.store.selected_group(){
                                    if let Some(from)=group.items.iter().position(|v|v.id==pin){
                                        let target=if group.items[from].pinned{0}else{group.items.iter().filter(|it|it.pinned).count()};
                                        p.store.move_item_within_group(&g,from,target);
                                    }
                                }
                            })))
                            .child(button(cx,format!("edit-{i}"),"编辑",false,move|s,_,c|s.summon(c,|p,_,_|p.open_item_editor(&edit))))));
                }
                items
            })).h(px((n.min(6) as f32)*(if compact{42.}else{54.}))).flex_none().into_any_element());
        }
        if !locked{body.push(section("添加系统操作 · 这里只添加入口，不执行").child(actions).into_any_element());}
        body
    }
}

impl Render for Home {
    fn render(&mut self,_:&mut Window,cx:&mut Ctx<'_>)->impl IntoElement {
        let mut rail=div().w(px(178.)).flex_none().h_full().p_4().flex().flex_col().gap_2()
            .bg(if self.glass{rgba(0xe1eeffb3)}else{rgba(0xecf2fbff)})
            .child(div().text_lg().font_weight(gpui::FontWeight::BOLD).text_color(rgb(0x164277)).pt_2().pb_5().child("PA Work Tools"));
        for (page,name) in PAGES {
            rail=rail.child(button(cx,page,name,self.page==page,move|s,w,c|{
                if s.busy{return;}
                s.page=page;s.form=None;s.status.clear();s.selected.clear();
                s.alpha=s.prefs.controller.floating_opacity_percent;
                w.focus(&s.focus,c);s.refresh(c);
            }));
        }
        rail=rail.child(div().flex_1()).child(tag(if self.login{"仅登录模块"}else{"工作台已就绪"}))
            .child(button(cx,"hide",if self.tray_ready{"收至托盘"}else{"最小化"},false,|s,w,c|s.hide(w,c)));
        let restricted=self.panel.read(cx).map_or(true,|p|p.restricted());
        if restricted{
            self.selected.clear();
            if self.form.as_ref().is_some_and(|f|matches!(&f.mode,Editor::Group(_)|Editor::Url|Editor::Accent)){self.form=None;}
        }
        let lock=self.page=="launcher" && restricted;
        let mut content=if lock && self.active("launcher"){self.launcher(cx)}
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
        let message=if self.busy{"正在处理…"}else{&self.status};
        div().size_full().flex().track_focus(&self.focus).text_color(rgb(0x183452)).text_size(px(15.))
            .on_key_down(cx.listener(|s,e:&gpui::KeyDownEvent,w,c|{
                if e.keystroke.key=="escape" && !s.busy{if s.form.take().is_some(){w.focus(&s.focus,c);c.notify();}else{s.hide(w,c);}}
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
            .child(rail)
            .child(div().flex_1().h_full().min_w_0().flex().flex_col().bg(rgb(0xf5f8fc))
                .child(div().w_full().flex().items_center().gap_3().px_5().py_4()
                    .child(div().text_xl().font_weight(gpui::FontWeight::BOLD).child(page_name(self.page)))
                    .child(div().flex_1().min_w_0().child(tag(message)))
                    .child(button(cx,"refresh","刷新",false,|s,_,c|s.refresh(c))))
                .child(div().id(gpui::SharedString::from(format!("page-{}-{}",self.page,self.form.is_some()))).flex_1().min_h_0().overflow_y_scroll()
                    .child(div().flex().flex_col().gap_3().px_5().pb_5().children(content))))
    }
}
