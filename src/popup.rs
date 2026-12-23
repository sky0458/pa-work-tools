//! Narrow per-HWND adaptation for GPUI's Windows popup styles. No hooks on
//! other windows, no pointer to application state, and no synthetic OS input.
use anyhow::{ensure, Result};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ScreenToClient,
    System::Threading::GetCurrentThreadId,
    UI::{Controls::WM_MOUSELEAVE,HiDpi::GetDpiForWindow,
         Input::KeyboardAndMouse::{TrackMouseEvent, TRACKMOUSEEVENT, TME_CANCEL, TME_LEAVE, VK_MENU, VK_LMENU, VK_RMENU}, Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass},
         WindowsAndMessaging::*},
};

#[derive(Clone,Copy,PartialEq,Eq)]
#[repr(usize)]
pub enum Role{ Controller=1, Launcher=2, Ball=3, Sessions=4 }
const TRACKING:usize=1<<8;
const TRACK_FALLBACK:usize=1<<9;
const POINTER_BITS:usize=TRACKING|TRACK_FALLBACK;
fn hover_area(role:usize)->Option<crate::floating::HoverArea>{
    match role & !POINTER_BITS {
        n if n==Role::Ball as usize=>Some(crate::floating::HoverArea::Ball),
        n if n==Role::Sessions as usize=>Some(crate::floating::HoverArea::Sessions),
        _=>None,
    }
}
const ID:usize=0x5041_574b;

fn resize_hit(r:RECT,x:i32,y:i32,edge:i32)->Option<u32>{
    if x<r.left||x>=r.right||y<r.top||y>=r.bottom{return None;}
    let left=x-r.left<edge;
    let right=r.right-x<=edge;
    let top=y-r.top<edge;
    let bottom=r.bottom-y<=edge;
    Some(match (left,right,top,bottom){
        (true,_,true,_)=>HTTOPLEFT,
        (true,_,_,true)=>HTBOTTOMLEFT,
        (_,true,true,_)=>HTTOPRIGHT,
        (_,true,_,true)=>HTBOTTOMRIGHT,
        (true,_,_,_)=>HTLEFT,
        (_,true,_,_)=>HTRIGHT,
        (_,_,true,_)=>HTTOP,
        (_,_,_,true)=>HTBOTTOM,
        _=>return None,
    })
}
fn point(l:isize)->(i32,i32){(l as i16 as i32,(l>>16) as i16 as i32)}
unsafe extern "system" fn popup_proc(hwnd:HWND,msg:u32,w:usize,l:isize,id:usize,role:usize)->isize{
    // SAFETY: comctl32 supplies this live HWND on its owning UI thread. No
    // heap/ref data is stored in the subclass, so WM_NCDESTROY cannot race it.
    unsafe{
        if msg==WM_NCDESTROY{
            if role==Role::Launcher as usize{
                rolan_ui::window::clear_caption(hwnd as u64);
                rolan_ui::window::interrupt_reorder(hwnd as u64);
            }
            RemoveWindowSubclass(hwnd,Some(popup_proc),id);
        }else if role==Role::Launcher as usize{
            match msg {
                // No menu bar on this borderless launcher. A bare Alt
                // release should not start a modal system menu loop.
                WM_SYSCOMMAND if w & 0xfff0 == SC_KEYMENU as usize && l == 0 => {
                    rolan_ui::window::interrupt_reorder(hwnd as u64);
                    return 0;
                }
                WM_SYSKEYUP | WM_KEYUP if matches!(w as u16, VK_MENU | VK_LMENU | VK_RMENU) => {
                    if rolan_ui::window::interrupt_reorder(hwnd as u64) {
                        crate::startup_trace::mark("rolan-cancel-alt-up");
                    }
                }
                WM_CAPTURECHANGED => {
                    if rolan_ui::window::reorder_capture_changed(hwnd as u64, l as u64) {
                        crate::startup_trace::mark("rolan-cancel-capture-changed");
                    }
                }
                WM_CANCELMODE | WM_KILLFOCUS | WM_ENTERSIZEMOVE | WM_EXITSIZEMOVE => {
                    if rolan_ui::window::interrupt_reorder(hwnd as u64) {
                        crate::startup_trace::mark("rolan-cancel-window-interruption");
                    }
                }
                crate::qualify_wake::RELEASE_CAPTURE if w == 0 && l == 0 && crate::startup_trace::ci_enabled() => {
                    if rolan_platform_windows::window_control::launcher_owns_capture(hwnd as u64) {
                        rolan_platform_windows::window_control::release_launcher_capture(hwnd as u64);
                        return 1;
                    }
                }
                WM_SHOWWINDOW => {
                    if w == 0 { rolan_ui::window::interrupt_reorder(hwnd as u64); }
                    crate::startup_trace::mark(if w == 0 { "rolan-native-hide" } else { "rolan-native-show" });
                }
                WM_LBUTTONDOWN => rolan_ui::window::launcher_left_down(hwnd as u64),
                WM_LBUTTONUP => {
                    return rolan_ui::window::dispatch_launcher_left_up(hwnd as u64,
                        || DefSubclassProc(hwnd, msg, w, l));
                }
                // WS_THICKFRAME is required by USER32 for native sizing.
                // Preserve the borderless client geometry and draw it in GPUI.
                WM_NCCALCSIZE=>return 0,
                WM_NCHITTEST=>{
                    let (x,y)=point(l);
                    if IsZoomed(hwnd)==0 {
                        let mut r=RECT::default();
                        if GetWindowRect(hwnd,&mut r)!=0 {
                            let edge=(GetDpiForWindow(hwnd).max(96)*6).div_ceil(96) as i32;
                            if let Some(hit)=resize_hit(r,x,y,edge){return hit as isize;}
                        }
                    }
                    let mut client=POINT{x,y};
                    if IsWindowVisible(hwnd)!=0 && ScreenToClient(hwnd,&mut client)!=0
                        && rolan_ui::window::caption_hit(hwnd as u64,client.x,client.y) {
                        return HTCAPTION as isize;
                    }
                }
                WM_NCLBUTTONDOWN if w==HTCAPTION as usize=>{
                    // This borderless popup has no system caption style. Start
                    // the native mouse move explicitly with the original
                    // screen point, without redirecting a press to GPUI or
                    // making the user's cursor jump to a keyboard Move anchor.
                    SendMessageW(hwnd,WM_SYSCOMMAND,(SC_MOVE|HTCAPTION) as usize,l);
                    return 0;
                }
                // Retain native edge sizing instead of forwarding it as a
                // GPUI tile or button press.
                WM_NCLBUTTONDOWN if matches!(w as u32,HTLEFT|HTRIGHT|HTTOP|HTTOPLEFT|HTTOPRIGHT|HTBOTTOM|HTBOTTOMLEFT|HTBOTTOMRIGHT)=>{
                    return DefWindowProcW(hwnd,msg,w,l);
                }
                _=>{}
            }
        }else{
            // All three own controller windows must stay nonactivating, while
            // retaining mouse buttons and letting GPUI render and route clicks.
            if msg==WM_MOUSEACTIVATE{return MA_NOACTIVATE as isize;}
            if let Some(area)=hover_area(role){
                let tracking=role&TRACKING!=0;
                if msg==WM_MOUSEMOVE && !tracking && IsWindowVisible(hwnd)!=0{
                    // USER32 routes non-captured client movement only into the
                    // real window region. A Leave is registered once per entry,
                    // not on every pointer move and not on an idle timer.
                    let mut client=RECT::default();
                    if GetClientRect(hwnd,&mut client)==0 ||
                        !crate::floating::hover_hit(area,client.right-client.left,client.bottom-client.top,point(l)){
                        return DefSubclassProc(hwnd,msg,w,l);
                    }
                    let mut request=TRACKMOUSEEVENT{cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags:TME_LEAVE,hwndTrack:hwnd,dwHoverTime:0};
                    let fallback=if TrackMouseEvent(&mut request)==0{TRACK_FALLBACK}else{0};
                    SetWindowSubclass(hwnd,Some(popup_proc),id,role|TRACKING|fallback);
                    // Even if TrackMouseEvent cannot promise a Leave, this
                    // entry was delivered to our HWND. The already-active
                    // hover timer can reconcile it until the pointer exits.
                    crate::floating::native_presence(area,true);
                }else if tracking && (msg==WM_MOUSELEAVE || msg==WM_SHOWWINDOW && w==0){
                    if msg==WM_SHOWWINDOW && role&TRACK_FALLBACK==0 {
                        let mut request=TRACKMOUSEEVENT{cbSize:std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags:TME_LEAVE|TME_CANCEL,hwndTrack:hwnd,dwHoverTime:0};
                        TrackMouseEvent(&mut request);
                    }
                    SetWindowSubclass(hwnd,Some(popup_proc),id,role & !POINTER_BITS);
                    crate::floating::native_presence(area,false);
                }
            }
        }
        DefSubclassProc(hwnd,msg,w,l)
    }
}

pub fn install(raw:u64,role:Role)->Result<()>{
    let h=raw as HWND;
    // SAFETY: only live handles obtained directly from our GPUI windows are
    // passed here; never install across threads. The callback is process-static.
    unsafe{
        ensure!(GetWindowThreadProcessId(h,std::ptr::null_mut())==GetCurrentThreadId(),"窗口不属于当前界面线程");
        ensure!(SetWindowSubclass(h,Some(popup_proc),ID,role as usize)!=0,"窗口交互适配不可用");
        if role==Role::Launcher{
            let previous=GetWindowLongPtrW(h,GWL_STYLE);
            let flags=(WS_THICKFRAME|WS_POPUP) as isize;
            SetWindowLongPtrW(h,GWL_STYLE,previous|flags);
            if GetWindowLongPtrW(h,GWL_STYLE)&flags!=flags ||
                SetWindowPos(h,std::ptr::null_mut(),0,0,0,0,SWP_FRAMECHANGED|SWP_NOMOVE|SWP_NOSIZE|SWP_NOZORDER|SWP_NOACTIVATE)==0{
                RemoveWindowSubclass(h,Some(popup_proc),ID);
                SetWindowLongPtrW(h,GWL_STYLE,previous);
                anyhow::bail!("系统未接受面板边界样式");
            }
        }
    }
    Ok(())
}

/// No flag or timer when idle on the normal native path. Only after a failed
/// leave registration, reconcile the last observed entry until its exit.
pub fn hover_fallback(raw:isize, reset:bool)->bool{
    let mut role=0usize;
    let h=raw as HWND;
    // SAFETY: only the live, owned GUI-thread HWNDs installed above.
    unsafe{
        if GetWindowSubclass(h,Some(popup_proc),ID,&mut role)==0 || role&TRACK_FALLBACK==0{return false;}
        if reset{SetWindowSubclass(h,Some(popup_proc),ID,role&!POINTER_BITS);}
    }
    true
}

/// Synchronous queries to a window owned by this process. Never issue a
/// mouse-down, send input, move the pointer or touch another application.
pub fn check_controller(raw:isize)->Result<()>{
    let h=raw as HWND;
    for button in [WM_LBUTTONDOWN,WM_RBUTTONDOWN]{
        let message=((button<<16)|HTCLIENT) as isize;
        // SAFETY: exclusively a live GPUI controller HWND under --check-package.
        let outcome=unsafe{SendMessageW(h,WM_MOUSEACTIVATE,raw as usize,message)};
        ensure!(outcome==MA_NOACTIVATE as isize,"浮窗不应抢焦点或丢弃点击");
    }
    Ok(())
}

/// Qualify both first-visible caption press paths and unchanged system hits,
/// then observe displacement from the actual USER32 keyboard Move loop.
/// The runner has no physical button, so these are owned HWND messages only.
pub fn check_workbench(raw:u64)->Result<String>{
    use crate::workbench_caption::{client_to_screen, qualification_points};
    use windows_sys::Win32::{System::Threading::GetCurrentProcessId,
        UI::Input::KeyboardAndMouse::{VK_RIGHT,VK_RETURN}};
    let h=raw as HWND;
    let mut r=RECT::default();
    let mut owner=0;
    // SAFETY: verify only the first, freshly shown packaged caption frame.
    unsafe {
        GetWindowThreadProcessId(h,&mut owner);
        ensure!(owner==GetCurrentProcessId() && IsWindowVisible(h)!=0 && IsIconic(h)==0,
            "首开工作台 HWND 不可见");
        ensure!(GetWindowLongPtrW(h,GWL_STYLE)&WS_CAPTION as isize==WS_CAPTION as isize &&
            GetWindowRect(h,&mut r)!=0,"自绘工作台须保留标准系统窗口样式");
        let [title,page,menu,min,max,close,refresh]=qualification_points(raw)?;
        for point in [title,page] {
            ensure!(SendMessageW(h,WM_NCHITTEST,0,client_to_screen(raw,point)?)==HTCAPTION as isize,
                "首开工作台绘制留白不是系统标题命中");
        }
        for point in [menu,min,max,close,refresh] {
            ensure!(SendMessageW(h,WM_NCHITTEST,0,client_to_screen(raw,point)?)==HTCLIENT as isize,
                "自绘控制按钮未保留客户区命中");
        }
        ensure!(SendMessageW(h,WM_NCHITTEST,0,client_to_screen(raw,(title.0,1))?)==HTTOP as isize,
            "自绘框顶部未保留 USER32 缩放命中");
        // No simulated NC press here. The hosted input driver exercises the
        // real mouse route in a separate, normally started packaged process.
        ensure!(GetWindowRect(h,&mut r)!=0,"无法读取首挂工作台位置");
        let trace=MoveTrace::install(h)?;
        let send=std::thread::spawn(move||{
            let hwnd=raw as HWND;
            std::thread::sleep(std::time::Duration::from_millis(80));
            // The queue is local to the window's Win32 system move loop.
            PostMessageW(hwnd,WM_KEYDOWN,VK_RIGHT as usize,1);
            PostMessageW(hwnd,WM_KEYDOWN,VK_RIGHT as usize,1);
            PostMessageW(hwnd,WM_KEYDOWN,VK_RETURN as usize,1);
            std::thread::sleep(std::time::Duration::from_millis(100));
            PostMessageW(hwnd,WM_CANCELMODE,0,0);
        });
        SendMessageW(h,WM_SYSCOMMAND,SC_MOVE as usize,0);
        let _=send.join();
        discard_move_watchdog(h);
        let mut moved=RECT::default();
        ensure!(trace.flags()&(MOVE_ENTERS|MOVE_EXITS)==(MOVE_ENTERS|MOVE_EXITS)
            && GetWindowRect(h,&mut moved)!=0 && (moved.left!=r.left || moved.top!=r.top),
            "首挂 Win32 Move 未改变实际窗口位置");
        ensure!((moved.right-moved.left,moved.bottom-moved.top)==(r.right-r.left,r.bottom-r.top),
            "移动工作台时意外调整了窗口大小");
        Ok(format!("workbench cold HWND hit zones and separate keyboard Move passed; delta=({},{}); no mouse claim",moved.left-r.left,moved.top-r.top))
    }
}

const CHECK_MOVE:usize=0x5041_434d;
const CAPTION_COMMAND:usize=1;
const MOVE_ENTERS:usize=2;
const MOVE_EXITS:usize=4;

unsafe extern "system" fn check_move_proc(hwnd:HWND,msg:u32,w:usize,l:isize,id:usize,seen:usize)->isize{
    // SAFETY: attached only to our disposable owned HWND; observe but do
    // not intercept any part of the native move or clicks.
    unsafe{
        let flag=match msg{
            WM_SYSCOMMAND if w==(SC_MOVE|HTCAPTION) as usize=>CAPTION_COMMAND,
            WM_ENTERSIZEMOVE=>MOVE_ENTERS,
            WM_EXITSIZEMOVE=>MOVE_EXITS,
            _=>0,
        };
        if flag!=0{SetWindowSubclass(hwnd,Some(check_move_proc),id,seen|flag);}
        if msg==WM_NCDESTROY{RemoveWindowSubclass(hwnd,Some(check_move_proc),id);}
        DefSubclassProc(hwnd,msg,w,l)
    }
}
struct MoveTrace(HWND);
impl Drop for MoveTrace {
    fn drop(&mut self){unsafe{RemoveWindowSubclass(self.0,Some(check_move_proc),CHECK_MOVE);}}
}
impl MoveTrace {
    fn install(hwnd:HWND)->Result<Self>{
        ensure!(unsafe{SetWindowSubclass(hwnd,Some(check_move_proc),CHECK_MOVE,0)}!=0,
            "cannot observe owned native move messages");
        Ok(Self(hwnd))
    }
    fn flags(&self)->usize{
        let mut flags=0;
        unsafe{GetWindowSubclass(self.0,Some(check_move_proc),CHECK_MOVE,&mut flags);}
        flags
    }
}

fn discard_move_watchdog(hwnd:HWND){
    let mut msg=MSG::default();
    // SAFETY: remove only the qualification watchdog for this owned HWND,
    // if the system move returned before the watchdog was posted.
    unsafe{while PeekMessageW(&mut msg,hwnd,WM_CANCELMODE,WM_CANCELMODE,PM_REMOVE)!=0{}}
}

/// Verify real native caption/controls and the exact command submitted by a
/// caption press. Hosted CI has no physical left-button state, so verify
/// movement with USER32's keyboard Move on the same first-visible HWND.
pub fn check_launcher_caption(raw:u64, blank:(i32,i32), controls:&[(i32,i32)])->Result<String>{
    use windows_sys::Win32::{Graphics::Gdi::ClientToScreen,
        UI::Input::KeyboardAndMouse::{VK_RIGHT,VK_RETURN}};
    let hwnd=raw as HWND;
    let mut before=RECT::default();
    let mut after=RECT::default();
    // SAFETY: the check owns this first-visible, independent launcher HWND.
    unsafe{
        ensure!(GetWindowThreadProcessId(hwnd,std::ptr::null_mut())==GetCurrentThreadId() &&
            IsWindowVisible(hwnd)!=0 && GetWindowRect(hwnd,&mut before)!=0,"cold launcher is not visible");
        let screen=|(x,y)|->Result<isize>{
            let mut p=POINT{x,y};
            ensure!(ClientToScreen(hwnd,&mut p)!=0,"cannot map launcher client coordinates");
            Ok((p.x as u16 as u32 | (p.y as u16 as u32)<<16) as isize)
        };
        for &(x,y) in controls{
            ensure!(SendMessageW(hwnd,WM_NCHITTEST,0,screen((x,y))?)==HTCLIENT as isize,
                "caption stole an interactive launcher element ({x},{y})");
        }
        let at=screen(blank)?;
        ensure!(SendMessageW(hwnd,WM_NCHITTEST,0,at)==HTCAPTION as isize,
            "launcher header whitespace is not a native caption");
        let trace=MoveTrace::install(hwnd)?;
        let release=std::thread::spawn(move||{
            std::thread::sleep(std::time::Duration::from_millis(70));
            PostMessageW(raw as HWND,WM_CANCELMODE,0,0);
        });
        SendMessageW(hwnd,WM_NCLBUTTONDOWN,HTCAPTION as usize,at);
        let _=release.join();
        ensure!(trace.flags()&CAPTION_COMMAND!=0,"header press never reached the real native caption Move command");
        let mut msg=MSG::default();
        // If the first modal loop returned without a physical button,
        // consume only the watchdog message for this disposable HWND.
        while PeekMessageW(&mut msg,hwnd,WM_CANCELMODE,WM_CANCELMODE,PM_REMOVE)!=0{}
        drop(trace);

        let trace=MoveTrace::install(hwnd)?;
        let drive=std::thread::spawn(move||{
            let hwnd=raw as HWND;
            std::thread::sleep(std::time::Duration::from_millis(70));
            PostMessageW(hwnd,WM_KEYDOWN,VK_RIGHT as usize,1);
            PostMessageW(hwnd,WM_KEYDOWN,VK_RIGHT as usize,1);
            PostMessageW(hwnd,WM_KEYDOWN,VK_RETURN as usize,1);
            std::thread::sleep(std::time::Duration::from_millis(100));
            PostMessageW(hwnd,WM_CANCELMODE,0,0);
        });
        SendMessageW(hwnd,WM_SYSCOMMAND,SC_MOVE as usize,0);
        let _=drive.join();
        ensure!((trace.flags()&(MOVE_ENTERS|MOVE_EXITS))==(MOVE_ENTERS|MOVE_EXITS) &&
            GetWindowRect(hwnd,&mut after)!=0 && (after.left!=before.left || after.top!=before.top),
            "native keyboard Move did not move the first launcher (trace={:#x}, style={:#x})",
            trace.flags(),GetWindowLongPtrW(hwnd,GWL_STYLE));
        ensure!((after.right-after.left,after.bottom-after.top)==
            (before.right-before.left,before.bottom-before.top),"moving the caption resized the launcher");
    }
    Ok(format!("Rolan cold caption: blank press sent native caption Move; real first HWND moved via system keyboard Move; delta=({},{}); {} client controls",
        after.left-before.left,after.top-before.top,controls.len()))
}

pub fn check_launcher(raw:u64)->Result<String>{
    let h=raw as HWND;
    let mut r=RECT::default();
    let mut client=RECT::default();
    // SAFETY: the isolated launcher is visible and alive throughout this check.
    unsafe{
        ensure!(GetWindowRect(h,&mut r)!=0 && GetClientRect(h,&mut client)!=0,"无法查询启动台大小");
        ensure!(client.right==r.right-r.left && client.bottom==r.bottom-r.top,"启动台存在额外非客户框");
        ensure!(GetWindowLongPtrW(h,GWL_STYLE)&WS_THICKFRAME as isize!=0,"缺少调整大小样式");
        ensure!(GetWindowLongPtrW(h,GWL_EXSTYLE)&WS_EX_NOACTIVATE as isize==0,"启动台必须能获取键盘焦点");
        let (a,b,c,d)=(r.left+1,r.right-2,r.top+1,r.bottom-2);
        let (x,y)=((a+b)/2,(c+d)/2);
        for (x,y,expected) in [(a,c,HTTOPLEFT),(x,c,HTTOP),(b,c,HTTOPRIGHT),(b,y,HTRIGHT),
                               (b,d,HTBOTTOMRIGHT),(x,d,HTBOTTOM),(a,d,HTBOTTOMLEFT),(a,y,HTLEFT)]{
            let coords=(((y as u16 as u32)<<16)|x as u16 as u32) as isize;
            ensure!(SendMessageW(h,WM_NCHITTEST,0,coords)==expected as isize,"边界命中错误 {expected}");
        }
        Ok(format!("launcher client={}x{} DPI={} resize_hits=8",client.right,client.bottom,GetDpiForWindow(h)))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn negative_monitor_top_left_and_inner_content(){
        let r=RECT{left:-1800,top:-900,right:-720,bottom:-210};
        let l=(((-896i16 as u16 as u32)<<16)|(-1796i16 as u16 as u32)) as isize;
        assert_eq!(point(l),(-1796,-896));
        assert_eq!(resize_hit(r,-1796,-896,9),Some(HTTOPLEFT));
        assert_eq!(resize_hit(r,-1791,-891,9),None);
        assert_eq!(resize_hit(r,-721,-211,9),Some(HTBOTTOMRIGHT));
        assert_eq!(resize_hit(r,-720,-210,9),None);
    }
}
