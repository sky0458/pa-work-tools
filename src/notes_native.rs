//! Owned GPUI windows: USER32 movement, resizing, focus and z-order. No cross-process control.
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use anyhow::{ensure, Result};
use gpui::{px, size, Bounds, Pixels, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions};
use rolan_core::geometry::{MonitorInfo, MonitorSet, Rect};
use rolan_platform::{ShowMode, WindowControl};
use rolan_platform_windows::{monitors, window_control::{foreground_launcher, WindowsWindowControl}};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, WPARAM},
    Graphics::{Dwm::DwmIsCompositionEnabled, Gdi::{ClientToScreen,ScreenToClient}},
    System::Threading::GetCurrentThreadId,
    UI::{Controls::WM_MOUSELEAVE,HiDpi::GetDpiForWindow, Input::KeyboardAndMouse::{GetCapture,TrackMouseEvent,TRACKMOUSEEVENT,TME_LEAVE,TME_NONCLIENT}, Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass}, WindowsAndMessaging::*},
};

use super::prefs::Frame;

const SUBCLASS: usize = 0x5041_4e54;
const BAR_REARM:u32=WM_APP+0x3da;
pub const BAR_HEIGHT: i32 = 44;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role { Bar, Note, Menu }

#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Control { File, View, New, Settings, Hide, LocalNew, Image, Source, Pin, Close, Capture }
const CONTROL_COUNT:usize=11;

#[derive(Clone,Copy)]
struct Caption {
    region: Rect, width:i32, height:i32, dpi:u32,
    controls:[Option<Rect>;CONTROL_COUNT],
}
impl Caption {
    fn ready(self,role:Role)->bool{
        let expected=match role{Role::Bar=>0..5,Role::Note=>5..11,Role::Menu=>0..0};
        expected.into_iter().all(|i|self.controls[i].is_some())
    }
    fn drag(self,role:Role,x:i32,y:i32)->bool{
        self.ready(role) && self.region.contains(x,y) && !self.controls.iter().flatten().any(|r|r.contains(x,y))
    }
}

struct BarContact {
    change: Rc<dyn Fn()>,
    zone: u8,
    inside: bool,
    moving: bool,
    folded: bool,
    reveal_armed:bool,
    reveal_pending:bool,
    leaves:u8,
    rearms:u8,
}

struct Surface {
    role: Role,
    painted: Option<Caption>,
    changed: Rc<dyn Fn(Frame)>,
    moving: Rc<dyn Fn()>,
    observed:u32,
    checkboxes:[u64;4],
    task_columns:[u64;4],
    code_row:u64,
    bar:Option<BarContact>,
}
thread_local! {
    static SURFACES: RefCell<HashMap<u64, Surface>> = RefCell::new(HashMap::new());
}

fn screen_coords(l: isize) -> (i32, i32) { (l as i16 as i32, (l >> 16) as i16 as i32) }

pub fn high_contrast() -> bool {
    // Mirror the read-only HIGHCONTRASTW layout already used by the native host.
    #[repr(C)]
    struct Contrast { size: u32, flags: u32, scheme: *mut u16 }
    let mut mode = Contrast {size: std::mem::size_of::<Contrast>() as u32,
        flags: 0, scheme: std::ptr::null_mut()};
    unsafe {SystemParametersInfoW(SPI_GETHIGHCONTRAST,mode.size,std::ptr::from_mut(&mut mode).cast(),0)!=0
        && mode.flags & 1 != 0}
}
pub fn transparency() -> bool {
    let mut composed = 0;
    !high_contrast() && unsafe { DwmIsCompositionEnabled(&mut composed) >= 0 && composed != 0 }
}

pub fn options(initial: Bounds<Pixels>, role: Role) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(initial)),
        window_min_size: if role == Role::Note { Some(size(px(218.),px(142.))) } else { None },
        titlebar: Some(gpui::TitlebarOptions { appears_transparent: true, ..Default::default() }),
        kind: WindowKind::Normal, show: false, focus: false,
        is_resizable: role == Role::Note, is_movable: true, is_minimizable: false,
        window_background: if role != Role::Menu && transparency() { WindowBackgroundAppearance::Transparent }
            else { WindowBackgroundAppearance::Opaque },
        ..Default::default()
    }
}

pub fn raw(win: &Window) -> Option<u64> { rolan_ui::window::native_handle(win) }

pub fn install(raw: u64, role: Role, moved: impl Fn(Frame) + 'static, moving:impl Fn()+'static) -> Result<()> {
    let hwnd = raw as HWND;
    unsafe {
        ensure!(GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) == GetCurrentThreadId(),
            "便签窗口不属于当前界面线程");
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let frame = if role==Role::Menu{WS_POPUP}else{WS_CAPTION | WS_SYSMENU | if role == Role::Note { WS_THICKFRAME } else { 0 }};
        let cleaned = style & !((WS_MAXIMIZEBOX | WS_MINIMIZEBOX | WS_POPUP | WS_THICKFRAME | WS_CAPTION | WS_SYSMENU) as isize);
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SURFACES.with_borrow_mut(|surfaces| {
            surfaces.insert(raw, Surface { role, painted: None, changed: Rc::new(moved),moving:Rc::new(moving),observed:0,checkboxes:[0;4],task_columns:[0;4],code_row:0,bar:None });
        });
        if SetWindowSubclass(hwnd, Some(proc), SUBCLASS, 0) == 0 {
            SURFACES.with_borrow_mut(|surfaces| { surfaces.remove(&raw); });
            anyhow::bail!("无法安装便签窗口交互");
        }
        SetWindowLongPtrW(hwnd, GWL_STYLE, cleaned | frame as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex & !((WS_EX_APPWINDOW | WS_EX_NOACTIVATE) as isize)) | WS_EX_TOOLWINDOW as isize);
        ensure!(SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED) != 0,
            "系统未接受便签窗口边框");
    }
    Ok(())
}

pub fn watch_bar(raw:u64,change:impl Fn()+'static){
    SURFACES.with_borrow_mut(|s|if let Some(surface)=s.get_mut(&raw).filter(|s|s.role==Role::Bar){
        surface.bar=Some(BarContact{change:Rc::new(change),zone:0,inside:false,moving:false,folded:false,reveal_armed:false,reveal_pending:false,leaves:0,rearms:0});
    });
}

pub fn bar_folded(raw:u64,folded:bool)->bool{
    if raw==0{return false;}
    let hwnd=raw as HWND;
    // A captioned top-level window is clamped by USER32 to the minimum
    // caption height even with a custom NCCALCSIZE/MINMAXINFO. The grip
    // has no caption, resize border or system menu. Restore the original
    // standard caption for the expanded native move loop on the SAME HWND.
    let old=unsafe{GetWindowLongPtrW(hwnd,GWL_STYLE)};
    let mask=(WS_POPUP|WS_CAPTION|WS_SYSMENU)as isize;
    let frame=if folded{WS_POPUP}else{WS_CAPTION|WS_SYSMENU};
    let next=(old&!mask)|(frame as isize);
    if old!=next{
        unsafe{
            SetWindowLongPtrW(hwnd,GWL_STYLE,next);
            if GetWindowLongPtrW(hwnd,GWL_STYLE)&mask!=next&mask{return false;}
            if SetWindowPos(hwnd,std::ptr::null_mut(),0,0,0,0,
                SWP_NOMOVE|SWP_NOSIZE|SWP_NOZORDER|SWP_NOACTIVATE|SWP_FRAMECHANGED)==0{
                SetWindowLongPtrW(hwnd,GWL_STYLE,old);
                let _=SetWindowPos(hwnd,std::ptr::null_mut(),0,0,0,0,
                    SWP_NOMOVE|SWP_NOSIZE|SWP_NOZORDER|SWP_NOACTIVATE|SWP_FRAMECHANGED);
                return false;
            }
        }
    }
    SURFACES.with_borrow_mut(|s|if let Some(surface)=s.get_mut(&raw){
        if let Some(bar)=surface.bar.as_mut(){bar.folded=folded;bar.inside=false;bar.zone=0;bar.reveal_armed=false;bar.reveal_pending=false;}
        surface.painted=None;
    });
    true
}

/// Geometry changes re-arm tracking, not a synthetic user entry.
pub fn bar_geometry(raw:u64){
    unsafe{PostMessageW(raw as HWND,BAR_REARM,2,0);}
}

pub fn take_bar_reveal(raw:u64)->bool{
    let mut pointer=POINT::default();
    let owns=visible(raw)&&unsafe{GetPhysicalCursorPos(&mut pointer)!=0&&
        WindowFromPoint(pointer)==raw as HWND&&GetCapture().is_null()};
    SURFACES.with_borrow_mut(|s|s.get_mut(&raw).and_then(|v|v.bar.as_mut()).is_some_and(|b|{
        let pending=std::mem::take(&mut b.reveal_pending);
        owns&&b.folded&&b.inside&&!b.moving&&pending
    }))
}

fn cursor_in(raw:u64)->bool{
    let mut cursor=POINT::default();
    unsafe{GetPhysicalCursorPos(&mut cursor)!=0}.then(||actual(raw))
        .flatten().is_some_and(|rect|rect.contains(cursor.x,cursor.y))
}

// Terminal checks, not a poll. Read the actual pointer and capture again just
// before an expired leave can fold the HWND.
pub fn bar_busy(raw:u64)->bool{
    !visible(raw)||cursor_in(raw)||unsafe{GetCapture()==raw as HWND}||
        SURFACES.with_borrow(|s|s.get(&raw).and_then(|s|s.bar.as_ref()).is_some_and(|b|b.moving))
}

fn bar_tab_rect(expanded:Rect,dpi:u32)->Rect{
    let width=((104*dpi).div_ceil(96)as i32).min(expanded.width());
    let height=((11*dpi).div_ceil(96)as i32).min(expanded.height());
    Rect::from_size(expanded.left+(expanded.width()-width)/2,expanded.top,width,height)
}
pub fn bar_tab(raw:u64,expanded:Rect)->Rect{
    let fallback=unsafe{GetDpiForWindow(raw as HWND)}.max(96);
    // Normal collapse keeps its current monitor and avoids enumeration.
    // A relocated folded Bar uses the destination monitor's scale, not
    // the DPI of its old HWND before SetWindowPos processes DPI changes.
    let dpi=if actual(raw).is_some_and(|r|r==expanded){fallback}else{
        let (x,y)=expanded.center();
        monitors::enumerate().from_point(x,y).map_or(fallback,|m|(m.scale*96.).round()as u32).max(96)
    };
    bar_tab_rect(expanded,dpi)
}

fn current_bar_zone(hwnd:HWND)->u8{
    let raw=hwnd as u64;
    if !visible(raw){return 0;}
    let mut point=POINT::default();
    let mut client=RECT::default();
    if unsafe{GetPhysicalCursorPos(&mut point)==0||ScreenToClient(hwnd,&mut point)==0||GetClientRect(hwnd,&mut client)==0}{
        return 0;
    }
    if !((0..client.right).contains(&point.x)&&(0..client.bottom).contains(&point.y)){return 0;}
    let dpi=unsafe{GetDpiForWindow(hwnd)};
    SURFACES.with_borrow(|s|{
        let caption=s.get(&raw).is_some_and(|view|{
            !view.bar.as_ref().is_some_and(|bar|bar.folded)&&view.painted.is_some_and(|paint|{
                paint.dpi==dpi&&paint.width==client.right&&paint.height==client.bottom&&paint.drag(Role::Bar,point.x,point.y)
            })
        });
        if caption{2}else{1}
    })
}

fn bar_message(hwnd:HWND,msg:u32,w:WPARAM){
    let raw=hwnd as u64;
    // Do not sample the pointer on ordinary mouse movement. Receive only
    // changes from the OS and re-arm once when that OS changes capture.
    let known=SURFACES.with_borrow(|s|s.get(&raw).is_some_and(|view|view.bar.is_some()));
    if !known{return;}
    let mut track=0;
    let mut signal=false;
    let mut rearm=None;
    let in_rect=matches!(msg,WM_MOUSELEAVE|WM_NCMOUSELEAVE)&&cursor_in(raw);
    let zone_now=if msg==BAR_REARM{current_bar_zone(hwnd)}else{0};
    let callback=SURFACES.with_borrow_mut(|s|{
        let b=s.get_mut(&raw)?.bar.as_mut()?;
        match msg{
            WM_MOUSEMOVE|WM_NCMOUSEMOVE=>{
                let zone=if msg==WM_MOUSEMOVE{1}else{2};
                if b.zone!=zone{b.zone=zone;track=zone;}
                if !b.inside{
                    b.inside=true;signal=true;
                    if b.folded&&b.reveal_armed{
                        b.reveal_armed=false;b.reveal_pending=true;
                    }
                }
            }
            WM_MOUSELEAVE|WM_NCMOUSELEAVE=>{
                let zone=if msg==WM_MOUSELEAVE{1}else{2};
                if b.zone==zone{b.zone=0;}
                // Client/caption crossing is still inside the same Bar.
                if b.inside&&!in_rect{
                    b.inside=false;b.leaves=b.leaves.wrapping_add(1);signal=true;
                    if b.folded{b.reveal_pending=false;b.reveal_armed=true;}
                }
            }
            WM_ENTERSIZEMOVE=>{b.moving=true;signal=true;}
            WM_EXITSIZEMOVE=>{
                b.moving=false;b.zone=0;rearm=Some(1);
            }
            WM_CAPTURECHANGED=>{b.zone=0;rearm=Some(1);}
            WM_SHOWWINDOW=>{
                b.zone=0;b.inside=false;b.reveal_armed=false;b.reveal_pending=false;
                if w==0{b.moving=false;}else{rearm=Some(0);}
            }
            BAR_REARM=>{
                b.rearms=b.rearms.wrapping_add(1);
                b.zone=zone_now;
                b.inside=zone_now!=0;
                track=zone_now;
                if b.folded{
                    // Show/resize/release may put the grip under a pointer.
                    // Only a fresh entry is allowed to reveal it.
                    b.reveal_armed=zone_now==0;
                    b.reveal_pending=false;
                }
                // A normal Show doesn't count as the user leaving the Bar.
                signal=if b.folded{w==1}else{w!=0||b.inside};
            }
            _=>{}
        }
        signal.then(||b.change.clone())
    });
    if let Some(cause)=rearm{
        // The native move loop and GPUI can both relinquish tracking as
        // capture ends. Re-arm after their stack returns, not during it.
        // This is one posted message, not a timer or repeated pointer query.
        unsafe{PostMessageW(hwnd,BAR_REARM,cause,0);}
    }
    if track!=0{
        let mut request=TRACKMOUSEEVENT{cbSize:std::mem::size_of::<TRACKMOUSEEVENT>()as u32,
            dwFlags:TME_LEAVE|if track==2{TME_NONCLIENT}else{0},hwndTrack:hwnd,dwHoverTime:0};
        if unsafe{TrackMouseEvent(&mut request)}==0{
            SURFACES.with_borrow_mut(|s|if let Some(b)=s.get_mut(&raw).and_then(|s|s.bar.as_mut()){b.zone=0;});
        }
    }
    if let Some(change)=callback{change();}
}

fn pixels(bounds:Bounds<Pixels>,dpi:u32)->Rect{
    let scale=dpi as f32/96.;
    let at=|value:Pixels|f32::from(value)*scale;
    Rect::new(at(bounds.left()).floor()as i32,at(bounds.top()).floor()as i32,
        at(bounds.right()).ceil()as i32,at(bounds.bottom()).ceil()as i32)
}

pub fn paint_caption(window: &Window, bounds: Bounds<Pixels>) {
    let Some(raw) = raw(window) else { return; };
    let hwnd = raw as HWND;
    let mut client = RECT::default();
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 || unsafe { GetClientRect(hwnd, &mut client) } == 0 { return; }
    SURFACES.with_borrow_mut(|surfaces| {
        if let Some(surface) = surfaces.get_mut(&raw) {
            // The floating Bar has no other client content. Its actual
            // padding and edge blanks are caption too; a GPUI flex canvas
            // may be laid out inside the content insets.
            let region=if surface.role==Role::Bar{Rect::from_size(0,0,client.right,client.bottom)}else{pixels(bounds,dpi)};
            surface.painted=Some(Caption{region,width:client.right,height:client.bottom,dpi,
                controls:[None;CONTROL_COUNT]});
        }
    });
}

pub fn paint_control(window:&Window,bounds:Bounds<Pixels>,item:Control){
    let Some(raw)=raw(window)else{return;};
    SURFACES.with_borrow_mut(|surfaces|{
        if let Some(paint)=surfaces.get_mut(&raw).and_then(|s|s.painted.as_mut()){
            paint.controls[item as usize]=Some(pixels(bounds,paint.dpi));
        }
    });
}

pub fn anchor(hwnd:u64,item:Control)->Option<Rect>{
    let paint=SURFACES.with_borrow(|s|s.get(&hwnd).and_then(|surface|surface.painted))?;
    let rect=paint.controls[item as usize]?;
    let mut client=RECT::default();
    let mut origin=POINT::default();
    // SAFETY: only the application's painted, owned toolbar HWND.
    if unsafe{GetDpiForWindow(hwnd as HWND)}!=paint.dpi ||
        unsafe{GetClientRect(hwnd as HWND,&mut client)}==0 || (client.right,client.bottom)!=(paint.width,paint.height) ||
        unsafe{ClientToScreen(hwnd as HWND,&mut origin)}==0{return None;}
    Some(Rect::new(rect.left+origin.x,rect.top+origin.y,rect.right+origin.x,rect.bottom+origin.y))
}

pub fn owner(popup:u64,bar:u64)->Result<()>{
    unsafe{
        let current=GetCurrentThreadId();
        ensure!(popup!=0 && bar!=0 && GetWindowThreadProcessId(popup as _,std::ptr::null_mut())==current &&
            GetWindowThreadProcessId(bar as _,std::ptr::null_mut())==current,"便签菜单窗口不属于当前线程");
        SetWindowLongPtrW(popup as _,GWLP_HWNDPARENT,bar as isize);
        ensure!(GetWindow(popup as _,GW_OWNER)==bar as HWND,"无法设置便签菜单宿主");
    }
    Ok(())
}

pub fn place_menu(monitors:&MonitorSet,anchor:Rect,width:i32,height:i32)->Option<Rect>{
    let (x,y)=anchor.center();
    let m=monitors.from_point(x,y).or_else(||monitors.primary())?;
    let w=(m.to_physical(width as f32).round()as i32).clamp(1,m.work_rect.width().max(1));
    let h=(m.to_physical(height as f32).round()as i32).clamp(1,m.work_rect.height().max(1));
    let left=if anchor.left+w<=m.work_rect.right{anchor.left}else{anchor.right-w};
    let y=if anchor.bottom+h<=m.work_rect.bottom {anchor.bottom}else{anchor.top-h};
    Some(Rect::from_size(left.clamp(m.work_rect.left,(m.work_rect.right-w).max(m.work_rect.left)),
        y.clamp(m.work_rect.top,(m.work_rect.bottom-h).max(m.work_rect.top)),w,h))
}

// Qualification reads a few booleans and the paint alpha of an explicitly
// synthetic fixture. Never returns Markdown, filenames, cursor or note titles.
const CI_OBSERVATION:u32=WM_APP+0x3d3;
const CI_BAR_CONTACT:u32=WM_APP+0x3d6;
const CI_CHECKBOX:u32=WM_APP+0x3d7;
const CI_TASK_COLUMN:u32=WM_APP+0x3d8;
const CI_BAR_STYLE:u32=WM_APP+0x3d9;
const CI_CODE_ROW:u32=WM_APP+0x3db;
pub fn fixture_opt_in()->bool{
    crate::startup_trace::ci_enabled() && std::env::var("GITHUB_REPOSITORY").as_deref()==Ok("sky0458/pa-work-tools")
}
pub fn publish_fixture(hwnd:u64,value:u32){
    SURFACES.with_borrow_mut(|s|{if let Some(window)=s.get_mut(&hwnd){window.observed=value;}});
}

pub fn publish_code_fixture(hwnd:u64,bounds:Option<Bounds<Pixels>>){
    let dpi=unsafe{GetDpiForWindow(hwnd as HWND)};
    if dpi==0{return;}
    let packed=bounds.map(|b|pixels(b,dpi)).and_then(|r|{
        Some(u64::from(u16::try_from(r.left).ok()?)|(u64::from(u16::try_from(r.top).ok()?)<<16)|
             (u64::from(u16::try_from(r.width()).ok()?)<<32)|(u64::from(u16::try_from(r.height()).ok()?)<<48))
    }).unwrap_or(0);
    SURFACES.with_borrow_mut(|s|if let Some(window)=s.get_mut(&hwnd){window.code_row=packed;});
}

pub fn publish_checkbox_fixture(hwnd:u64,boxes:&[(Bounds<Pixels>,Option<(gpui::Point<Pixels>,Pixels)>)]){
    let dpi=unsafe{GetDpiForWindow(hwnd as HWND)};
    if dpi==0{return;}
    SURFACES.with_borrow_mut(|s|if let Some(window)=s.get_mut(&hwnd){
        window.checkboxes=[0;4];window.task_columns=[0;4];
        for (i,(bounds,body)) in boxes.iter().enumerate().take(4){
            let r=pixels(*bounds,dpi);
            if let (Ok(x),Ok(y),Ok(w),Ok(h))=(u16::try_from(r.left),u16::try_from(r.top),
                u16::try_from(r.width()),u16::try_from(r.height())){
                window.checkboxes[i]=u64::from(x)|(u64::from(y)<<16)|(u64::from(w)<<32)|(u64::from(h)<<48);
            }
            if let Some((p,h))=body{
                let scaled=|x:Pixels|(f32::from(x)*dpi as f32/96.).round()as i32;
                if let (Ok(x),Ok(y),Ok(height))=(u16::try_from(scaled(p.x)),u16::try_from(scaled(p.y)),u16::try_from(scaled(*h))){
                    window.task_columns[i]=u64::from(x)|(u64::from(y)<<16)|(u64::from(height)<<32);
                }
            }
        }
    });
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: usize, l: isize, id: usize, _: usize) -> isize {
    unsafe {
        if matches!(msg,WM_MOUSEMOVE|WM_NCMOUSEMOVE|WM_MOUSELEAVE|WM_NCMOUSELEAVE|
            WM_ENTERSIZEMOVE|WM_EXITSIZEMOVE|WM_SHOWWINDOW|WM_CAPTURECHANGED){bar_message(hwnd,msg,w);}
        match msg {
            BAR_REARM if l==0&&w<=2=>{bar_message(hwnd,msg,w);return 0;}
            CI_BAR_CONTACT if w==0&&l==0&&fixture_opt_in()=>{
                let bits=SURFACES.with_borrow(|s|s.get(&(hwnd as u64)).and_then(|v|v.bar.as_ref()).map_or(0,|b|
                    u32::from(b.zone)|(u32::from(b.inside)<<2)|(u32::from(b.moving)<<3)|
                    (u32::from(b.reveal_armed)<<6)|(u32::from(b.reveal_pending)<<7)|(u32::from(b.leaves)<<8)|(u32::from(b.rearms)<<16)));
                return (bits|(u32::from(cursor_in(hwnd as u64))<<4)|(u32::from(GetCapture()==hwnd)<<5))as isize;
            }
            CI_CHECKBOX if w<4&&l==0&&fixture_opt_in()=>{
                return SURFACES.with_borrow(|s|s.get(&(hwnd as u64)).map_or(0,|view|view.checkboxes[w]))as isize;
            }
            CI_CODE_ROW if w==0&&l==0&&fixture_opt_in()=>{
                return SURFACES.with_borrow(|s|s.get(&(hwnd as u64)).map_or(0,|view|view.code_row))as isize;
            }
            CI_TASK_COLUMN if w<4&&l==0&&fixture_opt_in()=>{
                return SURFACES.with_borrow(|s|s.get(&(hwnd as u64)).map_or(0,|view|view.task_columns[w]))as isize;
            }
            CI_OBSERVATION if w==0 && l==0 && fixture_opt_in()=>{
                return SURFACES.with_borrow(|s|s.get(&(hwnd as u64)).map_or(0,|surface|surface.observed))as isize;
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(proc), id);
                SURFACES.with_borrow_mut(|s| { s.remove(&(hwnd as u64)); });
            }
            CI_BAR_STYLE if w==0&&l==0&&fixture_opt_in()&&SURFACES.with_borrow(|s|
                s.get(&(hwnd as u64)).is_some_and(|v|v.role==Role::Bar))=>{
                return ((GetWindowLongPtrW(hwnd,GWL_STYLE)as u32)&(WS_POPUP|WS_CAPTION|WS_SYSMENU|WS_THICKFRAME))as isize;
            }
            WM_NCCALCSIZE => return 0,
            WM_NCHITTEST => {
                let (x,y) = screen_coords(l);
                let dpi = GetDpiForWindow(hwnd);
                let info = SURFACES.with_borrow(|s| s.get(&(hwnd as u64)).map(|s| (s.role,s.painted,s.bar.as_ref().is_some_and(|b|b.folded))));
                if let Some((role, painted, folded)) = info {
                    // A right/bottom drag edge can never eat a painted title button.
                    let mut r = RECT::default();
                    if role == Role::Note && GetWindowRect(hwnd, &mut r) != 0 {
                        let e = (dpi.max(96) * 5).div_ceil(96) as i32;
                        let right = x >= r.right-e && x < r.right;
                        let left = x >= r.left && x < r.left + e;
                        let bottom = y >= r.bottom-e && y < r.bottom;
                        let top = y >= r.top && y < r.top + e;
                        match (left,right,top,bottom) {
                            (true,_,true,_) => return HTTOPLEFT as isize,
                            (_,true,true,_) => return HTTOPRIGHT as isize,
                            (true,_,_,true) => return HTBOTTOMLEFT as isize,
                            (_,true,_,true) => return HTBOTTOMRIGHT as isize,
                            (_,_,_,true) => return HTBOTTOM as isize,
                            (_,_,true,_) => return HTTOP as isize,
                            (true,_,_,_) => return HTLEFT as isize,
                            (_,true,_,_) => return HTRIGHT as isize,
                            _ => {}
                        }
                    }
                    let mut point = POINT { x,y };
                    let mut client = RECT::default();
                    if ScreenToClient(hwnd, &mut point) != 0 && GetClientRect(hwnd, &mut client) != 0 {
                        if role!=Role::Menu && !folded && painted.is_some_and(|paint|
                            paint.dpi==dpi && paint.width==client.right && paint.height==client.bottom && paint.drag(role,point.x,point.y)) {
                            return HTCAPTION as isize;
                        }
                        if (0..client.right).contains(&point.x) && (0..client.bottom).contains(&point.y) {
                            return HTCLIENT as isize;
                        }
                    }
                }
            }
            WM_NCLBUTTONDOWN if w as u32 != HTCLIENT => return DefWindowProcW(hwnd,msg,w,l),
            // Double-clicking a paper title should not maximize a sticky note.
            WM_NCLBUTTONDBLCLK if w == HTCAPTION as usize => return 0,
            WM_ENTERSIZEMOVE => {
                let callback=SURFACES.with_borrow(|s|s.get(&(hwnd as u64)).map(|x|x.moving.clone()));
                if let Some(callback)=callback{callback();}
            }
            WM_EXITSIZEMOVE => {
                let callback = SURFACES.with_borrow(|s| s.get(&(hwnd as u64)).map(|x| x.changed.clone()));
                if let (Some(callback), Some(frame)) = (callback, remember(hwnd as u64)) { callback(frame); }
            }
            _ => {}
        }
        DefSubclassProc(hwnd,msg,w,l)
    }
}

pub fn actual(raw: u64) -> Option<Rect> {
    let mut rect = RECT::default();
    (unsafe { GetWindowRect(raw as HWND, &mut rect) } != 0)
        .then_some(Rect::new(rect.left, rect.top, rect.right, rect.bottom))
}

fn remember(raw: u64) -> Option<Frame> {
    let rect = actual(raw)?;
    let monitors = monitors::enumerate();
    let (x,y) = rect.center();
    let monitor = monitors.from_point(x,y)?;
    let logical = |value: i32| monitor.to_dip(value as f32).round() as i32;
    Some(Frame { monitor: monitor.key.clone(), x: logical(rect.left - monitor.work_rect.left),
        y: logical(rect.top - monitor.work_rect.top), width: logical(rect.width()), height: logical(rect.height()) })
}

fn clamp(monitor: &MonitorInfo, x: i32, y: i32, w: i32, h: i32) -> Rect {
    let area = monitor.work_rect;
    let physical = |value: i32| monitor.to_physical(value as f32).round() as i32;
    let width = physical(w).clamp(1, area.width().max(1));
    let height = physical(h).clamp(1, area.height().max(1));
    let left = area.left.saturating_add(physical(x)).clamp(area.left, (area.right-width).max(area.left));
    let top = area.top.saturating_add(physical(y)).clamp(area.top, (area.bottom-height).max(area.top));
    Rect::from_size(left, top, width, height)
}

pub fn place_note(screens: &MonitorSet, saved: Option<&Frame>, index: usize, preferred: Option<&str>) -> Option<Rect> {
    let monitor = saved.and_then(|f| screens.by_key(&f.monitor))
        .or_else(|| if saved.is_none() { preferred.and_then(|key| screens.by_key(key)) } else { None })
        .or_else(|| screens.primary())?;
    let step = (index % 8) as i32 * 28;
    Some(match saved {
        Some(f) => clamp(monitor, f.x, f.y, f.width.clamp(218,1600), f.height.clamp(142,1200)),
        None => clamp(monitor, 72+step, 92+step, 328, 254),
    })
}
pub fn place_bar(monitor: &MonitorInfo,saved: Option<&Frame>,height: i32) -> Rect {
    let width = 584;
    let x = ((monitor.work_size_dip().0 as i32 - width).max(0))/2;
    clamp(monitor,saved.map_or(x, |f| f.x), saved.map_or(5, |f| f.y), width,height)
}

pub fn set_bounds(raw: u64, rect: Rect) -> bool { WindowsWindowControl.set_bounds(raw, rect) }
pub fn hide(raw: u64) { WindowsWindowControl.hide(raw); }
pub fn top(raw: u64, enabled: bool) { WindowsWindowControl.set_topmost(raw, enabled); }
pub fn show(raw: u64, focus: bool) {
    WindowsWindowControl.show(raw, ShowMode::NoActivate);
    if focus { foreground_launcher(raw); }
}
pub fn visible(raw: u64) -> bool { WindowsWindowControl.is_visible(raw) }
pub fn is_topmost(raw:u64)->bool{
    raw!=0 && unsafe{GetWindowLongPtrW(raw as HWND,GWL_EXSTYLE) & WS_EX_TOPMOST as isize !=0}
}
pub fn foreground(raw:u64)->bool{raw!=0 && unsafe{GetForegroundWindow()==raw as HWND}}

#[cfg(test)]
mod tests {
    use super::*;
    fn screen(key: &str, rect: Rect, scale: f32, primary: bool) -> MonitorInfo {
        MonitorInfo { key: key.into(), monitor_rect: rect, work_rect: rect, scale, is_primary: primary }
    }
    #[test]
    fn full_caption_excludes_each_control_and_is_safe_until_all_are_painted(){
        let mut caption=Caption{region:Rect::from_size(0,0,580,44),width:580,height:44,dpi:96,controls:[None;CONTROL_COUNT]};
        assert!(!caption.drag(Role::Bar,300,20));
        for i in 0..5{caption.controls[i]=Some(Rect::from_size(10+(i as i32)*39,6,29,29));}
        assert!(caption.drag(Role::Bar,2,20));
        assert!(caption.drag(Role::Bar,300,20));
        assert!(caption.drag(Role::Bar,577,20));
        for i in 0..5{assert!(!caption.drag(Role::Bar,15+(i as i32)*39,20));}
    }

    #[test]
    fn thin_grip_keeps_the_expanded_anchor_and_scales_at_negative_origin(){
        let wide=Rect::from_size(-900,-420,876,66);
        let normal=bar_tab_rect(wide,96);
        let mixed=bar_tab_rect(wide,144);
        assert_eq!((normal.width(),normal.height()),(104,11));
        assert_eq!((mixed.width(),mixed.height()),(156,17));
        assert_eq!(mixed.top,wide.top);
        assert_eq!(mixed.center().0,wide.center().0);
        assert!(mixed.left>=wide.left&&mixed.right<=wide.right);
    }

    #[test]
    fn compact_submenu_flips_on_small_negative_origin_dpi_screen(){
        let old=screen("s",Rect::from_size(-1250,0,1250,900),1.25,true);
        let db=MonitorSet::new(vec![old]);
        let target=Rect::from_size(-35,855,29,36);
        let menu=place_menu(&db,target,480,290).unwrap();
        assert!(menu.right<=0 && menu.bottom<=target.top);
        assert_eq!(menu.width(),600);
    }

    #[test]
    fn unplug_and_negative_mixed_dpi_stay_in_work_rect() {
        let primary = screen("p",Rect::from_size(0,0,1920,1040),1.0,true);
        let secondary = screen("s",Rect::from_size(-2400,-480,2400,1440),1.5,false);
        let saved = Frame { monitor:"s".into(), x:80, y:20, width:328, height:254 };
        let mixed = place_note(&MonitorSet::new(vec![primary.clone(),secondary]),Some(&saved),0,None).unwrap();
        assert_eq!((mixed.left,mixed.top,mixed.width()),(-2280,-450,492));
        let unplug = place_note(&MonitorSet::new(vec![primary]),Some(&saved),0,None).unwrap();
        assert_eq!((unplug.left,unplug.top,unplug.width()),(80,20,328));
    }
}
