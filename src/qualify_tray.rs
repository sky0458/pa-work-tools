//! Package checks for the notification area, not for either GPUI float.
use std::time::{Duration,Instant};
use anyhow::{Context as _,Result,ensure};
use gpui::{AsyncApp,WindowHandle};
use rolan_platform::{TrayCommand,tray::TrayProtocol};
use rolan_platform_windows::tray::{TRAY_CALLBACK_MESSAGE,TRAY_ICON_ID,TRAY_KEY_SELECT};
use windows_sys::Win32::{
    Foundation::HWND,System::Threading::GetCurrentProcessId,
    UI::{Input::KeyboardAndMouse::{GetDoubleClickTime,VK_ESCAPE},
        Shell::{NIM_DELETE,NIN_SELECT,NOTIFYICONDATAW,Shell_NotifyIconW},
        WindowsAndMessaging::*},
};
use crate::{home::{Home,Panel}, store::{Settings,TrayDoubleClick}};

const PULSE:Duration=Duration::from_millis(15);
async fn wait(cx:&mut AsyncApp,limit:Duration,reason:&str,mut condition:impl FnMut(&mut AsyncApp)->Result<bool>)->Result<()>{
    let until=Instant::now()+limit;
    loop{
        if condition(cx)?{return Ok(());}
        ensure!(Instant::now()<until,"{reason}");
        cx.background_executor().timer(PULSE).await;
    }
}
fn owned(raw:u64)->Result<(HWND,u32)>{
    let hwnd=raw as HWND;
    let mut pid=0;
    // SAFETY: the OS supplies the process/thread identity for the HWND.
    let thread=unsafe{GetWindowThreadProcessId(hwnd,&mut pid)};
    ensure!(thread!=0 && pid==unsafe{GetCurrentProcessId()},"tray qualification can target only this process's windows");
    Ok((hwnd,thread))
}
fn send(raw:u64,msg:u32,w:usize,l:isize)->Result<()>{
    let (h,_)=owned(raw)?;
    // SAFETY: an actual owned HWND, scalar packed shell data, bounded send.
    let mut response=0;
    ensure!(unsafe{SendMessageTimeoutW(h,msg,w,l,SMTO_ABORTIFHUNG,900,&mut response)}!=0,
        "tray window did not return promptly from the Shell callback");
    Ok(())
}
fn native_menu(raw:u64)->Result<bool>{
    let(h,thread)=owned(raw)?;
    let mut info=GUITHREADINFO{cbSize:std::mem::size_of::<GUITHREADINFO>() as u32,..Default::default()};
    // The application's HWND must own an actual native modal popup, not
    // just have returned a decoded context command.
    ensure!(unsafe{GetGUIThreadInfo(thread,&mut info)}!=0,"cannot observe the owned tray thread");
    Ok(info.hwndMenuOwner==h && (info.flags&(GUI_INMENUMODE|GUI_POPUPMENUMODE))!=0)
}
fn menu_key(raw:u64,key:u16)->Result<()>{
    let(h,_)=owned(raw)?;
    ensure!(native_menu(raw)?,"tray menu ended before receiving the local menu key");
    // No SendInput/GetAsyncKeyState or other processes. USER32 tracks its
    // native menu using the message queue of this specific owner.
    unsafe{
        ensure!(PostMessageW(h,WM_KEYDOWN,key as usize,1)!=0,"cannot send menu key down");
        ensure!(PostMessageW(h,WM_KEYUP,key as usize,1)!=0,"cannot send menu key up");
    }
    Ok(())
}
fn v4(raw:u64,event:u32)->Result<()>{
    send(raw,TRAY_CALLBACK_MESSAGE,u32::MAX as usize,((TRAY_ICON_ID<<16)|event) as isize)
}
fn commands(panel:Panel,cx:&mut AsyncApp)->Result<Vec<TrayCommand>>{
    panel.update(cx,|p,_,_|p.services.tray.poll_commands())
}
async fn take(panel:Panel,cx:&mut AsyncApp,wanted:TrayCommand,why:&str)->Result<()>{
    wait(cx,Duration::from_secs(2),why,|cx|Ok(commands(panel,cx)?.contains(&wanted))).await
}
fn activation_commands(panel:Panel,cx:&mut AsyncApp)->Result<Vec<TrayCommand>>{
    Ok(commands(panel,cx)?.into_iter()
        .filter(|c| matches!(c,TrayCommand::Toggle|TrayCommand::DoubleClick|TrayCommand::Workbench))
        .collect())
}
fn expect_activation(panel:Panel,cx:&mut AsyncApp,expected:&[TrayCommand])->Result<()>{
    let found=activation_commands(panel,cx)?;
    ensure!(found==expected,"unexpected tray route; expected {expected:?}, received {found:?}");
    Ok(())
}
fn first_release(raw:u64,semantic_first:bool)->Result<()>{
    v4(raw,WM_LBUTTONDOWN)?;
    let sequence=if semantic_first{[NIN_SELECT,WM_LBUTTONUP]}else{[WM_LBUTTONUP,NIN_SELECT]};
    for event in sequence{v4(raw,event)?;}
    Ok(())
}
fn double_tail(raw:u64)->Result<()>{
    // Both documented raw tail and duplicate semantic callbacks are allowed
    // by the decoder. They must not prompt a later second action.
    for event in [NIN_SELECT,WM_LBUTTONUP,NIN_SELECT]{v4(raw,event)?;}
    Ok(())
}
async fn quiet_after_double_time(panel:Panel,cx:&mut AsyncApp,double_time:Duration)->Result<()>{
    cx.background_executor().timer(double_time+PULSE*5).await;
    expect_activation(panel,cx,&[])
}
async fn click_settings(main:WindowHandle<Home>,cx:&mut AsyncApp,home:u64,choice:TrayDoubleClick)->Result<()>{
    let (probe,root,mut expected)=main.update(cx,|h,w,cx|{
        (h.check_tray_settings_begin(w,cx),h.desk.root.clone(),h.prefs.clone())
    })?;
    ensure!(expected.tray_double_click!=choice,"test must change the setting");
    let selected=usize::from(choice==TrayDoubleClick::QuickLauncher);
    let mut point=None;
    wait(cx,Duration::from_secs(2),"tray setting button did not paint",|cx|{
        point=main.update(cx,|_,w,_|probe.get()[selected].map(|p|{
            let dpi=w.scale_factor();
            ((f32::from(p.x)*dpi).round() as i32,(f32::from(p.y)*dpi).round() as i32)
        }))?;
        Ok(point.is_some())
    }).await?;
    crate::workbench_caption::check_client_click(home,point.unwrap())?;
    wait(cx,Duration::from_secs(3),"clicking the painted tray option did not commit",|cx|
        main.update(cx,|h,_,_|h.prefs.tray_double_click==choice)).await?;
    main.update(cx,|h,_,_|h.check_tray_settings_end())?;
    expected.tray_double_click=choice;
    ensure!(Settings::load(&root)?==expected,"reopened profile changed outside the selected tray action");
    Ok(())
}

async fn cycle_context(raw:u64,cx:&mut AsyncApp)->Result<()>{
    v4(raw,WM_CONTEXTMENU)?;
    wait(cx,Duration::from_secs(2),"WM_CONTEXTMENU did not open an actual USER32 tray menu",|_|native_menu(raw)).await
}
fn invoke_native_menu_item(raw:u64,label:&str)->Result<()>{
    use std::ffi::c_void;
    use windows::{core::{GUID,HRESULT,Interface,s,w},
        Win32::{Foundation::{FreeLibrary,HMODULE,HWND as RustHwnd},
            System::{LibraryLoader::{GetProcAddress,LOAD_LIBRARY_SEARCH_SYSTEM32,LoadLibraryExW},Variant::VARIANT},
            UI::Accessibility::IAccessible}};
    struct TestOleAcc(HMODULE);
    impl Drop for TestOleAcc { fn drop(&mut self){unsafe{let _=FreeLibrary(self.0);}} }
    type GetAccessible=unsafe extern "system" fn(RustHwnd,u32,*const GUID,*mut *mut c_void)->HRESULT;
    let (_,thread)=owned(raw)?;
    ensure!(native_menu(raw)?,"no real native popup precedes accessibility invocation");
    let mut menu:HWND=std::ptr::null_mut();
    // SAFETY: pass a local output slot for enumeration on our tray thread only.
    unsafe{EnumThreadWindows(thread,Some(find_menu),(&mut menu as *mut HWND) as isize);}
    ensure!(!menu.is_null(),"USER32 popup window #32768 not found");
    owned(menu as u64)?;
    let _com=rolan_platform_windows::util::ComGuard::new();
    // This only runs under --check-package. Do not add oleacc.dll to the
    // ordinary loader's import table and bias the app's memory comparison.
    let library=TestOleAcc(unsafe{LoadLibraryExW(w!("oleacc.dll"),None,LOAD_LIBRARY_SEARCH_SYSTEM32)}?);
    let symbol=unsafe{GetProcAddress(library.0,s!("AccessibleObjectFromWindow"))}.context("system MSAA entry missing")?;
    // SAFETY: exact system export signature from oleacc.h; library outlives every COM object below.
    let accessible:GetAccessible=unsafe{std::mem::transmute(symbol)};
    let mut found=Vec::new();
    for id in [OBJID_CLIENT,OBJID_MENU,OBJID_WINDOW]{
        let mut acc=std::ptr::null_mut();
        // Query the system-generated accessibility object of the test's real
        // popup. No HWND outside this process and no synthesized system input.
        if unsafe{accessible(RustHwnd(menu),id as u32,&IAccessible::IID,&mut acc)}.is_err()
            || acc.is_null(){continue;}
        let acc=unsafe{IAccessible::from_raw(acc)};
        let count=unsafe{acc.accChildCount()}.unwrap_or(0).min(64);
        for i in 1..=count{
            let child=VARIANT::from(i);
            let Ok(name)=(unsafe{acc.get_accName(&child)})else{continue;};
            let name=name.to_string();
            if name!=label {found.push(name);continue;}
            if unsafe{acc.accDoDefaultAction(&child)}.is_ok(){return Ok(());}
            if let Ok(child)=unsafe{acc.get_accChild(&child)}.and_then(|c|c.cast::<IAccessible>()){
                unsafe{child.accDoDefaultAction(&VARIANT::from(0_i32))}?;
                return Ok(());
            }
        }
    }
    anyhow::bail!("native menu item {label} is not invokable; system menu labels={found:?}");
}
unsafe extern "system" fn find_menu(hwnd:HWND,output:isize)->i32{
    let mut name=[0u16;24];
    // SAFETY: writable local buffers, synchronous EnumThreadWindows callback.
    unsafe{
        let length=GetClassNameW(hwnd,name.as_mut_ptr(),name.len() as i32).max(0) as usize;
        if length!=0 && String::from_utf16_lossy(&name[..length])=="#32768" && IsWindowVisible(hwnd)!=0{
            *(output as *mut HWND)=hwnd;
            return 0;
        }
    }
    1
}

async fn close_context(raw:u64,cx:&mut AsyncApp)->Result<()>{
    wait(cx,Duration::from_secs(2),"native tray menu did not close",|_|Ok(!native_menu(raw)?)).await
}

pub async fn exercise(main:WindowHandle<Home>,panel:Panel,cx:&mut AsyncApp,home:u64)->Result<String>{
    let icon=panel.update(cx,|p,_,_|p.services.tray.shell_registration())?.context("actual Shell registration missing")?;
    ensure!(icon.protocol==TrayProtocol::Version4,"modern CI Shell did not accept version 4");
    let raw=icon.hwnd;
    let(h,_)=owned(raw)?;
    let launcher=panel.update(cx,|p,_,_|p.native_window.unwrap())?;
    // A genuine v4 mouse gesture can also generate the older mouse event.
    // That first callback is not itself a second context menu.
    v4(raw,WM_RBUTTONUP)?;
    cx.background_executor().timer(Duration::from_millis(55)).await;
    ensure!(!native_menu(raw)? && commands(panel,cx)?.is_empty(),"v4 raw right button also opened a menu");
    cycle_context(raw,cx).await?;
    v4(raw,WM_CONTEXTMENU)?; // duplicate while the first native menu is active
    menu_key(raw,VK_ESCAPE)?;
    close_context(raw,cx).await?;
    ensure!(commands(panel,cx)?.is_empty(),"Escape selected a command or a duplicate menu remained");
    cycle_context(raw,cx).await?;
    invoke_native_menu_item(raw,"显示工作台")?;
    close_context(raw,cx).await?;
    take(panel,cx,TrayCommand::Workbench,"native menu selection did not return the Workbench command").await?;
    main.update(cx,|h,w,cx|h.tray(TrayCommand::Workbench,w,cx))?;
    ensure!(unsafe{IsWindowVisible(home as HWND)!=0},"tray menu command did not restore the real Workbench");
    crate::qualify_rolan::close_main(main,cx,home)?;

    let double_time=Duration::from_millis(u64::from(unsafe{GetDoubleClickTime()}));
    let started=Instant::now();
    first_release(raw,true)?;
    expect_activation(panel,cx,&[])?;
    wait(cx,double_time+Duration::from_secs(2),"v4 single click did not toggle after the native timer",|cx|{
        let found=activation_commands(panel,cx)?;
        if found.is_empty(){return Ok(false);}
        ensure!(found==[TrayCommand::Toggle] && started.elapsed()>=double_time,
            "forwarded v4 single click fired twice or before the Windows double-click interval: {found:?}");
        Ok(true)
    }).await?;
    main.update(cx,|h,w,cx|h.tray(TrayCommand::Toggle,w,cx))?;
    ensure!(unsafe{IsWindowVisible(launcher as HWND)!=0 && IsWindowVisible(home as HWND)==0},
        "tray left single click did not open just the quick launcher");
    v4(raw,TRAY_KEY_SELECT)?;
    // Checked synchronously after the callback returns: keyboard never waits
    // for a mouse double-click or inherits its suppression.
    expect_activation(panel,cx,&[TrayCommand::Toggle])?;
    main.update(cx,|h,w,cx|h.tray(TrayCommand::Toggle,w,cx))?;
    ensure!(unsafe{IsWindowVisible(launcher as HWND)==0},"tray keyboard toggle left the launcher visible");
    ensure!(main.update(cx,|h,_,_|h.prefs.tray_double_click==TrayDoubleClick::Workbench)?,
        "a fresh profile did not default to Workbench");

    first_release(raw,false)?;
    expect_activation(panel,cx,&[])?;
    v4(raw,WM_LBUTTONDBLCLK)?;
    v4(raw,WM_LBUTTONDBLCLK)?;
    expect_activation(panel,cx,&[TrayCommand::DoubleClick])?;
    main.update(cx,|h,w,cx|h.tray(TrayCommand::DoubleClick,w,cx))?;
    ensure!(unsafe{IsWindowVisible(home as HWND)!=0 && IsWindowVisible(launcher as HWND)==0},
        "default double click must show only Workbench");
    quiet_after_double_time(panel,cx,double_time).await?;
    // Even an intentionally held second press must not open/toggle Rolan
    // when its up arrives after the first click's timer could have expired.
    double_tail(raw)?;
    expect_activation(panel,cx,&[])?;
    quiet_after_double_time(panel,cx,double_time).await?;

    click_settings(main,cx,home,TrayDoubleClick::QuickLauncher).await?;
    crate::qualify_rolan::close_main(main,cx,home)?;

    // Lose only our own registration, while a left single is still pending.
    // Never restart Explorer, mutate its preferences or target another icon.
    first_release(raw,false)?;
    expect_activation(panel,cx,&[])?;
    let own=NOTIFYICONDATAW{cbSize:std::mem::size_of::<NOTIFYICONDATAW>() as u32,hWnd:h,uID:TRAY_ICON_ID,..Default::default()};
    ensure!(unsafe{Shell_NotifyIconW(NIM_DELETE,&own)}!=0,"could not remove the isolated icon for reconstruction");
    let name:Vec<u16>="TaskbarCreated\0".encode_utf16().collect();
    let message=unsafe{RegisterWindowMessageW(name.as_ptr())};
    ensure!(message!=0,"TaskbarCreated registration failed");
    send(raw,message,0,0)?;
    wait(cx,Duration::from_secs(2),"native TaskbarCreated did not re-register the tray icon",|cx|{
        let batch=commands(panel,cx)?;
        ensure!(!batch.iter().any(|c|matches!(c,TrayCommand::Toggle|TrayCommand::DoubleClick|TrayCommand::Workbench)),
            "tray reconstruction leaked a pending click");
        Ok(batch.contains(&TrayCommand::Presence(true)))
    }).await?;
    ensure!(panel.update(cx,|p,_,_|p.services.tray.shell_registration())?==Some(icon),
        "tray reconstruction lost the original owner or v4");
    quiet_after_double_time(panel,cx,double_time).await?;
    // A competing right click must cancel the pending left single, rather
    // than showing the launcher while or after the native menu is up.
    first_release(raw,true)?;
    expect_activation(panel,cx,&[])?;
    cycle_context(raw,cx).await?;
    menu_key(raw,VK_ESCAPE)?;
    close_context(raw,cx).await?;
    quiet_after_double_time(panel,cx,double_time).await?;

    for _ in 0..2{
        // A second double on an already visible launcher is an explicit show,
        // not a toggle. Keep the Workbench parked throughout both gestures.
        first_release(raw,true)?;
        expect_activation(panel,cx,&[])?;
        v4(raw,WM_LBUTTONDBLCLK)?;
        double_tail(raw)?;
        expect_activation(panel,cx,&[TrayCommand::DoubleClick])?;
        main.update(cx,|h,w,cx|h.tray(TrayCommand::DoubleClick,w,cx))?;
        ensure!(unsafe{IsWindowVisible(home as HWND)==0 && IsWindowVisible(launcher as HWND)!=0}
            && panel.update(cx,|p,_,_|p.session.is_visible() && p.screen==rolan_ui::Screen::Panel)?,
            "configured double click did not show just Rolan, or toggled it closed");
    }
    quiet_after_double_time(panel,cx,double_time).await?;
    v4(raw,TRAY_KEY_SELECT)?;
    expect_activation(panel,cx,&[TrayCommand::Toggle])?;
    main.update(cx,|h,w,cx|h.tray(TrayCommand::Toggle,w,cx))?;
    ensure!(unsafe{IsWindowVisible(launcher as HWND)==0},"double tail wrongly blocked keyboard activation");

    cycle_context(raw,cx).await?;
    invoke_native_menu_item(raw,"设置")?;
    close_context(raw,cx).await?;
    take(panel,cx,TrayCommand::OpenSettings,"native menu selection did not reach Settings").await?;
    main.update(cx,|h,w,cx|h.tray(TrayCommand::OpenSettings,w,cx))?;
    click_settings(main,cx,home,TrayDoubleClick::Workbench).await?;
    crate::qualify_rolan::close_main(main,cx,home)?;
    Ok(format!("Native notification-area v4: real Shell icon and HWND callbacks; native menu, Escape/reopen, Workbench command, TaskbarCreated re-add; legacy ABI unit-verified\nNative tray double-click: callback double cancels mouse single and swallows delayed up/duplicate selects; default Workbench / persisted Rolan show / reset via painted settings; keyboard stays immediate; Windows double time={} ms; synthetic callback inputs, not physical Explorer mouse delivery",double_time.as_millis()))
}

/// Last step in the shipping binary: the same menu used for Workbench, but
/// invoke the actual Quit row. Only the host may tear down after a durable ACK.
pub async fn quit(main:WindowHandle<Home>,panel:Panel,cx:&mut AsyncApp,home:u64)->Result<()>{
    let icon=panel.update(cx,|p,_,_|p.services.tray.shell_registration())?.context("tray unavailable before Quit")?;
    let (hwnd,_)=owned(home)?;
    ensure!(unsafe{IsWindowVisible(hwnd)==0},"Quit needs a hidden Workbench");
    cycle_context(icon.hwnd,cx).await?;
    invoke_native_menu_item(icon.hwnd,"退出")?;
    close_context(icon.hwnd,cx).await?;
    let mut selected=None;
    wait(cx,Duration::from_secs(2),"native Quit was not dispatched",|cx|{
        let batch=commands(panel,cx)?;
        ensure!(!batch.iter().any(|c|matches!(c,TrayCommand::Workbench|TrayCommand::Toggle|TrayCommand::DoubleClick|TrayCommand::Restart)),
            "Quit also restored, toggled or restarted");
        selected=crate::exit_request(&batch,&[]);
        Ok(selected.is_some())
    }).await?;
    ensure!(selected==Some(TrayCommand::Quit),"native Quit did not map to Quit");
    let ok=main.update(cx,|h,w,cx|{
        h.tray(selected.unwrap(),w,cx);
        // Late messages already present in a queue must not resurrect a view.
        h.tray(TrayCommand::Workbench,w,cx);
        h.tray(TrayCommand::DoubleClick,w,cx);
        h.tray(TrayCommand::Presence(false),w,cx);
        h.tray(TrayCommand::Restart,w,cx);
        h.quit && !h.shown && !h.restart.load(std::sync::atomic::Ordering::Acquire)
    })?;
    ensure!(ok && unsafe{IsWindowVisible(hwnd)==0},"native Quit restored the Workbench");
    Ok(())
}
