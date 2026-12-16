// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! A native notification icon with a real USER32 pump and a bounded menu lifecycle.
//! Shell callbacks (sent or posted) enter one window procedure. It returns before
//! presenting a modal menu, so it never holds Explorer inside our menu loop.

use std::{cell::Cell, sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU8,Ordering},mpsc::{Receiver,Sender,channel}}};

use std::time::{Duration, Instant};

use rolan_platform::{TrayCommand,TrayIcon,tray::{TrayProtocol,TrayRegistration}};
use windows::Win32::Foundation::{HWND,LPARAM,LRESULT,POINT,RECT,WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL,MonitorFromPoint};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::{
    NIF_ICON,NIF_INFO,NIF_MESSAGE,NIF_SHOWTIP,NIF_TIP,NIM_ADD,NIM_DELETE,NIM_MODIFY,
    NIM_SETFOCUS,NIM_SETVERSION,NIN_SELECT,NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW,NOTIFYICONIDENTIFIER,Shell_NotifyIconGetRect,Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW,CREATESTRUCTW,CreatePopupMenu,CreateWindowExW,DefWindowProcW,DestroyMenu,
    DestroyWindow,DispatchMessageW,EndMenu,GWLP_USERDATA,GetCursorPos,GetMessageW,
    GetSystemMetrics,GetWindowLongPtrW,HMENU,IDI_APPLICATION,KillTimer,LoadIconW,MF_GRAYED,
    MF_STRING,MSG,PostMessageW,PostQuitMessage,RegisterClassW,RegisterWindowMessageW,
    SM_MENUDROPALIGNMENT,SetForegroundWindow,SetTimer,SetWindowLongPtrW,TPM_BOTTOMALIGN,
    TPM_LEFTALIGN,TPM_NONOTIFY,TPM_RETURNCMD,TPM_RIGHTALIGN,TPM_RIGHTBUTTON,TPMPARAMS,
    TrackPopupMenuEx,TranslateMessage,WINDOW_EX_STYLE,WM_APP,WM_CONTEXTMENU,WM_DISPLAYCHANGE,
    WM_LBUTTONDBLCLK,WM_LBUTTONDOWN,WM_LBUTTONUP,WM_NCCREATE,WM_NCDESTROY,WM_NULL,
    WM_POWERBROADCAST,WM_RBUTTONUP,WM_SETTINGCHANGE,WM_TIMER,WNDCLASSW,WS_POPUP,
};
use windows::core::PCWSTR;
use crate::util::WideString;

// Keep the icon/window identity stable across Explorer restarts and upgrades.
#[doc(hidden)]
pub const TRAY_CALLBACK_MESSAGE:u32=WM_APP+10;
#[doc(hidden)]
pub const TRAY_ICON_ID:u32=1;
// The SDK's shellapi.h exposes NIN_KEYSELECT as the macro NIN_SELECT | NINF_KEY.
#[doc(hidden)]
pub const TRAY_KEY_SELECT:u32=NIN_SELECT|0x1;
const REBUILD:u32=WM_APP+11;
const QUIT:u32=WM_APP+12;
const NOTIFY:u32=WM_APP+13;
const SHOW_MENU:u32=WM_APP+15;
const MENU_ID_BASE:usize=100;
const LEFT_CLICK_TIMER:usize=1;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Anchor { Cursor, Icon(Option<(i32,i32)>) }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Intent { Mouse(LeftEvent), Keyboard, Context(Anchor) }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum LeftEvent { Down, Up, Select, Double }

fn unpack_point(value:usize)->(i32,i32){(value as i16 as i32,(value>>16) as i16 as i32)}
fn decode(protocol:TrayProtocol,w:usize,l:isize)->Option<Intent>{
    use Intent::*;
    let event = match protocol {
        TrayProtocol::Version4 if (l as u32>>16)==TRAY_ICON_ID=>l as u32 & 0xffff,
        TrayProtocol::Legacy if w==TRAY_ICON_ID as usize=>l as u32,
        _=>return None,
    };
    let v4 = protocol==TrayProtocol::Version4;
    match event {
        WM_LBUTTONDOWN => Some(Mouse(LeftEvent::Down)),
        WM_LBUTTONUP => Some(Mouse(LeftEvent::Up)),
        WM_LBUTTONDBLCLK => Some(Mouse(LeftEvent::Double)),
        NIN_SELECT if v4 => Some(Mouse(LeftEvent::Select)),
        TRAY_KEY_SELECT if v4 => Some(Keyboard),
        WM_CONTEXTMENU if v4 => {
            let hint=unpack_point(w);
            Some(Context(Anchor::Icon((hint!=(-1,-1)).then_some(hint))))
        }
        WM_RBUTTONUP if !v4 => Some(Context(Anchor::Cursor)),
        _=>None,
    }
}

// Explorer decides whether the second press is a double (time AND position).
// Version 4 may send both raw up and NIN_SELECT, in either order. Keep them
// in one press, never infer a double from two semantic selection callbacks.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
enum LeftPhase {
    #[default]
    Idle,
    Down,
    SelectedDown,
    Released,
    SuppressTail,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum LeftEffect { None, Candidate, RawRelease, ConfirmRaw, Double }
impl LeftPhase {
    fn advance(self,event:LeftEvent,timer_armed:bool)->(Self,LeftEffect){
        use LeftEvent as Event;
        use LeftEffect as Effect;
        match (self,event) {
            (_,Event::Down)=>(Self::Down,Effect::None),
            (Self::SuppressTail,_)=>(self,Effect::None),
            (_,Event::Double)=>(Self::SuppressTail,Effect::Double),
            (Self::Released,Event::Up|Event::Select)|(Self::SelectedDown,Event::Select)=>(self,Effect::None),
            (Self::SelectedDown,Event::Up)=>(Self::Released,Effect::ConfirmRaw),
            (Self::Down,Event::Up)=>(Self::Released,Effect::RawRelease),
            (Self::Down,Event::Select) if !timer_armed=>(Self::SelectedDown,Effect::Candidate),
            (Self::Down,Event::Select)=>(self,Effect::None),
            (Self::Idle,Event::Up|Event::Select)=>(self,Effect::Candidate),
        }
    }
}

#[derive(Clone,Copy)]
struct PendingClick { deadline:Instant, raw_release:bool }

fn negotiated(added:bool,modified:bool,prior:Option<TrayProtocol>,v4:impl FnOnce()->bool)->Option<TrayProtocol>{
    if !added && !modified{return None;}
    // MODIFY can refresh an existing icon (e.g. a DPI TaskbarCreated); an
    // unsuccessful handshake must not reinterpret its existing callback ABI.
    Some(if v4(){TrayProtocol::Version4}else if added{TrayProtocol::Legacy}else{prior.unwrap_or(TrayProtocol::Legacy)})
}

struct Shared {
    commands:Mutex<Vec<TrayCommand>>,
    notifications:Mutex<Vec<(String,String)>>,
    ready:AtomicBool,
    protocol:AtomicU8,
    availability:Mutex<rolan_platform::tray::Availability>,
}
impl Shared {
    fn mode(&self)->Option<TrayProtocol>{
        match self.protocol.load(Ordering::Acquire){
            4=>Some(TrayProtocol::Version4),1=>Some(TrayProtocol::Legacy),_=>None,
        }
    }
    fn push(&self,command:TrayCommand){
        if let Ok(mut queue)=self.commands.lock(){queue.push(command);crate::wake();}
    }
}

pub struct WindowsTray {
    shared:Arc<Shared>,
    hwnd:Arc<Mutex<isize>>,
    control:Sender<Control>,
    worker:Option<std::thread::JoinHandle<()>>,
}
enum Control { Install, Remove }
impl Default for WindowsTray {
    fn default()->Self{Self::new()}
}
impl WindowsTray {
    pub fn new()->Self{
        let shared=Arc::new(Shared{
            commands:Mutex::new(vec![]),notifications:Mutex::new(vec![]),
            ready:AtomicBool::new(false),protocol:AtomicU8::new(0),availability:Mutex::default(),
        });
        let (tx,rx)=channel();
        let hwnd=Arc::new(Mutex::new(0));
        let (thread_shared,thread_hwnd)=(shared.clone(),hwnd.clone());
        let worker=std::thread::Builder::new().name("rolan-tray".into())
            .spawn(move||run(thread_shared,thread_hwnd,rx)).ok();
        for _ in 0..200{
            if shared.ready.load(Ordering::Acquire){break;}
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Self{shared,hwnd,control:tx,worker}
    }
    fn post(&self,msg:u32){
        let raw=*self.hwnd.lock().unwrap_or_else(|e|e.into_inner());
        if raw!=0{post(HWND(raw as *mut _),msg);}
    }
}
impl Drop for WindowsTray {
    fn drop(&mut self){
        self.remove();
        self.post(QUIT);
        if let Some(worker)=self.worker.take(){let _=worker.join();}
    }
}
impl TrayIcon for WindowsTray {
    fn shell_registration(&self)->Option<TrayRegistration>{
        let protocol=self.shared.mode()?;
        let raw=*self.hwnd.lock().ok()?;
        (raw!=0).then_some(TrayRegistration{hwnd:raw as u64,protocol})
    }
    fn set_availability(&self,state:rolan_platform::tray::Availability){
        if let Ok(mut p)=self.shared.availability.lock(){*p=state;}
    }
    fn install(&mut self)->anyhow::Result<()>{
        anyhow::ensure!(self.shared.ready.load(Ordering::Acquire),"托盘消息窗口未就绪");
        self.control.send(Control::Install).map_err(|_|anyhow::anyhow!("托盘线程已退出"))?;
        self.post(REBUILD);
        Ok(())
    }
    fn remove(&mut self){
        let _=self.control.send(Control::Remove);
        self.post(REBUILD);
    }
    fn notify(&self,title:&str,body:&str){
        if let Ok(mut pending)=self.shared.notifications.lock(){pending.push((title.into(),body.into()));}
        self.post(NOTIFY);
    }
    fn poll_commands(&mut self)->Vec<TrayCommand>{
        std::mem::take(&mut *self.shared.commands.lock().unwrap_or_else(|e|e.into_inner()))
    }
}

fn post(hwnd:HWND,msg:u32){
    // SAFETY: the handle is this service's existing owner. No pointer crosses the queue.
    unsafe{let _=PostMessageW(Some(hwnd),msg,WPARAM(0),LPARAM(0));}
}
fn run(shared:Arc<Shared>,slot:Arc<Mutex<isize>>,control:Receiver<Control>){
    let taskbar=WideString::new("TaskbarCreated");
    let state=Box::new(WindowState{
        shared,control,taskbar_created:unsafe{RegisterWindowMessageW(taskbar.as_pcwstr())},
        wake:crate::single_instance::wake_message_id(),want_icon:Cell::new(false),
        menu_open:Cell::new(false),pending_menu:Cell::new(None),closing:Cell::new(false),
        left_phase:Cell::default(),pending_click:Cell::new(None),
    });
    let Some(hwnd)=create_window(&state)else{tracing::error!("创建托盘消息窗口失败");return;};
    *slot.lock().unwrap_or_else(|e|e.into_inner())=hwnd.0 as isize;
    state.shared.ready.store(true,Ordering::Release);
    let mut msg=MSG::default();
    // SAFETY: MSG stays local to this thread; dispatch both user/shell events
    // and messages the native popup's modal loop needs.
    unsafe{
        while !state.closing.get() && GetMessageW(&mut msg,None,0,0).0>0 {
            let _=TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    state.shared.ready.store(false,Ordering::Release);
    state.shared.protocol.store(0,Ordering::Release);
    delete_icon(hwnd);
    // SAFETY: the owning thread destroys the HWND before dropping its state.
    unsafe{let _=DestroyWindow(hwnd);}
    *slot.lock().unwrap_or_else(|e|e.into_inner())=0;
}

struct WindowState {
    shared:Arc<Shared>,
    control:Receiver<Control>,
    taskbar_created:u32,
    wake:Option<u32>,
    want_icon:Cell<bool>,
    menu_open:Cell<bool>,
    pending_menu:Cell<Option<Anchor>>,
    closing:Cell<bool>,
    left_phase:Cell<LeftPhase>,
    pending_click:Cell<Option<PendingClick>>,
}
impl WindowState {
    fn take_click(&self,hwnd:HWND)->Option<PendingClick>{
        let pending=self.pending_click.take()?;
        // SAFETY: this is our own timer on the dedicated tray HWND.
        unsafe{let _=KillTimer(Some(hwnd),LEFT_CLICK_TIMER);}
        Some(pending)
    }
    fn cancel_click(&self,hwnd:HWND){
        let pending=self.take_click(hwnd).is_some();
        if pending || self.left_phase.get()!=LeftPhase::Idle{
            self.left_phase.set(LeftPhase::SuppressTail);
        }
    }
    fn arm_click(&self,hwnd:HWND,raw_release:bool){
        if self.pending_click.get().is_some(){return;}
        // Start from the first completed click. No polling, sleeping or menu
        // work in the Shell callback. Read the user's current system setting.
        let delay=unsafe{GetDoubleClickTime()};
        let deadline=Instant::now()+Duration::from_millis(u64::from(delay));
        if unsafe{SetTimer(Some(hwnd),LEFT_CLICK_TIMER,delay,None)}!=0{
            self.pending_click.set(Some(PendingClick{deadline,raw_release}));
        }else{
            // Firing immediately on failure could execute both click actions.
            tracing::warn!("无法预约托盘单击");
        }
    }
    fn note_raw_release(&self){
        if let Some(mut pending)=self.pending_click.get(){
            pending.raw_release=true;
            self.pending_click.set(Some(pending));
        }
    }
    fn on_left(&self,hwnd:HWND,event:LeftEvent){
        let pending=self.pending_click.get();
        let (phase,effect)=self.left_phase.get().advance(event,pending.is_some());
        self.left_phase.set(phase);
        match effect {
            LeftEffect::None=>{},
            LeftEffect::Candidate=>self.arm_click(hwnd,false),
            LeftEffect::ConfirmRaw=>self.note_raw_release(),
            LeftEffect::RawRelease=>{
                if pending.is_some_and(|click|click.raw_release){
                    // A new down/up with no WM_LBUTTONDBLCLK is a separate
                    // click, even within the time limit (e.g. outside its rect).
                    let _=self.take_click(hwnd);
                    self.shared.push(TrayCommand::Toggle);
                }
                self.note_raw_release();
                self.arm_click(hwnd,true);
            }
            LeftEffect::Double=>{
                // The second down is WM_LBUTTONDBLCLK. Its up and trailing
                // NIN_SELECT(s) cannot resurrect a single, even after a hold.
                let _=self.take_click(hwnd);
                self.shared.push(TrayCommand::DoubleClick);
            }
        }
    }
    fn on_click_timer(&self,hwnd:HWND){
        let Some(pending)=self.pending_click.get()else{return;};
        let remaining=pending.deadline.saturating_duration_since(Instant::now());
        // KillTimer cannot recall already queued WM_TIMERs. A stale (or
        // early) message must not commit a newly armed click ahead of time.
        if !remaining.is_zero(){
            let delay=remaining.as_nanos().div_ceil(1_000_000) as u32;
            if unsafe{SetTimer(Some(hwnd),LEFT_CLICK_TIMER,delay,None)}==0{
                let _=self.take_click(hwnd);
            }
        }else{
            let _=self.take_click(hwnd);
            if self.shared.mode().is_some() && !self.menu_open.get() && self.pending_menu.get().is_none(){
                self.shared.push(TrayCommand::Toggle);
            }
        }
    }
    fn cancel_menu(&self){
        self.pending_menu.set(None);
        // SAFETY: invoked only on the native menu owner thread, for its own popup.
        if self.menu_open.get(){unsafe{let _=EndMenu();}}
    }
    fn add(&self,hwnd:HWND){
        self.cancel_click(hwnd);
        self.cancel_menu();
        let protocol=add_icon(hwnd,self.shared.mode());
        self.shared.protocol.store(protocol.map_or(0,|v|v as u8),Ordering::Release);
        self.shared.push(TrayCommand::Presence(protocol.is_some()));
    }
    fn on_message(&self,hwnd:HWND,msg:u32,w:WPARAM,l:LPARAM)->Option<LRESULT>{
        if self.closing.get(){return None;}
        if Some(msg)==self.wake{
            self.shared.push(TrayCommand::Workbench);
            return Some(LRESULT(0));
        }
        if msg==self.taskbar_created && msg!=0 {
            if self.want_icon.get(){self.add(hwnd);}
            return Some(LRESULT(0));
        }
        match msg {
            WM_DISPLAYCHANGE|WM_SETTINGCHANGE|WM_POWERBROADCAST=>self.shared.push(TrayCommand::Refresh),
            REBUILD=>{
                while let Ok(control)=self.control.try_recv(){
                    match control{
                        Control::Install=>{self.want_icon.set(true);self.add(hwnd);}
                        Control::Remove=>{
                            self.want_icon.set(false);
                            self.shared.protocol.store(0,Ordering::Release);
                            self.cancel_click(hwnd);self.cancel_menu();delete_icon(hwnd);
                        }
                    }
                }
            }
            NOTIFY=>{
                let pending=self.shared.notifications.lock().map(|mut q|std::mem::take(&mut *q)).unwrap_or_default();
                if self.shared.mode().is_some(){
                    for (title,body) in pending {show_balloon(hwnd,&title,&body);}
                }
            }
            QUIT=>{
                self.closing.set(true);
                self.cancel_click(hwnd);
                self.cancel_menu();
                // SAFETY: ends this dedicated thread's GetMessageW loop.
                unsafe{PostQuitMessage(0);}
            }
            TRAY_CALLBACK_MESSAGE=>{
                if !self.menu_open.get() && self.pending_menu.get().is_none(){
                    if let Some(event)=self.shared.mode().and_then(|v|decode(v,w.0,l.0)){
                        match event {
                            Intent::Keyboard=>self.shared.push(TrayCommand::Toggle),
                            Intent::Mouse(event)=>self.on_left(hwnd,event),
                            Intent::Context(anchor)=>{
                                self.cancel_click(hwnd);
                                self.pending_menu.set(Some(anchor));
                                // A Shell SendMessage must not hold Explorer while
                                // TrackPopupMenuEx runs its separate modal loop.
                                post(hwnd,SHOW_MENU);
                            }
                        }
                    }
                }
            }
            WM_TIMER if w.0==LEFT_CLICK_TIMER=>self.on_click_timer(hwnd),
            SHOW_MENU=>{
                if let Some(anchor)=self.pending_menu.take().filter(|_|self.shared.mode().is_some()){
                    self.menu_open.set(true);
                    let selected=show_context_menu(hwnd,&self.shared,anchor);
                    self.menu_open.set(false);
                    if !self.closing.get() && self.shared.mode().is_some(){
                        if let Some(command)=selected {
                            self.shared.push(command);
                        }else{
                            // SAFETY: we only return focus to our own registered icon.
                            unsafe{let _=Shell_NotifyIconW(NIM_SETFOCUS,&base_icon_data(hwnd));}
                        }
                    }
                }
            }
            _=>return None,
        }
        Some(LRESULT(0))
    }
}

fn base_icon_data(hwnd:HWND)->NOTIFYICONDATAW{
    NOTIFYICONDATAW{cbSize:std::mem::size_of::<NOTIFYICONDATAW>() as u32,hWnd:hwnd,uID:TRAY_ICON_ID,..Default::default()}
}
fn add_icon(hwnd:HWND,prior:Option<TrayProtocol>)->Option<TrayProtocol>{
    let mut data=base_icon_data(hwnd);
    data.uFlags=NIF_ICON|NIF_MESSAGE|NIF_TIP|NIF_SHOWTIP;
    data.uCallbackMessage=TRAY_CALLBACK_MESSAGE;
    // SAFETY: LoadImage/LoadIcon return shared icons; do not destroy them.
    data.hIcon=unsafe {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::{HiDpi::GetDpiForSystem,WindowsAndMessaging::{HICON,IMAGE_ICON,LR_SHARED,LoadImageW}};
        let n=rolan_platform::tray::tray_icon_size(GetDpiForSystem() as f32/96.) as i32;
        GetModuleHandleW(None).ok().and_then(|m|LoadImageW(Some(m.into()),PCWSTR(1usize as *const u16),
            IMAGE_ICON,n,n,LR_SHARED).ok()).map(|h|HICON(h.0))
            .or_else(||LoadIconW(None,IDI_APPLICATION).ok()).unwrap_or_default()
    };
    let tip=WideString::new("PA Work Tools");
    let len=tip.as_slice().len().min(data.szTip.len());
    data.szTip[..len].copy_from_slice(&tip.as_slice()[..len]);
    // SAFETY: the data identifies the same owned icon for ADD/MODIFY and version.
    unsafe{
        let added=Shell_NotifyIconW(NIM_ADD,&data).as_bool();
        let modified=!added && Shell_NotifyIconW(NIM_MODIFY,&data).as_bool();
        negotiated(added,modified,prior,||{
            data.Anonymous.uVersion=NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION,&data).as_bool()
        })
    }
}
fn delete_icon(hwnd:HWND){
    unsafe{let _=Shell_NotifyIconW(NIM_DELETE,&base_icon_data(hwnd));}
}
fn show_balloon(hwnd:HWND,title:&str,body:&str){
    let mut data=base_icon_data(hwnd);
    data.uFlags=NIF_INFO;
    let title=WideString::new(title);
    let body=WideString::new(body);
    let t=title.as_slice().len().min(data.szInfoTitle.len());
    let b=body.as_slice().len().min(data.szInfo.len());
    data.szInfoTitle[..t].copy_from_slice(&title.as_slice()[..t]);
    data.szInfo[..b].copy_from_slice(&body.as_slice()[..b]);
    unsafe{let _=Shell_NotifyIconW(NIM_MODIFY,&data);}
}

fn menu_placement(hwnd:HWND,anchor:Anchor)->Option<(POINT,Option<RECT>)>{
    let id=NOTIFYICONIDENTIFIER{cbSize:std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd:hwnd,uID:TRAY_ICON_ID,..Default::default()};
    // Shell rect handles keyboard invocations, overflow and reoriented taskbars.
    let icon=unsafe{Shell_NotifyIconGetRect(&id).ok()}
        .filter(|r|r.left<r.right && r.top<r.bottom);
    if let Anchor::Icon(hint)=anchor{
        if let Some(r)=icon {
            return Some((POINT{x:r.left+(r.right-r.left)/2,y:r.top},Some(r)));
        }
        // Some Shell variants provide a physical screen point. Only use it
        // as a fallback, as WM_CONTEXTMENU may carry no usable coordinate.
        if let Some((x,y))=hint.filter(|p|*p!=(0,0)){
            let point=POINT{x,y};
            if !unsafe{MonitorFromPoint(point,MONITOR_DEFAULTTONULL)}.is_invalid(){
                return Some((point,None));
            }
        }
    }
    let mut p=POINT::default();
    unsafe{GetCursorPos(&mut p).ok()?;}
    Some((p,icon))
}
struct NativeMenu(HMENU);
impl Drop for NativeMenu{fn drop(&mut self){unsafe{let _=DestroyMenu(self.0);}}}
fn show_context_menu(hwnd:HWND,shared:&Shared,anchor:Anchor)->Option<TrayCommand>{
    let state=*shared.availability.lock().ok()?;
    let (point,exclude)=menu_placement(hwnd,anchor)?;
    // SAFETY: this thread owns menu and HWND for the whole modal call. Never
    // hold a tray mutex while USER32 dispatches its nested menu messages.
    let menu=NativeMenu(unsafe{CreatePopupMenu().ok()?});
    for (index,command) in TrayCommand::MENU.iter().enumerate(){
        let (label,enabled)=state.menu(*command);
        let text=WideString::new(&label);
        let flags=if enabled{MF_STRING}else{MF_STRING|MF_GRAYED};
        unsafe{AppendMenuW(menu.0,flags,MENU_ID_BASE+index,text.as_pcwstr()).ok()?;}
    }
    let exclude=exclude.map(|r|TPMPARAMS{cbSize:std::mem::size_of::<TPMPARAMS>() as u32,rcExclude:r});
    let id=unsafe{
        let alignment=if GetSystemMetrics(SM_MENUDROPALIGNMENT)!=0{TPM_RIGHTALIGN}else{TPM_LEFTALIGN};
        let _=SetForegroundWindow(hwnd);
        let flags=alignment|TPM_BOTTOMALIGN|TPM_RIGHTBUTTON|TPM_RETURNCMD|TPM_NONOTIFY;
        TrackPopupMenuEx(menu.0,flags.0,point.x,point.y,hwnd,exclude.as_ref().map(|r|r as *const _)).0 as usize
    };
    // Required for tray popups so that the next invocation isn't dismissed immediately.
    post(hwnd,WM_NULL);
    let command=*TrayCommand::MENU.get(id.checked_sub(MENU_ID_BASE)?)?;
    shared.availability.lock().ok()?.menu(command).1.then_some(command)
}

fn create_window(state:&WindowState)->Option<HWND>{
    let name=WideString::new("RolanTrayWindow");
    let class=WNDCLASSW{lpfnWndProc:Some(wnd_proc),lpszClassName:name.as_pcwstr(),..Default::default()};
    // SAFETY: the box is held by the window thread until after DestroyWindow.
    // A hidden top-level window, not HWND_MESSAGE, receives TaskbarCreated.
    unsafe {
        RegisterClassW(&class);
        CreateWindowExW(WINDOW_EX_STYLE(0),name.as_pcwstr(),PCWSTR::null(),WS_POPUP,
            0,0,0,0,None,None,None,Some((state as *const WindowState).cast())).ok()
    }
}
unsafe extern "system" fn wnd_proc(hwnd:HWND,msg:u32,w:WPARAM,l:LPARAM)->LRESULT{
    // SAFETY: only WM_NCCREATE publishes the stable pointer passed by our
    // CreateWindowExW, and WM_NCDESTROY clears it. No &mut/lock across USER32.
    unsafe{
        if msg==WM_NCCREATE{
            let cs=&*(l.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd,GWLP_USERDATA,cs.lpCreateParams as isize);
        }
        if msg==WM_NCDESTROY{
            SetWindowLongPtrW(hwnd,GWLP_USERDATA,0);
        }else if let Some(state)=(GetWindowLongPtrW(hwnd,GWLP_USERDATA) as *const WindowState).as_ref(){
            if let Some(result)=state.on_message(hwnd,msg,w,l){return result;}
        }
        DefWindowProcW(hwnd,msg,w,l)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn v4(msg:u32)->isize{((TRAY_ICON_ID<<16)|msg) as isize}
    fn point(x:i16,y:i16)->usize{(x as u16 as usize)|((y as u16 as usize)<<16)}
    #[test]
    fn version4_decodes_distinct_mouse_and_keyboard_events_and_signed_points(){
        use TrayProtocol::Version4 as Mode;
        assert_eq!(decode(Mode,point(-1420,42),v4(WM_CONTEXTMENU)),Some(Intent::Context(Anchor::Icon(Some((-1420,42))))));
        assert_eq!(decode(Mode,point(-1,-1),v4(WM_CONTEXTMENU)),Some(Intent::Context(Anchor::Icon(None))));
        assert_eq!(decode(Mode,0,v4(WM_RBUTTONUP)),None);
        assert_eq!(decode(Mode,0,v4(WM_LBUTTONDOWN)),Some(Intent::Mouse(LeftEvent::Down)));
        assert_eq!(decode(Mode,0,v4(WM_LBUTTONUP)),Some(Intent::Mouse(LeftEvent::Up)));
        assert_eq!(decode(Mode,0,v4(WM_LBUTTONDBLCLK)),Some(Intent::Mouse(LeftEvent::Double)));
        assert_eq!(decode(Mode,0,v4(NIN_SELECT)),Some(Intent::Mouse(LeftEvent::Select)));
        assert_eq!(decode(Mode,0,v4(TRAY_KEY_SELECT)),Some(Intent::Keyboard));
        assert_eq!(decode(Mode,0,WM_CONTEXTMENU as isize),None);
    }
    #[test]
    fn unrecognized_version_falls_back_without_double_menu_or_fake_presence(){
        assert_eq!(negotiated(false,false,None,||panic!("must not negotiate an absent icon")),None);
        assert_eq!(negotiated(true,false,None,||true),Some(TrayProtocol::Version4));
        assert_eq!(negotiated(false,true,Some(TrayProtocol::Version4),||false),Some(TrayProtocol::Version4));
        let mode=negotiated(true,false,Some(TrayProtocol::Version4),||false).unwrap();
        assert_eq!(decode(mode,1,WM_RBUTTONUP as isize),Some(Intent::Context(Anchor::Cursor)));
        assert_eq!(decode(mode,1,WM_LBUTTONDOWN as isize),Some(Intent::Mouse(LeftEvent::Down)));
        assert_eq!(decode(mode,1,WM_LBUTTONUP as isize),Some(Intent::Mouse(LeftEvent::Up)));
        assert_eq!(decode(mode,1,WM_LBUTTONDBLCLK as isize),Some(Intent::Mouse(LeftEvent::Double)));
        assert_eq!(decode(mode,1,v4(WM_LBUTTONDBLCLK)),None);
        assert_eq!(decode(mode,1,WM_CONTEXTMENU as isize),None);
        assert_eq!(decode(mode,1,v4(WM_RBUTTONUP)),None);
        assert_eq!(decode(mode,2,WM_RBUTTONUP as isize),None);
    }
    #[test]
    fn mouse_gesture_coalesces_v4_orders_and_swallows_double_tail_until_new_press(){
        use LeftEvent as Event;
        use LeftEffect as Effect;
        use LeftPhase as Phase;
        assert_eq!(Phase::Idle.advance(Event::Select,false),(Phase::Idle,Effect::Candidate));
        assert_eq!(Phase::Idle.advance(Event::Down,false),(Phase::Down,Effect::None));
        assert_eq!(Phase::Down.advance(Event::Select,false),(Phase::SelectedDown,Effect::Candidate));
        assert_eq!(Phase::SelectedDown.advance(Event::Up,true),(Phase::Released,Effect::ConfirmRaw));
        assert_eq!(Phase::Down.advance(Event::Up,false),(Phase::Released,Effect::RawRelease));
        assert_eq!(Phase::Released.advance(Event::Select,true),(Phase::Released,Effect::None));
        assert_eq!(Phase::Released.advance(Event::Double,true),(Phase::SuppressTail,Effect::Double));
        for event in [Event::Up,Event::Select,Event::Double]{
            assert_eq!(Phase::SuppressTail.advance(event,false),(Phase::SuppressTail,Effect::None));
        }
        assert_eq!(Phase::SuppressTail.advance(Event::Down,false),(Phase::Down,Effect::None));
    }
    #[test]
    fn tray_lifecycle_accepts_commands_and_tears_down(){
        let mut tray=WindowsTray::new();
        tray.install().expect("托盘消息线程未启动");
        tray.notify("Rolan","测试气泡");
        tray.remove();
    }
}
