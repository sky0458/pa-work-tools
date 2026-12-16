//! A separate Rolan entry. Never dispatch an MSTSC command or change its windows.
use anyhow::{ensure, Context as _, Result};
use gpui::{prelude::*, div, px, rgb, size, AsyncApp, Bounds, Context, MouseButton,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions};
use rolan_core::geometry::{MonitorSet,Rect};
use rolan_platform_windows::{monitors,wake};
use std::{sync::Mutex,time::{Duration,Instant}};
use windows_sys::Win32::{Foundation::{HWND,POINT,RECT}, Graphics::Gdi::{ClientToScreen,
    CreateEllipticRgn,DeleteObject,SetWindowRgn}, UI::{HiDpi::GetDpiForWindow,
    Input::KeyboardAndMouse::{GetAsyncKeyState,VK_LBUTTON,VK_RBUTTON},WindowsAndMessaging::*}};

type Point=(i32,i32);
const SIZE:i32=46;
const MENU:(i32,i32)=(174,86);

#[derive(Clone,Copy,Debug)]
enum Event { Press(Point), Motion(Point), Release(Point), Context, OpenQuickLauncher, Disable, Tick(Instant) }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Action { OpenQuickLauncher, Disable, Moved(Point) }
static INPUT:Mutex<Vec<Event>>=Mutex::new(vec![]);
fn emit(e:Event){ INPUT.lock().unwrap_or_else(|e|e.into_inner()).push(e);wake(); }
fn collect()->Vec<Event>{std::mem::take(&mut *INPUT.lock().unwrap_or_else(|e|e.into_inner()))}
pub fn discard_pending(){collect();}

fn client_point(win:&Window,position:gpui::Point<gpui::Pixels>)->Option<Point>{
    let raw=rolan_ui::window::native_handle(win)? as HWND;
    // SAFETY: GPUI supplies the owned HWND for this event and the writable point is local.
    unsafe{
        let scale=GetDpiForWindow(raw) as f32/96.;
        let mut p=POINT{x:(f32::from(position.x)*scale).round() as i32,
            y:(f32::from(position.y)*scale).round() as i32};
        (ClientToScreen(raw,&mut p)!=0).then_some((p.x,p.y))
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum Kind { Icon, Menu }
impl Kind {
    fn dip(self)->Point{match self{Self::Icon=>(SIZE,SIZE),Self::Menu=>MENU}}
    fn physical(self,scale:f32)->Point{let (w,h)=self.dip();((w as f32*scale).round() as i32,(h as f32*scale).round() as i32)}
}
struct View(Kind);
impl Render for View{
    fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{
        match self.0 {
            Kind::Icon=>div().id("rolan-desktop-entry").size_full().rounded_full()
                .bg(rgb(0x284d91)).border_1().border_color(rgb(0x5884bf))
                .text_color(rgb(0xffffff)).text_xl().font_weight(gpui::FontWeight::BOLD)
                .flex().items_center().justify_center().cursor_pointer().child("R")
                .on_mouse_down(MouseButton::Left,|event,win,_|{
                    if let Some(p)=client_point(win,event.position){emit(Event::Press(p));}
                })
                .on_mouse_move(|event,win,_|{
                    if event.pressed_button==Some(MouseButton::Left){
                        if let Some(p)=client_point(win,event.position){emit(Event::Motion(p));}
                    }
                })
                .on_mouse_up(MouseButton::Left,|event,win,_|{
                    if let Some(p)=client_point(win,event.position){emit(Event::Release(p));}
                })
                .on_mouse_down(MouseButton::Right,|_,_,_|emit(Event::Context))
                .into_any_element(),
            Kind::Menu=>div().size_full().flex().flex_col().p_1().gap_1().rounded(px(9.)).bg(rgb(0x17243a))
                .children([("打开 Rolan 快速启动台",Event::OpenQuickLauncher),("隐藏桌面浮标",Event::Disable)].into_iter().enumerate()
                    .map(|(i,(label,event))|div().id(("rolan-entry-menu",i)).h(px(36.)).flex().items_center().px_3()
                        .rounded(px(6.)).text_sm().text_color(rgb(0xf1f5fc))
                        .hover(|el|el.bg(rgb(0x334e75))).cursor_pointer()
                        .child(label).on_click(move|_,_,_|emit(event))))
                .into_any_element()
        }
    }
}

struct Layer { hwnd:isize, kind:Kind, shown:Option<Rect> }
impl Layer{
    async fn new(kind:Kind,cx:&mut AsyncApp)->Result<Self>{
        let (w,h)=kind.dip();
        let initial=cx.update(|cx|Bounds::centered(None,size(px(w as f32),px(h as f32)),cx));
        let view=cx.open_window(WindowOptions {
            window_bounds:Some(WindowBounds::Windowed(initial)),titlebar:None,show:false,focus:false,
            is_resizable:false,is_movable:false,is_minimizable:false,kind:WindowKind::PopUp,
            window_background:WindowBackgroundAppearance::Transparent,..Default::default()
        },move|w,cx|{
            w.set_window_title(match kind{Kind::Icon=>"Rolan · 打开快速启动台",Kind::Menu=>"Rolan 浮标菜单"});
            w.on_window_should_close(cx,|_,_|false);
            cx.new(|_|View(kind))
        }).await?;
        let hwnd=view.update(cx,|_,w,_|rolan_ui::window::native_handle(w))?.context("未创建启动台浮标 HWND")? as isize;
        crate::startup_trace::auxiliary(hwnd as HWND,crate::startup_trace::Role::LauncherEntry);
        // SAFETY: prepare only our own Windows, on the owning GUI thread.
        unsafe{
            let h=hwnd as HWND;
            let ex=GetWindowLongPtrW(h,GWL_EXSTYLE);
            SetWindowLongPtrW(h,GWL_EXSTYLE,ex|(WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE) as isize);
            let style=GetWindowLongPtrW(h,GWL_STYLE) as u32;
            SetWindowLongPtrW(h,GWL_STYLE,((style&!(WS_CAPTION|WS_THICKFRAME|WS_SYSMENU|WS_MAXIMIZEBOX|WS_MINIMIZEBOX))|WS_POPUP) as isize);
        }
        // Share only the generic no-activation adapter, not RDP events or hover.
        crate::popup::install(hwnd as u64,crate::popup::Role::Controller)?;
        Ok(Self{hwnd,kind,shown:None})
    }

    fn hide(&mut self){if self.shown.take().is_some(){unsafe{ShowWindow(self.hwnd as HWND,SW_HIDE);}}}
    fn show(&mut self,r:Rect)->Result<()>{
        if self.shown==Some(r){return Ok(());}
        let resize=self.shown.is_none_or(|old|old.width()!=r.width()||old.height()!=r.height());
        let h=self.hwnd as HWND;
        // SAFETY: same owned, live HWND. USER32 takes the region on success.
        unsafe{
            let flags=SWP_NOACTIVATE|SWP_NOOWNERZORDER|if resize{SWP_FRAMECHANGED}else{SWP_NOZORDER};
            ensure!(SetWindowPos(h,HWND_TOPMOST,r.left,r.top,r.width(),r.height(),flags)!=0,"无法定位启动台浮标");
            if resize && self.kind==Kind::Icon {
                let region=CreateEllipticRgn(0,0,r.width(),r.height());
                ensure!(!region.is_null(),"无法创建启动台圆形命中区");
                if SetWindowRgn(h,region,1)==0{DeleteObject(region);anyhow::bail!("无法应用启动台圆形命中区");}
            }
            if self.shown.is_none(){ShowWindow(h,SW_SHOWNOACTIVATE);}
            ensure!(IsWindowVisible(h)!=0,"启动台浮标未显示");
        }
        self.shown=Some(r);
        Ok(())
    }
}

fn clamp(work:Rect,(x,y):Point,(w,h):Point)->Rect{
    Rect::from_size(x.clamp(work.left,(work.right-w).max(work.left)),
        y.clamp(work.top,(work.bottom-h).max(work.top)),w,h)
}
fn rect(screens:&MonitorSet,origin:Option<Point>,kind:Kind)->Option<Rect>{
    let display=origin.and_then(|p|screens.from_point(p.0,p.1)).or_else(||screens.primary())?;
    let work=display.work_rect;
    let (w,h)=kind.physical(display.scale);
    let default=(work.left+(16.*display.scale).round() as i32,work.top+work.height()/2-h/2);
    Some(clamp(work,origin.filter(|p|work.contains(p.0,p.1)).unwrap_or(default),(w,h)))
}
fn menu_rect(screens:&MonitorSet,icon:Rect)->Option<Rect>{
    let p=icon.center();
    let monitor=screens.from_point(p.0,p.1).or_else(||screens.primary())?;
    let work=monitor.work_rect;
    let (w,h)=Kind::Menu.physical(monitor.scale);
    let y=if icon.bottom+6+h<=work.bottom{icon.bottom+6}else{icon.top-6-h};
    Some(clamp(work,(icon.left,y),(w,h)))
}
fn inside(r:Rect,p:Point)->bool{
    let (x,y)=r.center();
    r.contains(p.0,p.1) && (p.0-x).pow(2)+(p.1-y).pow(2)<=(r.width()/2).pow(2)
}

#[derive(Debug)]
struct Gesture{start:Point,origin:Rect,dragged:bool}
impl Gesture {
    fn step(&mut self,p:Point)->Option<Point>{
        self.dragged|=self.start.0.abs_diff(p.0)>=4 || self.start.1.abs_diff(p.1)>=4;
        self.dragged.then(||(self.origin.left.saturating_add(p.0.saturating_sub(self.start.0)),
            self.origin.top.saturating_add(p.1.saturating_sub(self.start.1))))
    }
    fn clicked(&self,p:Point)->bool{!self.dragged&&inside(self.origin,p)}
}

pub struct Badge{
    icon:Layer,menu:Option<Layer>,screens:MonitorSet,enabled:bool,
    saved:Option<Point>,live:Option<Point>,press:Option<Gesture>,
    menu_open:bool,pressed_outside:bool,deadline:Option<Instant>,
}
impl Badge {
    pub async fn new(cx:&mut AsyncApp)->Result<Self>{
        Ok(Self{icon:Layer::new(Kind::Icon,cx).await?,menu:None,screens:monitors::enumerate(),
            enabled:false,saved:None,live:None,press:None,menu_open:false,pressed_outside:false,deadline:None})
    }
    pub fn configure(&mut self,enabled:bool,position:Option<Point>,refresh:bool){
        self.enabled=enabled;
        if refresh {
            self.screens=monitors::enumerate();self.icon.hide();
            if let Some(menu)=&mut self.menu{menu.hide();}
        }
        if self.saved!=position{self.saved=position;self.live=None;}
        if !enabled{self.press=None;self.menu_open=false;self.deadline=None;self.live=None;}
    }

    fn move_preview(&mut self,p:Point){
        if let Some(origin)=self.press.as_mut().and_then(|g|g.step(p)){
            if let Some(display)=self.screens.from_point(p.0,p.1){
                let r=clamp(display.work_rect,origin,Kind::Icon.physical(display.scale));
                self.live=Some((r.left,r.top));
            }
        }
    }
    fn release(&mut self,p:Point)->Option<Action>{
        self.move_preview(p);
        let press=self.press.take()?;
        if press.dragged {self.live.map(Action::Moved)}
        else if press.clicked(p){Some(Action::OpenQuickLauncher)}else{None}
    }
    fn event(&mut self,event:Event)->Option<Action>{
        if !self.enabled{return None;}
        match event{
            Event::OpenQuickLauncher if self.menu_open=>{self.menu_open=false;Some(Action::OpenQuickLauncher)}
            Event::Disable if self.menu_open=>{
                self.menu_open=false;self.enabled=false;self.press=None;Some(Action::Disable)
            }
            Event::Context=>{self.press=None;self.menu_open=!self.menu_open;self.pressed_outside=true;None}
            Event::Press(p)=>{
                if self.menu_open{self.menu_open=false;return None;}
                if let Some(origin)=self.icon.shown.filter(|r|inside(*r,p)){
                    self.press=Some(Gesture{start:p,origin,dragged:false});
                }
                None
            }
            Event::Motion(p)=>{self.move_preview(p);None}
            Event::Release(p)=>self.release(p),
            Event::Tick(at) if self.deadline==Some(at)=>{
                self.deadline=None;
                let Some(p)=monitors::cursor_position()else{self.press=None;self.menu_open=false;return None};
                if self.press.is_some(){
                    // Only sample after a real press on our own HWND, for
                    // release recovery when the pointer is no longer over it.
                    if unsafe{GetAsyncKeyState(VK_LBUTTON as i32)}<0{self.move_preview(p);None}else{self.release(p)}
                }else{
                    if self.menu_open {
                        let any=unsafe{GetAsyncKeyState(VK_LBUTTON as i32)<0||GetAsyncKeyState(VK_RBUTTON as i32)<0};
                        if any && !self.pressed_outside && !self.menu.as_ref().and_then(|m|m.shown).is_some_and(|r|r.contains(p.0,p.1)){
                            self.menu_open=false;
                        }
                        self.pressed_outside=any;
                    }
                    None
                }
            }
            _=>None,
        }
    }
    pub async fn paint(&mut self,cx:&mut AsyncApp)->Result<()>{
        if !self.enabled{self.icon.hide();if let Some(menu)=&mut self.menu{menu.hide();}return Ok(());}
        let r=rect(&self.screens,self.live.or(self.saved),Kind::Icon).context("无可用显示器")?;
        self.icon.show(r)?;
        if self.menu_open{
            let m=menu_rect(&self.screens,r).context("无法定位启动台浮标菜单")?;
            if self.menu.is_none(){self.menu=Some(Layer::new(Kind::Menu,cx).await?);}
            self.menu.as_mut().unwrap().show(m)?;
        }else if let Some(menu)=&mut self.menu{menu.hide();}
        let delay=if self.press.is_some(){15}else if self.menu_open{40}else{
            // A stale menu/gesture wake cannot sample the next unrelated press.
            self.deadline=None;
            return Ok(());
        };
        let delay=Duration::from_millis(delay);
        let deadline=Instant::now()+delay;
        if self.deadline.is_none_or(|d|deadline<d){
            self.deadline=Some(deadline);
            let timer=cx.background_executor().timer(delay);
            cx.background_executor().spawn(async move{timer.await;emit(Event::Tick(deadline));}).detach();
        }
        Ok(())
    }

    /// Both the host event loop and package qualification use the one typed
    /// destination. There is no Workbench handle or remote command here.
    pub fn dispatch_pending(&mut self,panel:crate::home::Panel,cx:&mut AsyncApp)->Result<()>{
        for event in collect(){
            let Some(action)=self.event(event)else{continue;};
            panel.update(cx,|p,w,cx|{
                if !p.jobs.enabled || !p.store.settings().summon.desktop_entry{return;}
                match action {
                    Action::OpenQuickLauncher=>p.open_quick_launcher(w,cx),
                    Action::Disable=>{
                        p.update_settings(|s|s.summon.desktop_entry=false);
                        cx.notify();
                    }
                    Action::Moved(point)=>{
                        p.update_settings(|s|s.summon.desktop_entry_position=Some(point));
                        cx.notify();
                    }
                }
            })?;
        }
        Ok(())
    }

    pub fn check_hwnd(&self)->u64{self.icon.hwnd as u64}
    pub fn menu_visible(&self)->bool{self.menu.as_ref().is_some_and(|l|l.shown.is_some())}
    pub fn validate_native(&self)->Result<()>{
        ensure!(self.icon.shown.is_some() && self.deadline.is_none(),"cold Rolan badge must be visible and idle");
        crate::popup::check_controller(self.icon.hwnd)?;
        let mut bounds=RECT::default();
        let h=self.icon.hwnd as HWND;
        unsafe{
            let dpi=GetDpiForWindow(h);
            ensure!(GetWindowRect(h,&mut bounds)!=0 && (bounds.right-bounds.left,bounds.bottom-bounds.top)
                ==Kind::Icon.physical(dpi as f32/96.),"badge bounds do not match DPI");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn click_and_drag_are_unambiguous_even_after_returning_to_origin(){
        let origin=Rect::from_size(5,5,SIZE,SIZE);
        let p=origin.center();
        let mut gesture=Gesture{start:p,origin,dragged:false};
        assert_eq!(gesture.step((p.0+3,p.1)),None);
        assert!(gesture.clicked(p));
        assert!(gesture.step((p.0+4,p.1)).is_some());
        assert!(gesture.step(p).is_some());
        assert!(!gesture.clicked(p));
        let no_drag=Gesture{start:p,origin,dragged:false};
        assert!(!no_drag.clicked((origin.left,origin.top)));
    }
}
