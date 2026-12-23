//! Shipping-binary checks against our own HWNDs and a disposable local profile.
//! No global input, credentials or real shell shortcuts; the only spawned
//! application is our isolated package qualification peer.
use std::{path::{Path,PathBuf},time::{Duration,Instant}};
use anyhow::{Context as _,Result,ensure};
use gpui::{AsyncApp,Bounds,ExternalPaths,FileDropEvent,Pixels,PlatformInput,Point,WindowBounds,WindowHandle,
    WindowOptions,Window,Context,point,prelude::*,px,size};
use rolan_core::{model::{Id,Item,ItemKind,ScreenEdge},persist::{DataPaths,LoadSource,Repository}};
use rolan_platform::{HotkeyBinding,HotkeyManager,TrayCommand};
use rolan_ui::{Screen, jobs::Pending,render::{CheckControl,PackageControls}};
use windows_sys::Win32::{Foundation::{HWND,RECT},System::Threading::GetCurrentThreadId,
    UI::{HiDpi::GetDpiForWindow,Input::KeyboardAndMouse::GetFocus,
        Shell::{DefSubclassProc,GetWindowSubclass,RemoveWindowSubclass,SetWindowSubclass},
        WindowsAndMessaging::*}};
use crate::{desk::Desk,home::{Home,Panel},rolan_badge::Badge};

type Workbench=WindowHandle<Home>;
const SHORT:Duration=Duration::from_millis(20);
const NATIVE_DEADLINE:Duration=Duration::from_secs(2);
pub(crate) const INITIAL_HOTKEY:&str="Ctrl+Alt+Shift+F9";
const REBOUND_HOTKEY:&str="Ctrl+Alt+Shift+F8";
const OCCUPIED_HOTKEY:&str="Ctrl+Alt+Shift+F7";

pub struct Reopen {
    paths:DataPaths, drop_group:Id, removed:[Id;2], kept:[Id;2], source:PathBuf, position:(i32,i32),
    stale_blur:usize,
}
impl Reopen {
    pub fn reopen_profile(self)->Result<usize>{
        let loaded=Repository::new(self.paths).load();
        ensure!(matches!(loaded.source,LoadSource::DataFile),"expected actual primary profile");
        let saved=loaded.database;
        let items=&saved.groups.iter().find(|g|g.id==self.drop_group).context("dropped group missing from primary profile")?.items;
        ensure!(items.len()==1 && items[0].usage.launch_count==0,"dropped item not saved or unexpectedly ran");
        ensure!(self.removed.iter().all(|id|saved.find_item(id).is_none()),"removed item resurrected after reopen");
        ensure!(self.kept.iter().all(|id|saved.find_item(id).is_some()),"wrong items were removed");
        ensure!(saved.groups.iter().any(|g|g.items.len()==2 && g.items[0].id==self.kept[1] && g.items[1].id==self.kept[0]),
            "Alt order was not durable at shutdown");
        ensure!(std::fs::read(self.source)?==b"NOT A PROGRAM","removal touched the source shortcut");
        ensure!(saved.settings.summon.desktop_entry_position==Some(self.position),"badge drag did not persist");
        ensure!(!saved.settings.summon.pinned,"unpin did not persist");
        Ok(self.stale_blur)
    }
}

fn owned(raw:u64)->Result<HWND>{
    let hwnd=raw as HWND;
    // SAFETY: a query; no arbitrary external window may receive a test message.
    ensure!(unsafe{GetWindowThreadProcessId(hwnd,std::ptr::null_mut())==GetCurrentThreadId()},
        "probe must run on the thread that owns this HWND");
    Ok(hwnd)
}
fn send(raw:u64,msg:u32,w:usize,l:isize)->Result<isize>{
    let hwnd=owned(raw)?;
    // SAFETY: thread ownership was checked; messages are confined to our windows.
    Ok(unsafe{SendMessageW(hwnd,msg,w,l)})
}
fn mouse_coords(x:i32,y:i32)->isize{((x as u16 as u32)|((y as u16 as u32)<<16)) as isize}
fn center(raw:u64)->Result<(i32,i32)>{
    let mut r=RECT::default();
    // SAFETY: local output rectangle and an owned HWND.
    ensure!(unsafe{GetClientRect(owned(raw)?,&mut r)}!=0,"empty client bounds");
    Ok((r.right/2,r.bottom/2))
}
fn physical(raw:u64,p:Point<Pixels>)->Result<(i32,i32)>{
    let scale=unsafe{GetDpiForWindow(owned(raw)?)} as f32/96.;
    Ok(((f32::from(p.x)*scale).round() as i32,(f32::from(p.y)*scale).round() as i32))
}
fn down(raw:u64,(x,y):(i32,i32),right:bool)->Result<()>{
    send(raw,if right{WM_RBUTTONDOWN}else{WM_LBUTTONDOWN},0,mouse_coords(x,y))?;
    Ok(())
}
fn up(raw:u64,(x,y):(i32,i32),right:bool)->Result<()>{
    send(raw,if right{WM_RBUTTONUP}else{WM_LBUTTONUP},0,mouse_coords(x,y))?;
    Ok(())
}
fn click(raw:u64,p:(i32,i32),right:bool)->Result<()>{
    down(raw,p,right)?;
    up(raw,p,right)
}
fn focus(raw:u64)->Result<()>{
    // SAFETY: only the isolated package's own foreground peer.
    unsafe{SetForegroundWindow(owned(raw)?);}
    Ok(())
}
fn foreground(raw:u64)->bool{unsafe{GetForegroundWindow() as u64==raw}}
fn visible(raw:u64)->bool{unsafe{IsWindowVisible(raw as HWND)!=0}}
fn topmost(raw:u64)->bool{(unsafe{GetWindowLongPtrW(raw as HWND,GWL_EXSTYLE)} & WS_EX_TOPMOST as isize)!=0}
fn open_and_focused(raw:u64)->bool{
    visible(raw) && foreground(raw) && unsafe{GetFocus() as u64==raw}
}
async fn wait(cx:&mut AsyncApp,d:Duration){cx.background_executor().timer(d).await;}
async fn until(cx:&mut AsyncApp,what:&str,mut test:impl FnMut(&mut AsyncApp)->Result<bool>)->Result<()>{
    let deadline=Instant::now()+NATIVE_DEADLINE;
    loop {
        if test(cx)?{return Ok(());}
        ensure!(Instant::now()<deadline,"{what}");
        wait(cx,SHORT).await;
    }
}

/// Retain an actual same-thread foreground owner in headless CI; Windows
/// still applies its usual focus arbitration. This window is neither the
/// Workbench nor a parent of the launcher, and never receives tested clicks.
struct ForegroundPeer;
impl Render for ForegroundPeer{
    fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{gpui::div()}
}
pub async fn open_peer(cx:&mut AsyncApp)->Result<u64>{
    let bounds=cx.update(|cx|Bounds::centered(None,size(px(290.),px(140.)),cx));
    let peer=cx.open_window(WindowOptions{
        window_bounds:Some(WindowBounds::Windowed(bounds)),focus:true,show:true,
        titlebar:Some(gpui::TitlebarOptions{title:Some("PA package check foreground peer".into()),..Default::default()}),
        ..Default::default()
    },|_,cx|cx.new(|_|ForegroundPeer)).await?;
    peer.update(cx,|_,w,_|rolan_ui::window::native_handle(w))?.context("foreground peer HWND")
}

pub async fn close_to_tray(main:Workbench,panel:Panel,cx:&mut AsyncApp,raw:u64)->Result<()>{
    until(cx,"Windows did not acknowledge the actual tray registration",|cx|{
        let ack=panel.update(cx,|p,_,_|p.services.tray.poll_commands().into_iter()
            .find_map(|c|if let TrayCommand::Presence(ready)=c{Some(ready)}else{None}))?;
        if let Some(ready)=ack{
            ensure!(ready,"Windows rejected the isolated tray icon");
            main.update(cx,|h,w,cx|h.tray(TrayCommand::Presence(ready),w,cx))?;
            return Ok(true);
        }
        Ok(false)
    }).await?;
    close_main(main,cx,raw)
}
pub(crate) fn close_main(main:Workbench,cx:&mut AsyncApp,raw:u64)->Result<()>{
    send(raw,WM_CLOSE,0,0)?;
    ensure!(!visible(raw) && unsafe{IsIconic(raw as HWND)==0},"Workbench did not close to tray, or only minimized");
    ensure!(main.update(cx,|h,_,_|h.tray_ready && !h.shown)?,"Workbench did not run its real close-to-tray handler");
    Ok(())
}

const WATCH_ID:usize=0x5041_5152;
struct WorkbenchWatch(HWND);
impl WorkbenchWatch {
    fn start(raw:u64)->Result<Self>{
        let hwnd=owned(raw)?;
        // SAFETY: UI thread, static procedure, and only flag bits in ref data.
        ensure!(unsafe{SetWindowSubclass(hwnd,Some(watch),WATCH_ID,0)}!=0,"cannot watch the test Workbench HWND");
        Ok(Self(hwnd))
    }
    fn unchanged(&self)->Result<()>{
        let mut events=0usize;
        ensure!(unsafe{GetWindowSubclass(self.0,Some(watch),WATCH_ID,&mut events)}!=0 && events==0,
            "quick launcher caused a transient Workbench show/focus/restore event: {events:#x}");
        Ok(())
    }
}
impl Drop for WorkbenchWatch{
    fn drop(&mut self){unsafe{RemoveWindowSubclass(self.0,Some(watch),WATCH_ID);}}
}
unsafe extern "system" fn watch(hwnd:HWND,msg:u32,w:usize,l:isize,id:usize,seen:usize)->isize{
    // SAFETY: the watch holds no application pointer and observes only this
    // temporary owned HWND, without modifying or blocking any window event.
    unsafe{
        if msg==WM_NCDESTROY{RemoveWindowSubclass(hwnd,Some(watch),id);}
        let flag=match msg{
            WM_SHOWWINDOW if w!=0=>1,
            WM_ACTIVATE if w&0xffff != WA_INACTIVE as usize=>2,
            WM_SETFOCUS=>4,
            WM_SYSCOMMAND if w&0xfff0 == SC_RESTORE as usize=>8,
            _=>0,
        };
        if flag!=0{SetWindowSubclass(hwnd,Some(watch),id,seen|flag);}
        DefSubclassProc(hwnd,msg,w,l)
    }
}
fn placement(raw:u64)->Result<([i32;4],bool,bool,bool)>{
    let hwnd=owned(raw)?;
    let mut r=RECT::default();
    unsafe{
        ensure!(GetWindowRect(hwnd,&mut r)!=0,"cannot measure native bounds");
        Ok(([r.left,r.top,r.right,r.bottom],IsWindowVisible(hwnd)!=0,IsIconic(hwnd)!=0,IsZoomed(hwnd)!=0))
    }
}
fn badge_click(badge:&mut Badge,panel:Panel,cx:&mut AsyncApp)->Result<()>{
    let raw=badge.check_hwnd();
    click(raw,center(raw)?,false)?;
    badge.dispatch_pending(panel,cx)
}

async fn check_destination(badge:&mut Badge,panel:Panel,main:Workbench,cx:&mut AsyncApp,peer:u64)->Result<u64>{
    let home=main.update(cx,|_,w,_|rolan_ui::window::native_handle(w).unwrap())?;
    let launcher=panel.update(cx,|p,_,_|p.native_window.unwrap())?;
    ensure!(launcher!=home && launcher!=badge.check_hwnd() && home!=badge.check_hwnd(),"expected three separate HWNDs");
    ensure!(unsafe{GetWindow(owned(launcher)?,GW_OWNER)}.is_null(),"quick launcher must not be owned by the Workbench or badge");
    for open_main in [false,true] {
        if open_main {
            main.update(cx,|h,w,cx|h.command("remote",w,cx))?;
        }else{
            focus(peer)?;
        }
        let baseline=placement(home)?;
        let page=main.update(cx,|h,_,_|h.check_page())?;
        ensure!(baseline.1==open_main && !baseline.2 && !visible(launcher),"invalid Workbench/launcher baseline");
        let before=if open_main{home}else{peer};
        until(cx,"native foreground baseline not established",|_|Ok(foreground(before))).await?;
        let watch=WorkbenchWatch::start(home)?;
        // The previous page in this *different* window is Settings. R must
        // deliberately return to the quick grid, not reopen either settings view.
        panel.update(cx,|p,_,_|{p.screen=Screen::Settings;p.grid_bounds_slot().set(None);})?;
        badge_click(badge,panel,cx)?;
        let state=panel.update(cx,|p,_,_|(p.session.is_visible(),p.screen.clone()))?;
        ensure!(state==(true,Screen::Panel),"R did not route to the quick-launch grid, open_main={open_main}, state={state:?}");
        if let Err(err)=until(cx,"R did not focus and paint the quick-launch window",|cx|Ok(
            open_and_focused(launcher) &&
                panel.update(cx,|p,w,_|p.screen==Screen::Panel && w.is_window_active() && p.grid_bounds_slot().get().is_some())?
        )).await {
            let gpui=panel.update(cx,|p,w,_|(p.screen.clone(),w.is_window_active(),p.grid_bounds_slot().get().is_some()))?;
            return Err(err.context(format!("open_main={open_main} native_visible={} native_foreground={} keyboard_focus={} main_foreground={} peer_foreground={} GPUI(screen,active,grid)={gpui:?}",
                visible(launcher),foreground(launcher),unsafe{GetFocus() as u64==launcher},foreground(home),foreground(peer))));
        }
        send(launcher,WM_CHAR,'q' as usize,1)?;
        ensure!(panel.update(cx,|p,_,_|p.session.query()=="q" && p.session.hits().len()==60)?,
            "quick-launch window did not accept native text input");
        ensure!(placement(home)?==baseline && !foreground(home) &&
            main.update(cx,|h,_,_|h.check_page()==page && h.shown==open_main)?,
            "R changed the independent Workbench page, placement, visibility or activation");
        watch.unchanged()?;
        drop(watch);
        panel.update(cx,|p,_,cx|{p.hide_panel();cx.notify();})?;
    }
    close_main(main,cx,home)?;
    focus(peer)?;
    badge_click(badge,panel,cx)?;
    until(cx,"quick launcher did not reopen after Workbench close",|_|Ok(open_and_focused(launcher))).await?;
    Ok(launcher)
}

async fn live_control(probe:&PackageControls,target:CheckControl,cx:&mut AsyncApp)->Result<Point<Pixels>>{
    let mut result=None;
    until(cx,"GPUI control was not laid out",|_|{
        result=probe.take(target);
        Ok(result.is_some())
    }).await?;
    let r=result.unwrap();
    Ok(point(r.origin.x+r.size.width/2.,r.origin.y+r.size.height/2.))
}

// A window created by this run's separately built, disposable probe exe.
// Only WM_CLOSE may be sent after confirming the process's executable.
struct LaunchedPeer { hwnd:HWND, pid:u32 }
impl LaunchedPeer {
    fn ready(exe:&Path, run:u32)->Result<Option<Self>>{
        use windows_sys::Win32::{Foundation::CloseHandle,System::Threading::{
            GetCurrentProcessId,OpenProcess,PROCESS_QUERY_LIMITED_INFORMATION,QueryFullProcessImageNameW}};
        let name:Vec<_>=format!("PA qualification launch {}/{run}\0",std::process::id()).encode_utf16().collect();
        let grant:Vec<_>="PA qualification foreground grant\0".encode_utf16().collect();
        // SAFETY: query only; check the controlled helper's process identity
        // before obtaining an owned handle to close at the end of the test.
        unsafe{
            let hwnd=FindWindowW(std::ptr::null(),name.as_ptr());
            if hwnd.is_null() || !open_and_focused_for_peer(hwnd) || GetPropW(hwnd,grant.as_ptr()).is_null(){
                return Ok(None);
            }
            let mut pid=0;
            GetWindowThreadProcessId(hwnd,&mut pid);
            ensure!(pid!=0 && pid!=GetCurrentProcessId(),"launch must open a separate process");
            let h=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,0,pid);
            ensure!(!h.is_null(),"cannot identify qualification peer executable");
            let mut image=[0u16;2048];
            let mut len=image.len() as u32;
            let known=QueryFullProcessImageNameW(h,0,image.as_mut_ptr(),&mut len)!=0;
            CloseHandle(h);
            ensure!(known,"cannot resolve qualification peer executable");
            let actual=PathBuf::from(String::from_utf16(&image[..len as usize])?);
            // Win32 can report a different spelling of the same image
            // path (drive/parent case, junction, extended prefix). Verify
            // the actual volume and file ID, not a case-sensitive path or
            // the easily mimicked caption/basename.
            use rolan_platform_windows::file_track::capture;
            let expected=capture(exe).context("cannot identify the built qualification peer file")?;
            let observed=capture(&actual).context("cannot identify the live qualification peer file")?;
            ensure!(expected==observed,"qualification peer executable file IDs differ");
            Ok(Some(Self{hwnd,pid}))
        }
    }
}
fn open_and_focused_for_peer(hwnd:HWND)->bool{
    // GetFocus is specific to our GUI thread and cannot describe a child
    // process's focused control. Confirm its actual foreground HWND instead.
    unsafe{IsWindowVisible(hwnd)!=0 && GetForegroundWindow()==hwnd}
}
impl Drop for LaunchedPeer{
    fn drop(&mut self){
        let mut current=0;
        unsafe{
            GetWindowThreadProcessId(self.hwnd,&mut current);
            if current==self.pid{PostMessageW(self.hwnd,WM_CLOSE,0,0);}
        }
    }
}
async fn press_registered(
    main:Workbench,panel:Panel,cx:&mut AsyncApp,desk:&Desk,binding:&HotkeyBinding,raw:u64,show:bool
)->Result<()>{
    desk.hotkeys.lock().unwrap().post_registered_for_check(binding)?;
    until(cx,"the registered summon notification did not reach the Workbench router",|cx|{
        let commands=desk.events();
        if commands.is_empty(){return Ok(false);}
        ensure!(commands.len()==1 && commands[0]=="launcher","expected one routed launcher hotkey");
        main.update(cx,|h,w,cx| h.global_hotkey(&commands[0],w,cx))?;
        Ok(true)
    }).await?;
    if show{
        until(cx,"one registered shortcut did not foreground the independent launcher",|cx|Ok(
            open_and_focused(raw) && panel.update(cx,|p,w,_|
                p.session.is_visible() && w.is_window_active() && !p.is_peeking())?
        )).await?;
    }else{
        ensure!(!visible(raw) && !panel.update(cx,|p,_,_|p.session.is_visible())?,
            "one registered shortcut did not immediately hide the visible launcher");
    }
    ensure!(desk.events().is_empty(),"one registered message produced an extra shortcut");
    Ok(())
}
async fn cold_caption(panel:Panel,cx:&mut AsyncApp,raw:u64,probe:&PackageControls)->Result<String>{
    let search=live_control(probe,CheckControl::Search,cx).await?;
    let add=live_control(probe,CheckControl::Add,cx).await?;
    let pin=live_control(probe,CheckControl::Pin,cx).await?;
    let settings=live_control(probe,CheckControl::Settings,cx).await?;
    let tab=panel.update(cx,|p,_,_|p.tab_bounds_slot().borrow().first().map(|(_,bounds)|*bounds))?
        .context("initial group tab did not paint")?;
    let at=point(tab.origin.x+tab.size.width/2.,tab.origin.y+tab.size.height/2.);
    // A cold panel has one group and ample free space in the strip. Sample a
    // point well outside the decorative grip and every actual laid out button.
    let blank=point((tab.origin.x+tab.size.width+search.x-px(100.))/2.,at.y);
    let grid=panel.update(cx,|p,_,_|p.grid_bounds_slot().get())?.context("initial grid not laid out")?;
    let grid=point(grid.origin.x+px(60.),grid.origin.y+px(60.));
    let checks=[at,search,add,pin,settings,grid].map(|p|physical(raw,p));
    let [tab,search,add,pin,settings,grid]=checks;
    crate::popup::check_launcher_caption(raw,physical(raw,blank)?,&[tab?,search?,add?,pin?,settings?,grid?])
}
fn finish_launched_item(panel:Panel,cx:&mut AsyncApp)->Result<bool>{
    Ok(panel.update(cx,|p,_,cx|{
        if p.finish_work(){p.save_if_changed(false);cx.notify();}
        !p.jobs.busy
    })?)
}

pub async fn check_recall_and_caption(main:Workbench,panel:Panel,cx:&mut AsyncApp,desk:&Desk,focus_peer:u64)->Result<[String;2]>{
    let path=PathBuf::from(std::env::var_os("PA_ROLAN_QUALIFICATION_PEER").context("missing separately built qualification app")?);
    ensure!(path.is_absolute() && path.is_file() && path.file_name().is_some_and(|n|n=="pa-native-probe.exe"),"invalid qualification peer path");
    let key=crate::shortcuts::parse(INITIAL_HOTKEY)?;
    let binding=HotkeyBinding::Item(Id::from_raw(key.display()));
    ensure!(desk.hotkeys.lock().unwrap().active_bindings()==[(binding.clone(),key)],
        "startup did not actually register the isolated profile's saved launcher key");

    let home=main.update(cx,|h,w,_|(rolan_ui::window::native_handle(w).unwrap(),h.check_page()))?;
    ensure!(!visible(home.0),"expected the Workbench to remain in the tray");
    let watch=WorkbenchWatch::start(home.0)?;
    let raw=panel.update(cx,|p,_,_|p.native_window.unwrap())?;
    let probe=PackageControls::default();
    panel.update(cx,|p,_,cx|{p.package_controls=Some(probe.clone());cx.notify();})?;
    focus(focus_peer)?;
    // The first show is by the very same notification router that the user
    // exercises. No warm-up hide or non-user reveal before the caption test.
    press_registered(main,panel,cx,desk,&binding,raw,true).await?;
    let drag=cold_caption(panel,cx,raw,&probe).await?;
    // If a later cross-process assertion fails, preserve the already verified
    // native caption result in the CI-only panic report; final success still
    // requires every test and replaces this partial report.
    std::fs::write("desktop-smoke.txt",format!("{drag}\n"))?;

    let (previous, group, id)=panel.update(cx,|p,_,cx|{
        let previous=p.store.selected_group_id().unwrap();
        let group=p.store.add_group("Synthetic launch ownership");
        let app=Item::new("Open isolated application",ItemKind::App,path.to_string_lossy().into_owned());
        let id=app.id.clone();
        p.store.insert_batch(&group,None,vec![app]);
        p.select_group(&group);
        p.update_settings(|s|s.summon.always_on_top=false);
        cx.notify();
        (previous,group,id)
    })?;

    for run in 1..=3 {
        let late=run==1;
        let pinned=run==3;
        panel.update(cx,|p,_,cx|{
            p.session.clear_query();
            p.store.update_item(&id,|i|i.launch.arguments=Some(format!("--launcher-peer {} {run}",std::process::id())));
            p.update_settings(|s|s.summon.pinned=pinned);
            p.grid_bounds_slot().set(None);
            cx.notify();
        })?;
        // Use the actual first grid tile, including the app's native mouse
        // route, worker, ShellExecuteEx, persisted item metadata and busy state.
        let mut cell=None;
        until(cx,"launch tile did not paint",|cx|{
            cell=panel.update(cx,|p,_,_|{
                let b=p.grid_bounds_slot().get()?;
                let m=p.grid_metrics();
                let (x,y)=m.cell_origin(0);
                Some(point(b.origin.x+px(x+m.cell_width*0.5),b.origin.y+px(y+m.cell_height*0.5)))
            })?;
            Ok(cell.is_some())
        }).await?;
        let at=physical(raw,cell.unwrap())?;
        send(raw,WM_MOUSEMOVE,0,mouse_coords(at.0,at.1))?;
        click(raw,at,false)?;
        ensure!(panel.update(cx,|p,_,_|p.jobs.busy)?,"actual tile did not queue an application launch");
        let mut child=None;
        until(cx,"isolated launched process did not take the foreground and grant test activation",|_|{
            child=LaunchedPeer::ready(&path,run)?;
            Ok(child.is_some())
        }).await?;
        let child=child.unwrap();

        if late{
            ensure!(visible(raw) && !foreground(raw) && panel.update(cx,|p,_,_|p.jobs.busy && p.session.is_visible())?,
                "did not reproduce the unfocused-but-logically-open panel during launch");
            press_registered(main,panel,cx,desk,&binding,raw,false).await?;
            ensure!(foreground(child.hwnd as u64),"hiding the background launcher stole the foreground");
            press_registered(main,panel,cx,desk,&binding,raw,true).await?;
        }
        until(cx,"launch completion was not consumed",|cx|finish_launched_item(panel,cx)).await?;
        ensure!(panel.update(cx,|p,_,_|p.store.find_item(&id).is_some_and(|i|i.usage.launch_count==run))?,
            "launch was not recorded exactly once");
        if late{
            ensure!(open_and_focused(raw),"stale launch completion hid the newly recalled launcher");
        }else{
            ensure!(foreground(child.hwnd as u64) && visible(raw)==pinned && panel.update(cx,|p,_,_|p.session.is_visible()==pinned)?,
                "completed launch broke default hide or pinned retention");
            if pinned{
                press_registered(main,panel,cx,desk,&binding,raw,false).await?;
                ensure!(foreground(child.hwnd as u64) && panel.update(cx,|p,_,_|p.is_pinned())?,
                    "explicit hide changed the pin preference or stole the foreground");
            }
            press_registered(main,panel,cx,desk,&binding,raw,true).await?;
        }
        ensure!(topmost(raw)==pinned && !visible(home.0) && !foreground(home.0),
            "shortcut changed pin/Z policy or activated the main Workbench");
        send(raw,WM_CHAR,'q' as usize,1)?;
        ensure!(panel.update(cx,|p,_,_|p.session.query()=="q")?,"recalled launcher did not accept keyboard input");
        let target=panel.update(cx,|p,_,cx|{let t=p.hide_panel();cx.notify();t})?;
        ensure!(target==Some(child.hwnd as u64),"new interaction retained stale focus restoration target");
        drop(child);
        focus(focus_peer)?;
        if run<3 {press_registered(main,panel,cx,desk,&binding,raw,true).await?;}
    }

    // Ctrl retention is a temporary Z override, not a permanent pin and not
    // an excuse for the first shortcut to hide/keep the wrong window.
    press_registered(main,panel,cx,desk,&binding,raw,true).await?;
    panel.update(cx,|p,_,_|p.update_settings(|s|{
        s.summon.pinned=false;
        s.summon.hide_on_blur=false;
    }))?;
    focus(focus_peer)?;
    until(cx,"Ctrl setup did not transfer real focus to the peer",|cx|Ok(
        foreground(focus_peer) && panel.update(cx,|_,w,_|!w.is_window_active())?
    )).await?;
    panel.update(cx,|p,_,_|{
        p.update_settings(|s|s.summon.hide_on_blur=true);
        // Supply the modifier in the existing event seam; injecting Ctrl
        // globally would change the Windows session outside our test HWNDs.
        p.observe_blur_modifier(false,true);
    })?;
    ensure!(visible(raw) && !foreground(raw) && topmost(raw) &&
        panel.update(cx,|p,_,_|p.waiting_for_ctrl_release())?,"expected actual unsummoned Ctrl-held window");
    press_registered(main,panel,cx,desk,&binding,raw,false).await?;
    ensure!(!topmost(raw) && foreground(focus_peer) && panel.update(cx,|p,_,_|!p.waiting_for_ctrl_release())?,
        "hotkey hide stranded temporary Ctrl topmost or stole peer focus");
    press_registered(main,panel,cx,desk,&binding,raw,true).await?;
    let first_items=|p:&rolan_ui::RolanApp|p.store.selected_group().unwrap().items.iter().take(2).map(|i|i.id.clone()).collect::<Vec<_>>();
    let before=panel.update(cx,|p,_,_|{
        p.select_group(&previous);
        p.apply_reorder_modifiers(&gpui::Modifiers{alt:true,..Default::default()});
        let metrics=p.grid_metrics();
        let n=p.store.selected_group().unwrap().items.len();
        p.session.begin_reorder(0,(20.,20.));
        p.session.update_reorder((100.,80.),&metrics,n);
        ensure!(p.session.is_reordering(),"qualification did not start an isolated Alt order gesture");
        Ok::<_,anyhow::Error>(first_items(p))
    })??;
    press_registered(main,panel,cx,desk,&binding,raw,false).await?;
    ensure!(panel.update(cx,|p,_,_|!p.session.is_reordering() && first_items(p)==before)?,
        "explicit hide of an Alt order gesture committed or corrupted the grid");
    panel.update(cx,|p,_,cx|{
        p.select_group(&previous);
        p.store.remove_group(&group);
        p.update_settings(|s|s.summon.always_on_top=true);
        p.hide_panel();
        p.package_controls=None;
        cx.notify();
    })?;
    watch.unchanged()?;
    ensure!(main.update(cx,|h,_,_|h.check_page()==home.1 && !h.shown)?,"the global shortcut changed the main page");
    Ok([drag,
        "Rolan single registered shortcut: real tile launches a disposable Win32 app; successive WM_HOTKEY messages hide/show before a late reply, while pinned, during Ctrl hold and unfinished Alt reorder; Workbench untouched".into()])
}

fn hotkey_id(key:rolan_core::model::Hotkey)->HotkeyBinding {
    HotkeyBinding::Item(Id::from_raw(key.display()))
}

fn send_key_to_editor(main:Workbench,cx:&mut AsyncApp,key:&'static str)->Result<()> {
    let key=gpui::Keystroke::parse(key).map_err(|e|anyhow::anyhow!("{e:?}"))?;
    let window:gpui::AnyWindowHandle=main.into();
    window.update(cx,|_,w,app|{w.dispatch_keystroke(key,app);})?;
    Ok(())
}

async fn capture_in_editor(main:Workbench,cx:&mut AsyncApp,desk:&Desk,home:u64,chord:&'static str,expected:&str)->Result<()>{
    main.update(cx,|h,w,cx|h.command("choose-summon",w,cx))?;
    until(cx,"real Workbench hotkey editor did not get focus",|_|Ok(open_and_focused(home))).await?;
    ensure!(main.update(cx,|h,w,cx|h.check_capture_record(w,cx))?,
        "launcher editor did not capture after confirmed Windows release");
    ensure!(desk.hotkeys.lock().unwrap().active_bindings().is_empty(),
        "host binding remained live during shortcut capture");
    send_key_to_editor(main,cx,chord)?;
    ensure!(main.update(cx,|h,_,cx|h.check_recorded_shortcut(cx,expected))? && desk.events().is_empty(),
        "launcher chord did not reach the editor or it also ran an application hotkey");
    Ok(())
}

pub async fn check_hotkey_settings(main:Workbench,panel:Panel,cx:&mut AsyncApp,desk:&Desk,home:u64,peer:u64)->Result<String>{
    use rolan_platform_windows::hotkey::WindowsHotkeyManager;
    let old=crate::shortcuts::parse(INITIAL_HOTKEY)?;
    let new=crate::shortcuts::parse(REBOUND_HOTKEY)?;
    let held=crate::shortcuts::parse(OCCUPIED_HOTKEY)?;
    let old_id=hotkey_id(old);
    let new_id=hotkey_id(new);
    let fixture=HotkeyBinding::Item(Id::from_raw("isolated-hotkey-competitor"));
    let mut other=WindowsHotkeyManager::new();

    capture_in_editor(main,cx,desk,home,"alt-space","Alt+Space").await?;
    // With our own global binding suspended, USER32's Alt mnemonic is
    // still local to this owned Workbench. Its native menu must not open.
    let thread=unsafe{GetWindowThreadProcessId(owned(home)?,std::ptr::null_mut())};
    ensure!(unsafe{PostMessageW(owned(home)?,WM_SYSCOMMAND,SC_KEYMENU as usize,0x20)}!=0,
        "could not queue the owned Workbench system-menu mnemonic");
    wait(cx,Duration::from_millis(50)).await;
    let mut gui=GUITHREADINFO{cbSize:std::mem::size_of::<GUITHREADINFO>() as u32,..Default::default()};
    ensure!(unsafe{GetGUIThreadInfo(thread,&mut gui)}!=0 && gui.flags&(GUI_INMENUMODE|GUI_POPUPMENUMODE|GUI_SYSTEMMENUMODE)==0,
        "Workbench recording opened a native system menu");
    send_key_to_editor(main,cx,"escape")?;
    ensure!(main.update(cx,|h,_,_|h.check_capture_cancelled())? &&
        desk.hotkeys.lock().unwrap().active_bindings()==[(old_id.clone(),old)],
        "cancel did not restore exactly the old native binding");

    capture_in_editor(main,cx,desk,home,"ctrl-alt-shift-f8",REBOUND_HOTKEY).await?;
    main.update(cx,|h,w,cx|h.check_commit_hotkey(w,cx))??;
    until(cx,"new key did not commit and release the old key",|cx|Ok(
        main.update(cx,|h,_,_|h.prefs.keys.get("launcher").is_some_and(|k|k==REBOUND_HOTKEY))? &&
        desk.hotkeys.lock().unwrap().active_bindings()==[(new_id.clone(),new)]
    )).await?;
    ensure!(crate::store::Settings::load(&desk.root)?.keys.get("launcher").is_some_and(|k|k==REBOUND_HOTKEY),
        "saved launcher chord did not reload from settings");
    other.register(fixture.clone(),old)?;
    ensure!(desk.hotkeys.lock().unwrap().post_registered_for_check(&old_id).is_err(),
        "old native shortcut still routes to the application");
    other.register(fixture,held)?; // swap the separate owned HWND to the conflicting chord

    capture_in_editor(main,cx,desk,home,"ctrl-alt-shift-f7",OCCUPIED_HOTKEY).await?;
    main.update(cx,|h,w,cx|h.check_commit_hotkey(w,cx))??;
    until(cx,"occupied shortcut did not produce the real save error",|cx|
        main.update(cx,|h,_,_|h.check_shortcut_save_rejected())).await?;
    ensure!(desk.hotkeys.lock().unwrap().active_bindings()==[(new_id.clone(),new)] &&
        crate::store::Settings::load(&desk.root)?.keys.get("launcher").is_some_and(|k|k==REBOUND_HOTKEY),
        "OS registration conflict replaced the live or saved launcher chord");

    close_main(main,cx,home)?;
    focus(peer)?;
    let raw=panel.update(cx,|p,_,_|p.native_window.unwrap())?;
    let watch=WorkbenchWatch::start(home)?;
    press_registered(main,panel,cx,desk,&new_id,raw,true).await?;
    press_registered(main,panel,cx,desk,&new_id,raw,false).await?;
    watch.unchanged()?;

    // Restart the real registration host from the very file the editor
    // committed, while releasing only the disposable app's original HWND.
    desk.begin_capture()?;
    let reopened=Desk::start(desk.root.clone(),false);
    reopened.activate(false);
    let restored=reopened.hotkeys.lock().unwrap().active_bindings()==[(new_id.clone(),new)];
    drop(reopened);
    desk.end_capture()?;
    ensure!(restored && desk.hotkeys.lock().unwrap().active_bindings()==[(new_id,new)],
        "fresh host did not register exactly the saved replacement chord");
    Ok("Rolan hotkey configuration: real editor captures Alt+Space without its native window menu, restores on Escape, saves/rebinds immediately, frees the old chord and retains the current one on genuine RegisterHotKey conflict; a fresh host registers the saved replacement, which toggles the real launcher HWND".into())
}

async fn idle_toast(panel:Panel,cx:&mut AsyncApp,prefix:&str)->Result<()>{
    let at=panel.update(cx,|p,_,_|p.toast.as_ref().filter(|t|t.text.starts_with(prefix)).and_then(|t|t.deadline()))?
        .context("actual success feedback was not shown with an expiry")?;
    ensure!(Instant::now()<at,"expected a newly shown toast");
    // No event, dirty mark or direct expire call from the harness. Only the
    // real GPUI one-shot can clear this during the idle interval.
    wait(cx,at.saturating_duration_since(Instant::now())).await;
    until(cx,"transient feedback did not go away on idle",|cx|panel.update(cx,|p,_,_|p.toast.is_none())).await
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum RemoveDecision { Cancel, Confirm, ReplacedBeforeRelease }

async fn remove_confirmation(raw:u64,panel:Panel,cx:&mut AsyncApp,probe:&PackageControls,index:usize,id:&Id,mode:RemoveDecision)->Result<()>{
    let confirm=mode!=RemoveDecision::Cancel;
    let at=panel.update(cx,|p,_,_|{
        let r=p.grid_bounds_slot().get()?;
        let m=p.grid_metrics();
        let (x,y)=m.cell_origin(index);
        Some(point(r.origin.x+px(x+m.cell_width*0.8),r.origin.y+px(y+m.cell_height*0.8-p.scroll_top)))
    })?.context("icon grid is not laid out")?;
    probe.take(CheckControl::RemoveRow);
    probe.take(CheckControl::Cancel);
    probe.take(CheckControl::Confirm);
    click(raw,physical(raw,at)?,true)?;
    ensure!(panel.update(cx,|p,_,_|p.context_menu.as_ref().is_some_and(|m|&m.item_id==id))?,
        "right click did not open the menu for the intended grid item");
    let action=physical(raw,live_control(probe,CheckControl::RemoveRow,cx).await?)?;
    down(raw,action,false)?;
    wait(cx,Duration::from_millis(70)).await;
    ensure!(panel.update(cx,|p,_,_|p.context_menu.is_some() && p.jobs.pending.is_none())?,
        "press dismissed the menu before the Remove release");
    up(raw,action,false)?;
    ensure!(panel.update(cx,|p,_,_|matches!(&p.jobs.pending,Some(Pending::Remove(ids)) if ids.as_slice()==std::slice::from_ref(id))
        && p.store.find_item(id).is_some())?,"menu did not stage precisely the right ID for confirmation");
    let decision=if confirm{CheckControl::Confirm}else{CheckControl::Cancel};
    probe.take_gate_input();
    let target=physical(raw,live_control(probe,decision,cx).await?)?;
    ensure!(open_and_focused(raw),"removal confirmation was not in the foreground");
    send(raw,WM_MOUSEMOVE,0,mouse_coords(target.0,target.1))?;
    wait(cx,SHORT).await;
    down(raw,target,false)?;
    wait(cx,Duration::from_millis(50)).await;
    ensure!(panel.update(cx,|p,_,_|p.jobs.pending.is_some() && p.store.find_item(id).is_some())?,
        "removal changed data before release");
    if mode==RemoveDecision::ReplacedBeforeRelease{
        // Model an asynchronous save conflict landing just before release,
        // while the last painted button still means "remove". No real data.
        panel.update(cx,|p,_,_|p.jobs.pending=Some(Pending::External))?;
        up(raw,target,false)?;
        let input=probe.take_gate_input();
        ensure!(input==(Some(true),None) && panel.update(cx,|p,_,_|matches!(&p.jobs.pending,Some(Pending::External))
            && p.store.find_item(id).is_some())?,"stale Remove click acted on a new save-conflict decision");
        panel.update(cx,|p,_,cx|{p.jobs.pending=None;cx.notify();})?;
        return Ok(());
    }
    up(raw,target,false)?;
    let input=probe.take_gate_input();
    let state=panel.update(cx,|p,_,_|(p.jobs.pending.is_some(),p.store.find_item(id).is_some(),
        p.store.settings().general.layout_locked,p.restricted()))?;
    ensure!(input==(Some(confirm),Some(confirm)) && !state.0 && state.1!=confirm,
        "remove decision confirm={confirm} index={index} native_button={target:?} input(down,click)={input:?} state(pending,exists,locked,restricted)={state:?}");
    Ok(())
}

async fn check_removal(badge:&mut Badge,panel:Panel,cx:&mut AsyncApp,raw:u64,root:&Path,probe:&PackageControls)->Result<([Id;2],[Id;2],PathBuf)>{
    let source=root.join("synthetic-source.lnk");
    std::fs::write(&source,b"NOT A PROGRAM")?;
    let (kept,removed)=panel.update(cx,|p,_,cx|{
        let group=p.store.add_group("Synthetic removal");
        let items=[
            ("Alpha retained",root.join("keep-a.txt")),
            ("Bravo retained",root.join("keep-b.txt")),
            ("Charlie remove",source.clone()),
            ("Zulu remove",root.join("remove-z.txt")),
        ].map(|(name,path)|Item::new(name,ItemKind::File,path.to_string_lossy().into_owned()));
        let [a,b,c,d]=items.each_ref().map(|i|i.id.clone());
        p.store.insert_batch(&group,None,items.into_iter().collect());
        p.select_group(&group);
        p.session.toggle_select(0);p.session.toggle_select(1);
        p.grid_bounds_slot().set(None);
        cx.notify();([a,b],[c,d])
    })?;
    until(cx,"grid not ready for context test",|cx|panel.update(cx,|p,_,_|p.grid_bounds_slot().get().is_some())).await?;
    // A right-click outside an existing multiselection must act only on the
    // clicked item, including after a cancelled confirmation.
    remove_confirmation(raw,panel,cx,probe,2,&removed[0],RemoveDecision::Cancel).await?;
    wait(cx,Duration::from_millis(70)).await;
    remove_confirmation(raw,panel,cx,probe,2,&removed[0],RemoveDecision::ReplacedBeforeRelease).await?;
    wait(cx,Duration::from_millis(70)).await;
    remove_confirmation(raw,panel,cx,probe,2,&removed[0],RemoveDecision::Confirm).await?;
    idle_toast(panel,cx,"已移除 1 项").await?;
    send(raw,WM_CHAR,'z' as usize,1)?;
    let index=panel.update(cx,|p,_,_|p.session.hits().iter().position(|h|h.item_id==removed[1]))?
        .context("typing did not find the independent search removal fixture")?;
    wait(cx,Duration::from_millis(70)).await;
    remove_confirmation(raw,panel,cx,probe,index,&removed[1],RemoveDecision::Confirm).await?;
    ensure!(panel.update(cx,|p,_,_|p.session.query()=="z" && p.session.hits().iter().all(|h|h.item_id!=removed[1])
        && kept.iter().all(|id|p.store.find_item(id).is_some()) && p.toast.as_ref().is_some_and(|t|t.deadline().is_some()))?,
        "search showed a removed hit or removed an unrelated item");
    panel.update(cx,|p,_,cx|{p.hide_panel();cx.notify();})?;
    badge_click(badge,panel,cx)?;
    ensure!(panel.update(cx,|p,_,_|p.toast.is_none())?,"quick reopen replayed a transient toast");
    ensure!(std::fs::read(&source)?==b"NOT A PROGRAM","removal wrote or removed the physical shortcut");
    Ok((kept,removed,source))
}

/// Synthetic GPUI events at actual grid pixels. Exercise the real commit and
/// cancellation handlers, then transfer foreground to another owned window.
async fn check_reorder(badge:&mut Badge,panel:Panel,cx:&mut AsyncApp,raw:u64,peer:u64,kept:&[Id;2])->Result<()> {
    use gpui::{MouseButton,MouseDownEvent,MouseMoveEvent,MouseUpEvent,Modifiers};
    panel.update(cx,|p,_,cx|{p.grid_bounds_slot().set(None);cx.notify();})?;
    until(cx,"retained grid did not repaint after removal",|cx|
        panel.update(cx,|p,_,_|p.grid_bounds_slot().get().is_some() && p.session.query().is_empty())).await?;
    let (start,to)=panel.update(cx,|p,_,_|{
        let metrics=p.grid_metrics();
        let r=p.grid_bounds_slot().get()?;
        let spot=|i| {
            let (x,y)=metrics.cell_origin(i);
            point(r.origin.x+px(x+metrics.cell_width*0.8),r.origin.y+px(y+metrics.cell_height*0.5-p.scroll_top))
        };
        Some((spot(0),spot(1)))
    })?.context("actual grid not painted after removal")?;
    let modifiers=Modifiers{alt:true,..Default::default()};
    let any:gpui::AnyWindowHandle=panel.into();
    any.update(cx,|_,w,cx|{
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetCapture, ReleaseCapture};
        w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position:start,pressed_button:None,modifiers}),cx);
        // Structural fixture: GPUI events, actual owner-thread capture and
        // synchronous release scope. The separate normal EXE lane uses SendInput.
        unsafe { SetCapture(raw as _); }
        assert!(rolan_platform_windows::window_control::launcher_owns_capture(raw));
        w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{
            button:MouseButton::Left,position:start,modifiers,first_mouse:false,click_count:1,
        }),cx);
        w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position:to,pressed_button:Some(MouseButton::Left),modifiers}),cx);
        rolan_ui::window::dispatch_launcher_left_up(raw, ||{
            unsafe { ReleaseCapture(); }
            w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{position:to,button:MouseButton::Left,modifiers,click_count:1}),cx);
        });
    })?;
    let settled=|p:&rolan_ui::RolanApp|!p.reorder_mod_held && p.session.reorder.is_none()
        && p.drag_hover_group.is_none() && p.session.mode()==rolan_core::session::PanelMode::Browse
        && !p.jobs.busy && p.jobs.pending.is_none();
    ensure!(panel.update(cx,|p,_,_|settled(p) && p.store.selected_group().is_some_and(|g|
        g.items.len()==2 && g.items[0].id==kept[1] && g.items[1].id==kept[0]))?,
        "Alt drop did not commit exactly once or left an active gesture");
    for (message,key) in [(WM_CANCELMODE,0),(WM_SYSKEYUP,windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_MENU as usize)] {
        panel.update(cx,|p,_,_|{
            assert!(p.apply_reorder_modifiers(&modifiers));
            p.session.begin_reorder(0,(20.,20.));
            p.drag_hover_group=p.store.selected_group_id();
        })?;
        send(raw,message,key,0)?;
        ensure!(panel.update(cx,|p,_,_|{p.settle_interrupted_layout();settled(p)})?,
            "launcher kept an interrupted Alt gesture");
    }
    focus(peer)?;
    until(cx,"unpin/blur did not hide after Alt reorder",|_|Ok(foreground(peer) && !visible(raw))).await?;
    badge_click(badge,panel,cx)?;
    until(cx,"launcher did not reopen cleanly after Alt reorder",|cx|Ok(open_and_focused(raw)
        && panel.update(cx,|p,_,_|settled(p))?)).await?;
    Ok(())
}

async fn check_pin(badge:&mut Badge,panel:Panel,cx:&mut AsyncApp,raw:u64,peer:u64,probe:&PackageControls)->Result<()>{
    panel.update(cx,|p,_,cx|{
        p.update_settings(|s|{
            s.summon.always_on_top=false;
            s.summon.edge_dock.enabled=true;
            s.summon.edge_dock.conceal_delay_ms=180;
        });
        p.dock_current_panel(ScreenEdge::Left);
        cx.notify();
    })?;
    ensure!(!topmost(raw),"pin test requires normally non-topmost launcher");
    probe.take(CheckControl::Pin);
    panel.update(cx,|_,_,cx|cx.notify())?;
    click(raw,physical(raw,live_control(probe,CheckControl::Pin,cx).await?)?,false)?;
    ensure!(topmost(raw) && panel.update(cx,|p,_,_|p.is_pinned())?,"pin button did not apply native topmost");
    focus(peer)?;
    until(cx,"pin blur test did not move real focus to peer",|cx|Ok(foreground(peer) && panel.update(cx,|_,w,_|!w.is_window_active())?)).await?;
    let now=Instant::now();
    let kept=panel.update(cx,|p,_,_|{
        !p.advance_edge_dock(now,None) && !p.advance_edge_dock(now+Duration::from_secs(2),None) &&
            !p.advance_ctrl_release(false,false,now+Duration::from_secs(2)) &&
            p.session.is_visible() && !p.is_peeking() && !p.needs_edge_tick()
    })?;
    ensure!(kept && visible(raw) && topmost(raw),"pinned panel tucked in on blur/edge/Ctrl");

    badge_click(badge,panel,cx)?;
    let any:gpui::AnyWindowHandle=panel.into();
    any.update(cx,|_,w,cx|{w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(),cx);})?;
    ensure!(!visible(raw) && panel.update(cx,|p,_,_|p.is_pinned())?,"Esc must explicitly close even while pinned");
    badge_click(badge,panel,cx)?;
    until(cx,"pinned launcher did not reopen",|_|Ok(open_and_focused(raw))).await?;
    probe.take(CheckControl::Pin);
    panel.update(cx,|_,_,cx|cx.notify())?;
    click(raw,physical(raw,live_control(probe,CheckControl::Pin,cx).await?)?,false)?;
    ensure!(!topmost(raw) && panel.update(cx,|p,_,_|!p.is_pinned())?,"unpin did not restore saved native Z policy");

    let before=placement(raw)?.0;
    panel.update(cx,|p,_,cx|{
        let now=Instant::now();
        assert!(!p.advance_edge_dock(now,None),"unpin did not give the normal leave grace");
        assert!(p.advance_edge_dock(now+Duration::from_secs(2),None) && p.is_peeking());
        cx.notify();
    })?;
    ensure!(placement(raw)?.0!=before,"unpin did not tuck real native window bounds");
    badge_click(badge,panel,cx)?;
    until(cx,"launcher did not reappear from its actual dock",|_|Ok(open_and_focused(raw))).await?;
    focus(peer)?;
    until(cx,"real focus loss no longer hid an unpinned launcher",|_|Ok(foreground(peer) && !visible(raw))).await?;
    Ok(())
}

async fn check_file_drop(panel:Panel,cx:&mut AsyncApp,root:&Path)->Result<Id>{
    let group=panel.update(cx,|p,_,cx|{
        let group=p.store.add_group("Synthetic drop target");
        p.select_group(&group);cx.notify();
        group
    })?;
    let fixture=root.join("synthetic-drop.exe");
    std::fs::write(&fixture,b"NOT A PROGRAM")?;
    let invalid=root.join("nonexistent-shortcut.lnk");
    for pass in 0..2 {
        cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
        let bounds=panel.update(cx,|p,_,_|p.grid_bounds_slot().get())?
            .context("Rolan has not painted the persistent drop hitbox")?;
        anyhow::ensure!(bounds.size.width>px(40.) && bounds.size.height>px(40.),"Rolan's drop hitbox has no usable area: {bounds:?}");
        let at=point(bounds.origin.x+px(28.),bounds.origin.y+px(28.));
        let w:gpui::AnyWindowHandle=panel.into();
        let corrected=w.update(cx,|_,win,app|{
            // A no-op key establishes the failing source modality without
            // changing selection or typing into the group. Do not separately
            // deliver a synthetic MouseMove in this harness.
            win.dispatch_keystroke(gpui::Keystroke::parse("f24").unwrap(),app);
            let was_keyboard=win.last_input_was_keyboard();
            let paths=ExternalPaths([fixture.clone(),fixture.clone(),invalid.clone()].into_iter().collect());
            win.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered {position:at,paths}),app);
            (was_keyboard,!win.last_input_was_keyboard(),app.has_active_drag())
        })?;
        anyhow::ensure!(corrected==(true,true,true),"Rolan did not switch from keyboard to an active typed file drag: {corrected:?}");
        // Explorer drives enter, hover and submit in separate dispatches.
        // Let GPUI paint the ExternalPaths drag state for the measured hitbox.
        cx.background_executor().timer(std::time::Duration::from_millis(32)).await;
        w.update(cx,|_,win,app|{
            win.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending {position:at}),app);
        })?;
        cx.background_executor().timer(std::time::Duration::from_millis(32)).await;
        let submit=w.update(cx,|_,win,app|{
            let handled=win.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit {position:at}),app);
            win.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Ended),app);
            handled
        })?;
        let lease=panel.update(cx,|p,_,_|(p.jobs.intaking,p.screen.clone(),p.session.is_visible(),p.restricted()))?;
        anyhow::ensure!(lease.0,"GPUI drop rejected in pass {pass}: bounds={bounds:?} propagate={} screen={:?} visible={} restricted={}",
            submit.propagate,lease.1,lease.2,lease.3);
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(2);
        loop {
            let done=panel.update(cx,|p,_,cx|{
                if p.finish_work(){p.save_if_changed(false);cx.notify();}
                !p.jobs.intaking
            })?;
            if done{break;}
            anyhow::ensure!(std::time::Instant::now()<deadline,"drop worker did not complete");
            cx.background_executor().timer(std::time::Duration::from_millis(10)).await;
        }
        let count=panel.update(cx,|p,_,_|{
            assert!(!p.jobs.busy && p.jobs.pending.is_none(),"dropping never launches an item");
            p.store.selected_group().unwrap().items.len()
        })?;
        anyhow::ensure!(count==1,"drop must not add duplicates or missing paths");
        let correct_toast=if pass==0{"已添加 1 项"}else{"已添加 0 项"};
        ensure!(panel.update(cx,|p,_,_|p.toast.as_ref().is_some_and(|t|t.text.starts_with(correct_toast) && t.deadline().is_some()))?,
            "drop did not produce real transient feedback in pass {pass}");
    }
    idle_toast(panel,cx,"已添加 0 项").await?;
    Ok(group)
}

pub async fn exercise(main:Workbench,panel:Panel,cx:&mut AsyncApp,root:&Path,peer:u64)->Result<Reopen>{
    let mut badge=Badge::new(cx).await?;
    let probe=PackageControls::default();
    panel.update(cx,|p,_,_|p.package_controls=Some(probe.clone()))?;
    badge.configure(true,None,false);
    badge.paint(cx).await?;
    wait(cx,Duration::from_millis(100)).await;
    badge.validate_native()?;
    let icon=badge.check_hwnd();
    let (x,y)=center(icon)?;
    let prior=placement(icon)?.0;
    let launcher=panel.update(cx,|p,_,_|p.native_window.unwrap())?;
    down(icon,(x,y),false)?;
    up(icon,(x+9,y),false)?;
    badge.dispatch_pending(panel,cx)?;
    let position=panel.update(cx,|p,_,_|p.store.settings().summon.desktop_entry_position)?
        .context("drag not recognized")?;
    badge.configure(true,Some(position),false);
    badge.paint(cx).await?;
    ensure!(placement(icon)?.0!=prior && !visible(launcher),"drag did not just move the badge");
    click(icon,center(icon)?,true)?;
    badge.dispatch_pending(panel,cx)?;
    badge.paint(cx).await?;
    ensure!(badge.menu_visible() && !visible(launcher),"right click should only show its own menu");
    click(icon,center(icon)?,true)?;
    badge.dispatch_pending(panel,cx)?;
    badge.paint(cx).await?;
    ensure!(!badge.menu_visible(),"right click did not close the badge menu");

    let launcher=check_destination(&mut badge,panel,main,cx,peer).await?;
    let drop_group=check_file_drop(panel,cx,root).await?;
    let (kept,removed,source)=check_removal(&mut badge,panel,cx,launcher,root,&probe).await?;
    check_reorder(&mut badge,panel,cx,launcher,peer,&kept).await?;
    check_pin(&mut badge,panel,cx,launcher,peer,&probe).await?;

    // The extra pin/foreground tests must not consume the old Ctrl contract.
    badge_click(&mut badge,panel,cx)?;
    panel.update(cx,|p,_,cx|{
        let at=Instant::now();
        assert!(!p.observe_blur_modifier(false,true));
        assert!(p.waiting_for_ctrl_release() && p.session.is_visible());
        assert!(!p.advance_ctrl_release(false,false,at));
        assert!(p.session.is_visible(),"keep the drop target through release handoff");
        assert!(p.advance_ctrl_release(false,false,at+Duration::from_millis(120)));
        assert!(!p.waiting_for_ctrl_release() && !p.session.is_visible());
        cx.notify();
    })?;
    let paths=panel.update(cx,|p,_,_|p.store.paths().unwrap().clone())?;
    Ok(Reopen{paths,drop_group,removed,kept,source,position,stale_blur:probe.stale_blur_count()})
}
