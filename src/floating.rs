//! MSTSC owns this controller. No launcher or global appearance setting writes here.
use serde::{Serialize,Deserialize};
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
pub enum LeftClick {
    #[default] Workbench,
    QuickLauncher,
    Remote,
}

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(default,deny_unknown_fields)]
pub struct Options {
    pub left_click:LeftClick,
    pub global_hotkeys:bool,
    pub always_show_tabs:bool,
    pub floating_opacity_percent:u8,
    pub position:Option<(i32,i32)>,
}
impl Default for Options {
    fn default()->Self { Self {left_click:LeftClick::Workbench,global_hotkeys:true,always_show_tabs:false,floating_opacity_percent:50,position:None} }
}
impl Options {
    pub fn validate(&self)->anyhow::Result<()>{
        let n=self.floating_opacity_percent;
        anyhow::ensure!((10..=100).contains(&n) && n%5==0,"浮窗不透明度须为 10% 到 100%，每步 5%");
        Ok(())
    }
}

use gpui::{div,prelude::*,px,rgb,size,AsyncApp,Bounds,Context,MouseButton,Window,WindowBackgroundAppearance,WindowBounds,WindowHandle,WindowKind,WindowOptions};
use rolan_core::geometry::{MonitorSet,Rect};
use rolan_platform_windows::{monitors,wake};
use std::{sync::Mutex,time::{Duration,Instant}};
use windows_sys::Win32::{
    Foundation::{HWND,POINT,RECT},
    Graphics::Gdi::{CreateEllipticRgn,DeleteObject,PtInRegion,SetWindowRgn},
    UI::{Controls::WM_MOUSELEAVE,HiDpi::GetDpiForWindow,Input::KeyboardAndMouse::{GetAsyncKeyState,VK_LBUTTON,VK_RBUTTON},WindowsAndMessaging::*}
};
use anyhow::{ensure,Context as _,Result};

type Point=(i32,i32);
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum HoverArea { Ball, Sessions }
#[derive(Clone,Debug,Eq,PartialEq)]
pub enum Action {Pointer(HoverArea,bool),Press,Menu,Top,Open(LeftClick),Home,Host,Close,Quit,Pick(String),Position(Point),Tick(Instant),Rows(Vec<(String,String)>)}
static QUEUE:Mutex<Vec<Action>>=Mutex::new(vec![]);
fn emit(action:Action){QUEUE.lock().unwrap_or_else(|e|e.into_inner()).push(action);wake();}
pub fn native_presence(area:HoverArea,inside:bool){emit(Action::Pointer(area,inside));}
pub fn collect()->Vec<Action>{std::mem::take(&mut *QUEUE.lock().unwrap())}

#[derive(Clone,Copy,PartialEq,Eq,Debug)]
enum Kind{Ball,List,Menu}
impl Kind {
    fn size(self,count:usize)->(i32,i32){
        match self { Self::Ball=>(64,64),Self::Menu=>(180,184),Self::List=>(240,56+36*count.clamp(1,9) as i32)}
    }
    fn physical(self,count:usize,scale:f32)->Point{
        let (w,h)=self.size(count);
        ((w as f32*scale).round() as i32,(h as f32*scale).round() as i32)
    }
}
struct Popup{kind:Kind,alpha:u8,top:bool,rows:Vec<(String,String)>}
fn row(n:usize,text:String,action:Action,menu:bool)->impl IntoElement{
    div().id(("row",n)).w_full().h(px(32.)).flex_none().flex().items_center().px(px(8.)).text_sm()
        .text_color(rgb(0xe5e7eb)).bg(rgb(0x0f172a)).when(menu,|e|e.hover(|e|e.bg(rgb(0x334155))))
        .rounded(px(6.)).cursor_pointer().on_click(move|_,_,_|emit(action.clone()))
        .child(div().truncate().child(text))
}
impl Render for Popup {
    fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement {
        let alpha=self.alpha as f32/100.;
        match self.kind {
            Kind::Ball=>div().id("rdp").size_full().bg(rgb(0x38bdf8)).rounded_full().opacity(alpha)
                .flex().items_center().justify_center().text_color(rgb(0x082f49)).font_weight(gpui::FontWeight::BOLD)
                .cursor_pointer().child("RDP")
                .on_mouse_down(MouseButton::Left,|_,_,_|emit(Action::Press))
                .on_mouse_down(MouseButton::Right,|_,_,_|emit(Action::Menu))
                .into_any_element(),
            Kind::List=>div().id("sessions").size_full().flex().flex_col().p(px(8.)).gap(px(4.))
                .rounded(px(10.)).bg(rgb(0x172033)).opacity(alpha)
                .child(row(0,"Host Desktop".into(),Action::Host,false))
                .when(self.rows.is_empty(),|e|e.child(div().h(px(32.)).text_sm().text_color(rgb(0x94a3b8)).child("No MSTSC windows")))
                .children(self.rows.iter().take(9).enumerate().map(|(i,(id,title))|row(i+1,format!("{}   {title}",i+1),Action::Pick(id.clone()),false)))
                .into_any_element(),
            Kind::Menu=>div().size_full().flex().flex_col().p(px(4.)).gap(px(4.)).rounded(px(8.)).bg(rgb(0x172033))
                .child(row(0,"显示主窗".into(),Action::Home,true))
                .child(row(1,if self.top{"取消置顶"}else{"置顶"}.into(),Action::Top,true))
                .child(row(2,"本机桌面".into(),Action::Host,true))
                .child(row(3,"关闭悬浮控制器".into(),Action::Close,true))
                .child(row(4,"退出".into(),Action::Quit,true)).into_any_element(),
        }
    }
}

#[derive(Clone,Copy,Debug,PartialEq)]
struct Layout {ball:Rect,list:Rect,menu:Rect}
fn clamp(work:Rect,(x,y):Point,(w,h):Point)->Rect{
    Rect::from_size(x.clamp(work.left,(work.right-w).max(work.left)),y.clamp(work.top,(work.bottom-h).max(work.top)),w,h)
}
fn geometry(screens:&MonitorSet,saved:Option<Point>,count:usize)->Option<Layout>{
    let valid=saved.and_then(|p|screens.monitors.iter().find(|m|m.work_rect.contains(p.0,p.1)).map(|m|(m,p)));
    let screen=valid.map(|v|v.0).or_else(||screens.primary())?;
    let work=screen.work_rect;
    let (w,h)=Kind::Ball.physical(count,screen.scale);
    let default=(work.right-w-24,work.top+(work.height() as f32*0.3).round() as i32-h/2);
    let ball=clamp(work,valid.map_or(default,|(_,p)|p),(w,h));
    let (w,h)=Kind::List.physical(count,screen.scale);
    let y=if ball.bottom+8+h<=work.bottom {ball.bottom+8}else{ball.top-8-h};
    let list=clamp(work,(ball.right-w,y),(w,h));
    let (w,h)=Kind::Menu.physical(count,screen.scale);
    let x=if ball.left-2-w>=work.left {ball.left-2-w}else{ball.right+2};
    let menu=clamp(work,(x,ball.top),(w,h));
    Some(Layout{ball,list,menu})
}
fn moved(start:Point,end:Point)->bool {
    start.0.abs_diff(end.0)>=4 || start.1.abs_diff(end.1)>=4
}
fn in_ball(r:Rect,(x,y):Point)->bool {
    let (cx,cy)=r.center();
    r.contains(x,y) && (x-cx).pow(2)+(y-cy).pow(2)<=(r.width()/2).pow(2)
}

pub(crate) fn hover_hit(area:HoverArea,width:i32,height:i32,p:Point)->bool{
    let r=Rect::from_size(0,0,width,height);
    match area{HoverArea::Ball=>in_ball(r,p),HoverArea::Sessions=>r.contains(p.0,p.1)}
}

struct Surface {
    handle:WindowHandle<Popup>,
    hwnd:isize,kind:Kind,
    current:Option<(Rect,bool)>,
}
impl Surface {
    async fn open(kind:Kind,cx:&mut AsyncApp)->Result<Self>{
        let (w,h)=kind.size(0);
        let initial=cx.update(|cx|Bounds::centered(None,size(px(w as f32),px(h as f32)),cx));
        let handle=cx.open_window(WindowOptions {
            window_bounds:Some(WindowBounds::Windowed(initial)),window_background:WindowBackgroundAppearance::Transparent,
            titlebar:None,show:false,focus:false,is_resizable:false,is_minimizable:false,is_movable:false,kind:WindowKind::PopUp,
            ..Default::default()
        },move|win,cx|{
            win.on_window_should_close(cx,|_,_|false);
            cx.new(|_|Popup{kind,alpha:50,top:true,rows:Vec::new()})
        }).await?;
        let hwnd=handle.update(cx,|_,win,_|rolan_ui::window::native_handle(win))?.context("没有 Windows 原生句柄")? as isize;
        crate::startup_trace::auxiliary(hwnd as HWND,crate::startup_trace::Role::RdpController);
        // GPUI initially uses CW_USEDEFAULT for hidden windows. Replace any
        // implicit overlapped frame before sizing, never take foreground focus.
        unsafe {
            let h=hwnd as HWND;
            let ex=GetWindowLongPtrW(h,GWL_EXSTYLE);
            SetWindowLongPtrW(h,GWL_EXSTYLE,ex|(WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE) as isize);
            let style=GetWindowLongPtrW(h,GWL_STYLE) as u32;
            SetWindowLongPtrW(h,GWL_STYLE,((style&!(WS_CAPTION|WS_THICKFRAME|WS_SYSMENU|WS_MAXIMIZEBOX|WS_MINIMIZEBOX))|WS_POPUP) as isize);
        }
        use crate::popup::Role;
        crate::popup::install(hwnd as u64,match kind{Kind::Ball=>Role::Ball,Kind::List=>Role::Sessions,Kind::Menu=>Role::Controller})?;
        Ok(Self{handle,hwnd,kind,current:None})
    }
    fn hide(&mut self){
        if self.current.take().is_some(){unsafe{ShowWindow(self.hwnd as HWND,SW_HIDE);}}
    }
    fn show(&mut self,r:Rect,top:bool,n:usize)->Result<()>{
        if self.current==Some((r,top)){return Ok(())}
        let z=if top {HWND_TOPMOST}else{HWND_NOTOPMOST};
        let hwnd=self.hwnd as HWND;
        // SAFETY: called on GPUI event thread with the live handle. USER32 takes
        // ownership of a successful region. Hidden-popup placement is explicit.
        unsafe {
            let resize=self.current.is_none_or(|(prev,_)|prev.width()!=r.width()||prev.height()!=r.height());
            let mut flags=SWP_NOACTIVATE|SWP_NOOWNERZORDER;
            if resize{flags|=SWP_FRAMECHANGED;}
            if self.current.is_some_and(|(_,old)|old==top){flags|=SWP_NOZORDER;}
            ensure!(SetWindowPos(hwnd,z,r.left,r.top,r.width(),r.height(),flags)!=0,"放置浮窗失败");
            let scale=GetDpiForWindow(hwnd) as f32/96.;
            ensure!(scale>0.,"读取 DPI 失败");
            let (w,h)=self.kind.physical(n,scale);
            if (w,h)!=(r.width(),r.height()){
                ensure!(SetWindowPos(hwnd,z,r.left,r.top,w,h,flags)!=0,"调整浮窗 DPI 失败");
            }
            let mut actual=RECT::default();
            ensure!(GetWindowRect(hwnd,&mut actual)!=0 && (actual.right-actual.left,actual.bottom-actual.top)==(w,h),"系统未接受浮窗物理尺寸");
            if self.kind==Kind::Ball && (resize || w!=r.width() || h!=r.height()) {
                let region=CreateEllipticRgn(0,0,w,h);
                ensure!(!region.is_null(),"创建圆形命中区失败");
                if PtInRegion(region,0,0)!=0 || PtInRegion(region,w/2,h/2)==0 || SetWindowRgn(hwnd,region,1)==0{
                    DeleteObject(region);anyhow::bail!("应用圆形命中区失败");
                }
            }
            if self.current.is_none(){ShowWindow(hwnd,SW_SHOWNOACTIVATE);}
            ensure!(IsWindowVisible(hwnd)!=0 && GetWindowLongPtrW(hwnd,GWL_EXSTYLE)&WS_EX_NOACTIVATE as isize!=0,"浮窗不可见或有激活风险");
            ensure!(GetWindowRect(hwnd,&mut actual)!=0 && (actual.right-actual.left,actual.bottom-actual.top)==(w,h),"显示后尺寸不符");
            self.current=Some((Rect::from_size(actual.left,actual.top,w,h),top));
        }
        Ok(())
    }
}

// A 1s session refresh must never defer a 15ms drag. A superseded
// timer may wake once but its stale deadline cannot spawn a second loop.
fn arm_earlier(armed:&mut Option<Instant>,deadline:Instant)->bool{
    if armed.is_some_and(|current|current<=deadline){return false;}
    *armed=Some(deadline);true
}
const LEAVE_GRACE:Duration=Duration::from_millis(500);
struct Hover {
    last:Instant,open:bool,ball:bool,list:bool,wait_for_exit:bool,
}
impl Hover {
    fn new(now:Instant)->Self{Self{last:now,open:false,ball:false,list:false,wait_for_exit:false}}
    fn hide(&mut self){
        self.open=false;
        self.wait_for_exit=self.ball;
        self.list=false;
    }
    /// Reflect exact visible input surfaces. A hidden list cannot open itself.
    /// Return true only on a new allowed ball entry, to re-arm a manually closed list.
    fn sample(&mut self,now:Instant,ball:bool,list:bool,menu:bool)->bool{
        let entering=ball&&!self.ball;
        let left=(self.ball||self.list)&&!(ball||list);
        self.ball=ball;self.list=list;
        if !ball{self.wait_for_exit=false;}
        if menu{return false;}
        if entering && !self.wait_for_exit{
            self.open=true;self.last=now;return true;
        }
        if self.open {
            if ball||list||left{self.last=now;}
            else if now.saturating_duration_since(self.last)>=LEAVE_GRACE{self.open=false;}
        }
        false
    }
}
struct Drag{start:Point, origin:Point, moved:bool}
pub struct Deck {
    ball:Surface,list:Surface,menu:Surface,screens:MonitorSet,
    prefs:Options, enabled:bool,top:bool,menu_open:bool,hover:Hover,
    drag:Option<Drag>,down:bool,armed:Option<Instant>,scan:bool,last_scan:Option<Instant>,live_position:Option<Point>,
    rows:Vec<(String,String)>,dirty:bool,forced_collapse:bool,
}
impl Deck {
    pub async fn new(cx:&mut AsyncApp)->Result<Self>{
        let ball=Surface::open(Kind::Ball,cx).await?;
        let list=Surface::open(Kind::List,cx).await?;
        let menu=Surface::open(Kind::Menu,cx).await?;
        Ok(Self{ball,list,menu,screens:monitors::enumerate(),prefs:Options::default(),enabled:false,
            top:true,menu_open:false,hover:Hover::new(Instant::now()),drag:None,down:false,armed:None,live_position:None,
            scan:false,last_scan:None,rows:vec![],dirty:true,forced_collapse:false})
    }
    pub fn refresh(&mut self){
        self.screens=monitors::enumerate();
        self.ball.hide();self.list.hide();self.menu.hide();self.dirty=true;
    }
    pub fn configure(&mut self,enabled:bool,prefs:&Options){
        if self.enabled!=enabled || self.prefs!=*prefs {
            self.enabled=enabled;
            // A drag uses live coordinates independent of the asynchronous
            // settings transaction. Replaying the previous snapshot must not
            // snap the window back between mouse-down and persisted mouse-up.
            if !enabled || self.prefs.position!=prefs.position{self.live_position=None;}
            self.prefs=prefs.clone();self.dirty=true;
            if !enabled {self.collapse();self.hover=Hover::new(Instant::now());self.armed=None;self.drag=None;self.rows.clear();self.last_scan=None;}
            if enabled && prefs.always_show_tabs {self.forced_collapse=false;}
        }
    }
    pub fn collapse(&mut self){self.hover.hide();self.menu_open=false;self.forced_collapse=true;}
    fn list_open(&self)->bool{
        !self.menu_open && (self.hover.open || (self.prefs.always_show_tabs && !self.forced_collapse))
    }
    fn layout(&self)->Option<Layout>{geometry(&self.screens,self.live_position.or(self.prefs.position),self.rows.len())}
    fn accepts_list_pointer(&self)->bool{self.list_open() && self.list.current.is_some()}
    fn observe_pointer(&mut self,now:Instant,ball:bool,list:bool){
        if self.hover.sample(now,ball,list,self.menu_open){self.forced_collapse=false;}
    }
    fn sample_visible_windows(&mut self,now:Instant,p:Point){
        // The native shell identifies the window at the physical pointer.
        // Do not count covered surfaces, clipped corners or a hidden list.
        let top=unsafe{WindowFromPoint(POINT{x:p.0,y:p.1})} as isize;
        let ball=top==self.ball.hwnd && self.ball.current.is_some_and(|(r,_)|in_ball(r,p));
        let list=top==self.list.hwnd && self.accepts_list_pointer();
        if !ball{crate::popup::hover_fallback(self.ball.hwnd,true);}
        if !list{crate::popup::hover_fallback(self.list.hwnd,true);}
        self.observe_pointer(now,ball,list);
    }
    /// UI events enter only through these typed decisions. A missed mouse-up is
    /// recovered by the drag timer, never by a process-wide keyboard hook.
    pub fn react(&mut self,action:Action)->Option<Action>{
        if let Action::Tick(deadline)=&action {
            if self.armed!=Some(*deadline){return None;}
            self.armed=None;
        }
        if matches!(action,Action::Rows(_)){self.scan=false;}
        if !self.enabled{return None;}
        let layout=self.layout()?;
        let now=Instant::now();
        match action{
            Action::Pointer(HoverArea::Ball,inside)=>{
                if !inside || self.ball.current.is_some(){self.observe_pointer(now,inside,self.hover.list);}
            }
            Action::Pointer(HoverArea::Sessions,inside)=>{
                let eligible=inside&&self.accepts_list_pointer();
                self.observe_pointer(now,self.hover.ball,eligible);
            }
            Action::Press=>{
                if self.menu_open{self.menu_open=false;return None;}
                self.drag=monitors::cursor_position().map(|p|Drag{start:p,origin:(layout.ball.left,layout.ball.top),moved:false});
            }
            Action::Menu=>{self.menu_open=!self.menu_open;self.hover.hide();self.down=true;}
            Action::Top=>{self.top=!self.top;self.menu_open=false;self.dirty=true;}
            Action::Rows(rows)=>{if self.rows!=rows {self.rows=rows;self.dirty=true;}}
            Action::Tick(_)=>{
                let Some(point)=monitors::cursor_position() else{self.drag=None;self.menu_open=false;self.hover.hide();return None};
                let (left,right)=if self.drag.is_some()||self.menu_open{
                    unsafe{(GetAsyncKeyState(VK_LBUTTON as i32)<0,GetAsyncKeyState(VK_RBUTTON as i32)<0)}
                }else{(false,false)};
                if let Some(drag)=self.drag.as_mut(){
                    drag.moved|=moved(drag.start,point);
                    if drag.moved {
                        let p=(drag.origin.0+point.0-drag.start.0,drag.origin.1+point.1-drag.start.1);
                        if let Some(screen)=self.screens.from_point(point.0,point.1){
                            let r=clamp(screen.work_rect,p,Kind::Ball.physical(0,screen.scale));
                            self.live_position=Some((r.left,r.top));
                        }
                    }
                    if !left {
                        let moved=drag.moved;
                        self.drag=None;
                        if moved{return self.live_position.map(Action::Position);}
                        self.collapse();
                        return Some(Action::Open(self.prefs.left_click));
                    }
                }
                if self.menu_open{
                    if (left||right) && !self.down && !layout.menu.contains(point.0,point.1) && !in_ball(layout.ball,point) {self.menu_open=false;}
                    self.down=left||right;
                }
                if self.drag.is_some(){self.hover.last=now;}
                else{self.sample_visible_windows(now,point);}
            }
            Action::Home|Action::Host|Action::Quit|Action::Close|Action::Pick(_)=>{self.collapse();return Some(action);}
            _=>{}
        }
        None
    }
    pub fn paint(&mut self,cx:&mut AsyncApp)->Result<()>{self.paint_native(cx,true)}
    fn paint_native(&mut self,cx:&mut AsyncApp,scan_sessions:bool)->Result<()>{
        if !self.enabled{self.ball.hide();self.list.hide();self.menu.hide();return Ok(());}
        let r=self.layout().context("系统未报告可用显示器")?;
        if self.dirty {
            for s in [&self.ball,&self.list,&self.menu]{
                s.handle.update(cx,|p,_,cx|{
                    p.top=self.top;p.alpha=self.prefs.floating_opacity_percent;
                    if p.kind==Kind::List {p.rows=self.rows.clone();}
                    cx.notify();
                })?;
            }
            self.dirty=false;
        }
        let n=self.rows.len();
        let revealed=self.ball.current.is_none();
        self.ball.show(r.ball,self.top,n)?;
        if revealed && !self.menu_open{
            if let Some(point)=monitors::cursor_position(){self.sample_visible_windows(Instant::now(),point);}
        }
        if self.menu_open{self.menu.show(r.menu,self.top,n)?;}else{self.menu.hide();}
        if self.list_open(){self.list.show(r.list,self.top,n)?;}else{self.list.hide();}
        if scan_sessions && self.list_open() && !self.scan && self.last_scan.is_none_or(|when|when.elapsed()>=Duration::from_secs(1)){
            self.scan=true;self.last_scan=Some(Instant::now());
            cx.background_executor().spawn(async{
                let rows=crate::remote::native::sessions().unwrap_or_default().into_iter().take(9)
                    .map(|s|(format!("{}:{}",s.pid,s.hwnd),s.title)).collect();
                emit(Action::Rows(rows));
            }).detach();
        }
        let recovering_leave=self.hover.wait_for_exit && crate::popup::hover_fallback(self.ball.hwnd,false);
        let delay=if self.drag.is_some(){15}else if self.menu_open{40}else if self.hover.open||recovering_leave{60}
            else if self.list_open(){1000}else{return Ok(())};
        let delay=Duration::from_millis(delay);
        let deadline=Instant::now()+delay;
        if arm_earlier(&mut self.armed,deadline){
            let timer=cx.background_executor().timer(delay);
            cx.background_executor().spawn(async move{timer.await;emit(Action::Tick(deadline));}).detach();
        }
        Ok(())
    }
    /// Drive the real ball only after it has painted, without injecting
    /// global mouse input or scanning a user's remote sessions.
    pub async fn check_left(&mut self, cx: &mut AsyncApp, destination: LeftClick) -> Result<LeftClick> {
        let prefs = Options { left_click: destination, ..Options::default() };
        self.configure(true, &prefs);
        self.paint_native(cx, false)?;
        cx.background_executor().timer(Duration::from_millis(120)).await;
        let _ = collect();
        let r = self.ball.current.context("RDP ball not visible")?.0;
        let center = (r.width()/2 | ((r.height()/2)<<16)) as isize;
        // SAFETY: this is the disposable controller's own UI-thread HWND.
        unsafe {
            let h = self.ball.hwnd as HWND;
            SendMessageW(h, WM_MOUSEMOVE, 0, center);
            SendMessageW(h, WM_LBUTTONDOWN, 1, center);
            SendMessageW(h, WM_LBUTTONUP, 0, center);
        }
        for event in collect() { self.react(event); }
        ensure!(self.drag.is_some(), "RDP left press not delivered");
        self.paint_native(cx, false)?;
        let deadline = self.armed.context("no drag timer armed")?;
        let action = self.react(Action::Tick(deadline));
        ensure!(action == Some(Action::Open(destination)) && !self.list_open(),
            "ball release did not route the configured left action: {action:?}");
        self.configure(false, &Options::default());
        self.paint_native(cx, false)?;
        let Some(Action::Open(target)) = action else { unreachable!() };
        Ok(target)
    }

    /// Exercise the same placement and region code that serves actual users.
    pub fn smoke(&mut self,cx:&mut AsyncApp)->Result<Vec<String>>{
        let mut initial=Options::default();
        if let (Some(p),Some(screen))=(monitors::cursor_position(),self.screens.primary()){
            if geometry(&self.screens,None,0).is_some_and(|r|in_ball(r.ball,p)){
                initial.position=Some((screen.work_rect.left+8,screen.work_rect.top+8));
            }
        }
        self.configure(true,&initial);
        let original=unsafe{GetForegroundWindow()};
        let mut observations=vec![];
        self.last_scan=Some(Instant::now());
        self.paint_native(cx,false)?;
        ensure!(self.list.current.is_none() && self.armed.is_none(),"冷启动收起时不应有指针轮询");
        let _=collect();
        let h=self.ball.hwnd as HWND;
        let r=self.ball.current.unwrap().0;
        let center=(r.width()/2 | ((r.height()/2)<<16)) as isize;
        unsafe{
            SendMessageW(h,WM_MOUSEMOVE,0,0); // Outside the circular hit zone.
            SendMessageW(self.list.hwnd as HWND,WM_MOUSEMOVE,0,center); // Not visible yet.
        }
        ensure!(!collect().iter().any(|a|matches!(a,Action::Pointer(_,true))),"隐藏窗口或圆球透明角不应触发 hover");
        unsafe{SendMessageW(h,WM_MOUSEMOVE,0,center);}
        let incoming=collect();
        ensure!(incoming.iter().any(|a|*a==Action::Pointer(HoverArea::Ball,true)),"冷启动 HWND 未收到原生 hover");
        for event in incoming{self.react(event);}
        self.paint_native(cx,false)?;
        ensure!(self.list.current.is_some(),"首个原生 hover 未打开会话列表");
        unsafe{SendMessageW(self.list.hwnd as HWND,WM_MOUSEMOVE,0,center);}
        let list_events=collect();
        ensure!(list_events.iter().any(|a|*a==Action::Pointer(HoverArea::Sessions,true)),"可见列表 HWND 缺少原生 hover");
        for event in list_events{self.react(event);}
        ensure!(self.hover.list && self.list_open(),"移至列表时不应收起");
        self.collapse();
        self.paint_native(cx,false)?;
        unsafe{SendMessageW(h,WM_MOUSEMOVE,0,center);}
        for event in collect(){self.react(event);}
        ensure!(!self.list_open(),"主动收起后仍在圆球内不应立即重开");
        unsafe{SendMessageW(h,WM_MOUSELEAVE,0,0);}
        for event in collect(){self.react(event);}
        unsafe{SendMessageW(h,WM_MOUSEMOVE,0,center);}
        for event in collect(){self.react(event);}
        ensure!(self.list_open(),"离开再进入圆球后应重新展开");
        observations.push("native hover: first visible nonactivating HWND, opens on entry, recloses until exit/reentry".into());
        for n in [0,1,9,10] {
            self.rows=(0..n).map(|i|(i.to_string(),format!("sample {i}"))).collect();
            self.last_scan=Some(Instant::now());
            self.hover.open=true;self.dirty=true;self.paint_native(cx,false)?;
            for s in [&self.ball,&self.list]{
                let h=s.hwnd as HWND;let mut actual=RECT::default();
                unsafe{
                    let dpi=GetDpiForWindow(h);
                    ensure!(GetWindowRect(h,&mut actual)!=0,"读取尺寸失败");
                    let dimensions=(actual.right-actual.left,actual.bottom-actual.top);
                    ensure!(dimensions==s.kind.physical(n,dpi as f32/96.),"尺寸与 GPUI 逻辑值不符");
                    ensure!(GetWindowLongPtrW(h,GWL_EXSTYLE)&WS_EX_TOPMOST as isize!=0,"置顶未生效");
                    observations.push(format!("{:?} count={n} DPI={dpi} size={dimensions:?}",s.kind));
                }
            }
        }
        let pinned=Options{always_show_tabs:true,..initial};
        self.configure(true,&pinned);
        self.hover.hide();
        self.paint_native(cx,false)?;
        ensure!(self.list.current.is_some(),"常显开启时不要求 pointer 进入");
        self.react(Action::Menu);self.paint_native(cx,false)?;
        ensure!(self.menu.current.is_some() && self.list.current.is_none(),"右键菜单必须独立遮盖会话列表");
        self.react(Action::Menu);self.paint_native(cx,false)?;
        ensure!(self.menu.current.is_none() && self.list.current.is_some(),"退出菜单后恢复常显列表");
        for surface in [&self.ball,&self.list,&self.menu]{crate::popup::check_controller(surface.hwnd)?;}
        observations.push("controller WM_MOUSEACTIVATE: 3 windows x 2 buttons = MA_NOACTIVATE (click retained)".to_string());
        let foreground=unsafe{GetForegroundWindow()};
        ensure!(foreground==original || ![self.ball.hwnd,self.list.hwnd,self.menu.hwnd].contains(&(foreground as isize)),"浮窗抢占焦点");
        self.configure(false,&Options::default());self.paint_native(cx,false)?;
        Ok(observations)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use rolan_core::geometry::MonitorInfo;
    fn screen(left:i32,scale:f32)->MonitorInfo{
        let bounds=Rect::from_size(left,0,1600,900);
        MonitorInfo{key:left.to_string(),monitor_rect:bounds,work_rect:bounds,scale,is_primary:left==0}
    }
    #[test] fn legacy_left_click_and_persisted_named_choices_are_independent_of_hover(){
        let old:Options=serde_json::from_str(r#"{"always_show_tabs":true,"position":[-400,76]}"#).unwrap();
        assert_eq!(old.left_click,LeftClick::Workbench);
        for left_click in [LeftClick::Workbench,LeftClick::QuickLauncher,LeftClick::Remote] {
            let o=Options{left_click,..old.clone()};
            let v=serde_json::to_vec(&o).unwrap();
            let round:Options=serde_json::from_slice(&v).unwrap();
            assert_eq!(round,o);
        }
        assert!(serde_json::from_str::<Options>(r#"{"left_click":"quit"}"#).is_err());
    }
    #[test] fn drag_preempts_list_refresh_but_no_duplicate_timer(){
        let now=Instant::now();
        let mut armed=None;
        assert!(arm_earlier(&mut armed,now+Duration::from_secs(1)));
        assert!(arm_earlier(&mut armed,now+Duration::from_millis(15)));
        assert!(!arm_earlier(&mut armed,now+Duration::from_millis(60)));
        assert_eq!(armed,Some(now+Duration::from_millis(15)));
    }
    #[test] fn physical_rows_flip_drag_and_mixed_dpi(){
        let screens=MonitorSet::new(vec![screen(0,1.),screen(-1900,1.5)]);
        for (n,height) in [(0,92),(1,92),(9,380),(10,380)]{
            let r=geometry(&screens,None,n).unwrap();
            assert_eq!((r.ball.width(),r.ball.height(),r.ball.right),(64,64,1576));
            assert_eq!(r.list.height(),height);assert_eq!(r.list.right,r.ball.right);
            assert_eq!(r.list.top-r.ball.bottom,8);assert_eq!(r.ball.left-r.menu.right,2);
            let second=geometry(&screens,Some((-1200,780)),n).unwrap();
            assert_eq!(second.ball.width(),96);assert_eq!(second.list.height(),height*3/2);
            assert_eq!(second.ball.top-second.list.bottom,8);
        }
        let gap=geometry(&screens,Some((-200,0)),1).unwrap();
        assert_eq!(gap,geometry(&screens,None,1).unwrap());
        let left=geometry(&screens,Some((0,0)),1).unwrap();
        assert_eq!(left.menu.left,left.ball.right+2);
        assert!(!in_ball(left.ball,(0,0)));assert!(in_ball(left.ball,(32,32)));
        assert!(!moved((10,10),(13,13)));assert!(moved((10,10),(14,10)));assert!(moved((10,10),(10,6)));
    }
    #[test] fn hover_crosses_gap_stays_on_visible_list_and_expires_at_exact_grace(){
        let t=Instant::now();
        let mut hover=Hover::new(t);
        assert!(hover.sample(t,true,false,false));
        hover.sample(t+Duration::from_millis(10),false,false,false);
        hover.sample(t+Duration::from_millis(499),false,false,false);
        assert!(hover.open,"球到列表的物理间隙不应闪退");
        hover.sample(t+Duration::from_millis(500),false,true,false);
        assert!(hover.open);
        hover.sample(t+Duration::from_secs(10),false,true,false);
        assert!(hover.open);
        hover.sample(t+Duration::from_secs(11),false,false,false);
        hover.sample(t+Duration::from_millis(11499),false,false,false);
        assert!(hover.open);
        hover.sample(t+Duration::from_millis(11500),false,false,false);
        assert!(!hover.open);
        hover.sample(t+Duration::from_millis(12000),false,true,false);
        assert!(!hover.open,"列表不能自行唤出");
    }
    #[test] fn hover_respects_explicit_dismissal_and_open_context_menu(){
        let t=Instant::now();
        let mut hover=Hover::new(t);
        hover.sample(t,true,false,false);
        hover.hide();
        hover.sample(t,true,false,false);
        assert!(!hover.open);
        hover.sample(t,false,false,false);
        hover.sample(t,true,false,true);
        assert!(!hover.open);
        hover.sample(t,true,false,false);
        assert!(!hover.open,"关闭菜单不能把未离开的圆球当成重入");
        hover.sample(t,false,false,false);
        assert!(hover.sample(t,true,false,false));
    }
    #[test]fn opacity_steps_are_not_a_theme_value(){
        for i in 0..=101{
            let options=Options{floating_opacity_percent:i,..Default::default()};
            assert_eq!(options.validate().is_ok(),(10..=100).contains(&i) && i%5==0);
        }
        assert_eq!(Options::default().floating_opacity_percent,50);
    }
}
