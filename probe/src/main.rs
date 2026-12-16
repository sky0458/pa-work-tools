//! Native, non-production qualification fixture. No user config, network or remote endpoints.
#![cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
#[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
compile_error!("PA desktop targets Windows x64 MSVC only");

use gpui::{div, prelude::*, px, rgb, size, App, Bounds, Context, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ptr::null_mut, time::Duration};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, RECT},
    Graphics::{Dwm::DwmIsCompositionEnabled, Gdi::{CreateEllipticRgn, DeleteObject, PtInRegion, SetWindowRgn}},
    System::Threading::CreateMutexW,
    UI::{Input::KeyboardAndMouse::{MOD_CONTROL, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F23},
         Shell::{NIF_ICON, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
         WindowsAndMessaging::*},
};

fn contract() {
    let name: Vec<_> = format!("Local\\PA.NativeProbe.{}\0", std::process::id()).encode_utf16().collect();
    // SAFETY: transient per-run mutex and thread hotkey; release both in the same function.
    unsafe {
        let first = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        assert!(!first.is_null());
        let second = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        assert_eq!(GetLastError(), ERROR_ALREADY_EXISTS);
        assert!(!second.is_null());
        CloseHandle(second);
        CloseHandle(first);
        let ok = RegisterHotKey(null_mut(), 41, MOD_CONTROL | MOD_SHIFT, VK_F23.into());
        if ok != 0 {
            let conflict = RegisterHotKey(null_mut(), 42, MOD_CONTROL | MOD_SHIFT, VK_F23.into());
            if conflict != 0 { UnregisterHotKey(null_mut(), 42); }
            UnregisterHotKey(null_mut(), 41);
            assert_eq!(conflict, 0);
            assert_ne!(RegisterHotKey(null_mut(), 42, MOD_CONTROL | MOD_SHIFT, VK_F23.into()), 0);
            UnregisterHotKey(null_mut(), 42);
            println!("hotkey register/conflict/release verified");
        } else {
            println!("hotkey unavailable in this session; manual test required: {}", GetLastError());
        }
        let mut composition = 0;
        let hr = DwmIsCompositionEnabled(&mut composition);
        println!("x64 mutex verified; DwmIsCompositionEnabled HRESULT={hr} enabled={composition}");
    }
}

struct Ball { alpha: f32 }
impl Render for Ball {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().rounded_full().bg(rgb(0x38bdf8)).opacity(self.alpha)
            .flex().justify_center().items_center().text_color(rgb(0x082f49))
            .font_weight(gpui::FontWeight::BOLD).child("RDP")
    }
}

fn shape(hwnd: HWND) {
    // SAFETY: the window is live, owned by this UI thread. USER takes ownership of a successful region.
    unsafe {
        let mut rect = RECT::default();
        assert_ne!(GetWindowRect(hwnd, &mut rect), 0);
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        assert!(w > 0 && h > 0);
        let rgn = CreateEllipticRgn(0, 0, w, h);
        assert!(!rgn.is_null());
        assert_eq!(PtInRegion(rgn, 0, 0), 0);
        assert_ne!(PtInRegion(rgn, w / 2, h / 2), 0);
        if SetWindowRgn(hwnd, rgn, 1) == 0 {
            DeleteObject(rgn);
            panic!("ellipse rejected");
        }
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize);
        assert_ne!(SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW), 0);
        assert_ne!(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST as isize, 0);
        assert_ne!(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE as isize, 0);
        assert_ne!(IsWindowVisible(hwnd), 0);
        println!("popup actual pixels={w}x{h}, topmost+noactivate, ellipse hit test verified");
        let mut ni = NOTIFYICONDATAW::default();
        ni.cbSize = size_of::<NOTIFYICONDATAW>() as _;
        ni.hWnd = hwnd;
        ni.uID = 1;
        ni.uFlags = NIF_ICON;
        ni.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        let tray = Shell_NotifyIconW(NIM_ADD, &ni);
        if tray != 0 { Shell_NotifyIconW(NIM_DELETE, &ni); }
        println!("shell accepted tray={}; explorer visibility still requires a desktop", tray != 0);
    }
}

// Independent process used by the shipping smoke, and never packed into
// the desktop distribution. Only a temporary foreground test window.
fn launcher_peer(parent: u32, iteration: u32) {
    assert!(std::env::var("GITHUB_ACTIONS").as_deref()==Ok("true") && parent!=0 && iteration>0);
    let caption: Vec<_> = format!("PA qualification launch {parent}/{iteration}\0").encode_utf16().collect();
    let ready: Vec<_> = "PA qualification foreground grant\0".encode_utf16().collect();
    let class: Vec<_> = "STATIC\0".encode_utf16().collect();
    // SAFETY: this independent fixture owns its HWND. The only foreground
    // permission granted is to its check parent, to model the authority a
    // physical registered hotkey has and a posted WM_HOTKEY does not.
    unsafe {
        let hwnd=CreateWindowExW(0,class.as_ptr(),caption.as_ptr(),WS_OVERLAPPEDWINDOW,
            110,110,440,270,null_mut(),null_mut(),null_mut(),std::ptr::null());
        assert!(!hwnd.is_null());
        ShowWindow(hwnd,SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
        if GetForegroundWindow()==hwnd && AllowSetForegroundWindow(parent)!=0 {
            SetPropW(hwnd,ready.as_ptr(),1usize as _);
        }
        assert_ne!(SetTimer(hwnd,1,15000,None),0,"bounded qualification child");
        let mut msg=MSG::default();
        while IsWindow(hwnd)!=0 && GetMessageW(&mut msg,hwnd,0,0)>0 {
            if msg.message==WM_TIMER { break; }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if IsWindow(hwnd)!=0 {
            RemovePropW(hwnd,ready.as_ptr());
            DestroyWindow(hwnd);
        }
    }
}

fn main() {
    let mut args=std::env::args().skip(1);
    let mode=args.next();
    if mode.as_deref()==Some("--launcher-peer"){
        launcher_peer(args.next().unwrap().parse().unwrap(),args.next().unwrap().parse().unwrap());
        return;
    }
    contract();
    if mode.as_deref() == Some("--contract") { return; }
    let interactive = mode.as_deref() != Some("--smoke");
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(64.),px(64.)), cx);
        let open = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)), titlebar: None,
            focus: false, show: false, is_resizable: false, is_minimizable: false,
            kind: WindowKind::PopUp, window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        }, |window, cx| {
            window.set_window_title("PA Native Probe");
            cx.new(|_| Ball { alpha: 0.5 })
        });
        cx.spawn(async move |cx| {
            let window = open.await.expect("GPUI popup creation");
            window.update(cx, |_, win, _| {
                let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(win).unwrap().as_raw()
                    else { panic!("not a Windows window") };
                shape(raw.hwnd.get() as HWND);
                win.refresh();
            }).unwrap();
            for alpha in [0.5, 0.1, 1.0, 0.5] {
                window.update(cx, |ball, _, cx| { ball.alpha = alpha; cx.notify(); }).unwrap();
                cx.background_executor().timer(Duration::from_millis(if interactive {2000} else {200})).await;
            }
            window.update(cx, |_, win, _| {
                let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(win).unwrap().as_raw()
                    else { unreachable!() };
                let hwnd = raw.hwnd.get() as HWND;
                // SAFETY: this update owns the window for its full duration.
                unsafe {
                    ShowWindow(hwnd, SW_HIDE);
                    assert_eq!(IsWindowVisible(hwnd), 0);
                }
            }).unwrap();
            println!("popup hide verified; alpha submitted (visual verification required)");
            cx.update(|cx| cx.quit());
        }).detach();
    });
}
