//! Narrow per-HWND adaptation for GPUI's Windows popup styles. No hooks on
//! other windows, no pointer to application state, and no synthetic OS input.
use anyhow::{ensure, Result};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    System::Threading::GetCurrentThreadId,
    UI::{HiDpi::GetDpiForWindow, Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
         WindowsAndMessaging::*},
};

#[derive(Clone,Copy,PartialEq,Eq)]
#[repr(usize)]
pub enum Role{ Controller=1, Launcher=2 }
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
            RemoveWindowSubclass(hwnd,Some(popup_proc),id);
        }else if role==Role::Controller as usize && msg==WM_MOUSEACTIVATE {
            // GPUI's default is MA_ACTIVATE even with WS_EX_NOACTIVATE.
            // Do not use MA_NOACTIVATEANDEAT: GPUI must still get the click.
            return MA_NOACTIVATE as isize;
        }else if role==Role::Launcher as usize{
            match msg {
                // WS_THICKFRAME is required by USER32 for native sizing.
                // Preserve the borderless client geometry and draw it in GPUI.
                WM_NCCALCSIZE=>return 0,
                WM_NCHITTEST if IsZoomed(hwnd)==0=>{
                    let mut r=RECT::default();
                    if GetWindowRect(hwnd,&mut r)!=0{
                        let (x,y)=point(l);
                        let edge=(GetDpiForWindow(hwnd).max(96)*6).div_ceil(96) as i32;
                        if let Some(hit)=resize_hit(r,x,y,edge){return hit as isize;}
                    }
                }
                // An edge press belongs to the system size loop, not to a
                // nearby button, marquee or draggable group in the client.
                WM_NCLBUTTONDOWN if matches!(w as u32,HTLEFT|HTRIGHT|HTTOP|HTTOPLEFT|HTTOPRIGHT|HTBOTTOM|HTBOTTOMLEFT|HTBOTTOMRIGHT)=>{
                    return DefWindowProcW(hwnd,msg,w,l);
                }
                _=>{}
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

/// A first-visible workbench must accept native caption movement before any
/// hide/restore. Use the system keyboard Move command and messages directed
/// exclusively to our temporary HWND; never inject shared keyboard input.
pub fn check_workbench(raw:u64)->Result<String>{
    use windows_sys::Win32::{Foundation::POINT,Graphics::Gdi::ClientToScreen,
        System::Threading::GetCurrentProcessId,UI::Input::KeyboardAndMouse::{VK_RIGHT,VK_RETURN}};
    let h=raw as HWND;
    let mut r=RECT::default();
    let mut at=POINT::default();
    let mut owner=0;
    // SAFETY: called only for the freshly opened, isolated --check-package main window.
    unsafe{
        GetWindowThreadProcessId(h,&mut owner);
        ensure!(owner==GetCurrentProcessId() && IsWindowVisible(h)!=0 && IsIconic(h)==0,
            "首开工作台 HWND 不可见");
        ensure!(GetWindowLongPtrW(h,GWL_STYLE)&WS_CAPTION as isize==WS_CAPTION as isize &&
            GetWindowRect(h,&mut r)!=0 && ClientToScreen(h,&mut at)!=0,"首开工作台无原生标题栏");
        let p=(r.left+(r.right-r.left)/2,r.top+(at.y-r.top)*2/3);
        let coord=(p.0 as u16 as u32 | (p.1 as u16 as u32)<<16) as isize;
        ensure!(SendMessageW(h,WM_NCHITTEST,0,coord)==HTCAPTION as isize,"首开工作台标题命中不允许拖动");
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
        let mut moved=RECT::default();
        ensure!(GetWindowRect(h,&mut moved)!=0 && (moved.left!=r.left || moved.top!=r.top),
            "首挂 Win32 Move 未改变实际窗口位置");
        Ok(format!("workbench cold HWND caption/native move passed; delta=({},{}); no prior hide/restore",moved.left-r.left,moved.top-r.top))
    }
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
