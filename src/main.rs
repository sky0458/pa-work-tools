//! Windows x64 GPUI host. No browser, JS bridge or embedded credential store.
#![windows_subsystem="windows"]
#[cfg(not(all(target_os="windows",target_arch="x86_64",target_env="msvc")))]
compile_error!("PA desktop targets Windows x64 MSVC only");

mod crypto;
mod desk;
mod floating;
mod launcher;
mod power;
mod remote;
mod shortcuts;
mod store;
mod wheel;

use std::{sync::{Arc,atomic::{AtomicBool,Ordering}},path::PathBuf};
use gpui::{App,Window,Context,prelude::*};
use rolan_core::{store::AppStore,persist::{Repository,DataPaths}};
use rolan_platform::{SingleInstance,HotkeyBinding,TrayCommand};
use rolan_platform_windows::{single_instance::WindowsSingleInstance,monitors};
use rolan_ui::{RolanApp,Screen,FaviconHttpClient};
use desk::Desk;

fn main()->anyhow::Result<()>{
    let _guard=WindowsSingleInstance.acquire();
    if !_guard.is_primary(){return Ok(());}
    let login=std::env::args().any(|arg|arg=="--autostart");
    let root=PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(||anyhow::anyhow!("需要本机用户数据目录"))?).join("io.github.sky0458.pa-work-tools").join("gpui-v2");
    let base=std::env::current_exe()?.parent().map(|p|p.to_owned()).filter(|p|p.join("portable.flag").is_file()).unwrap_or_else(||root.clone());
    let paths=DataPaths::with_root(base.join("Launcher"));
    let (store,_,warnings)=AppStore::load(Repository::new(paths.clone()));
    let wake=rolan_platform_windows::listen();
    let desk=Arc::new(Desk::start(root,login));
    desk.activate(false);
    let active={let state=desk.locked();!state.blocked && state.prefs.active("launcher",login)};
    let favicon=Arc::new(AtomicBool::new(active && store.settings().general.fetch_favicons));
    let restart=Arc::new(AtomicBool::new(false)); let signal=restart.clone();
    monitors::enable_per_monitor_dpi_v2();
    let app=gpui_platform::application().with_assets(rolan_ui::RolanAssets);
    let http=Arc::new(FaviconHttpClient::new(app.background_executor(),favicon.clone()));
    app.with_http_client(http).run(move|cx:&mut App|{
        rolan_ui::bind_default_keys(cx);
        let screens=monitors::enumerate();
        let options=rolan_ui::panel_window_options(store.settings(),&screens,cx);
        let open=cx.open_window(options,move|win,cx|{
            let services=rolan_platform_windows::services(&paths);
            cx.new(|cx:&mut Context<RolanApp>| {
                let mut panel=RolanApp::new(store,services,cx);
                panel.native_window=rolan_ui::window::native_handle(win);
                panel.favicon_switch=Some(favicon);
                panel.monitors=screens;
                panel.jobs.enabled=active;
                panel.register_hotkeys();
                if !warnings.is_empty() {panel.warn("启动台从备用数据恢复，请检查数据页");}
                bind_lifecycle(&mut panel,win,cx);
                panel
            })
        });
        cx.spawn(async move |cx|{
            let panel=open.await.expect("GPUI launcher window");
            panel.update(cx,|p,w,cx|{
                let tray=p.services.tray.install().is_ok();
                desk.locked().tray=tray;
                if p.jobs.enabled && p.store.settings().search.search_installed_apps {p.jobs.scan(false);}
                if !login || !tray {p.show_panel(None);p.focus_panel(w);cx.notify();}
            }).unwrap();
            while wake.recv().await.is_ok(){
                let r=panel.update(cx,|p,w,cx|{
                    let mut dirty=p.finish_work();
                    for event in p.services.hotkeys.poll_events(){
                        match event.binding{
                            HotkeyBinding::Summon|HotkeyBinding::Search=>p.show_panel(None),
                            HotkeyBinding::Item(id)=>{
                                if p.restricted(){p.show_panel(None);} else {p.activate_item(&id);if p.jobs.pending.is_some(){p.show_panel(None);}}
                            }
                        }
                        dirty=true;
                    }
                    for action in desk.events(){
                        if action=="launcher"{p.toggle_panel(None);dirty=true;}
                    }
                    for command in p.services.tray.poll_commands(){
                        match command{
                            TrayCommand::Toggle=>p.toggle_panel(None),
                            TrayCommand::OpenDataFolder=>p.open_data_folder(),
                            TrayCommand::Quit|TrayCommand::Restart=>{
                                signal.store(command==TrayCommand::Restart,Ordering::Release);
                                p.save_before_exit();p.services.tray.remove();cx.quit();
                            }
                            TrayCommand::OpenSettings=>{p.show_panel(None);p.screen=Screen::Settings;}
                            _=>p.show_panel(None),
                        }
                        dirty=true;
                    }
                    if dirty{p.save_if_changed(false);if p.session.is_visible(){p.focus_panel(w);cx.notify();}}
                });
                if r.is_err(){break;}
            }
        }).detach();
    });
    drop(_guard);
    if restart.load(Ordering::Acquire){std::process::Command::new(std::env::current_exe()?).spawn()?;}
    Ok(())
}

fn bind_lifecycle(panel:&mut RolanApp,win:&mut Window,cx:&mut Context<RolanApp>){
    panel.focus_panel(win);
    let weak=cx.weak_entity();
    win.on_window_should_close(cx,move |_,cx|{
        let _=weak.update(cx,|p,cx|{p.hide_panel();cx.notify();});
        false
    });
    cx.observe_window_activation(win,|panel,win,cx|{
        if panel.on_window_active_changed(win.is_window_active()){cx.notify();}
    }).detach();
    cx.observe_window_bounds(win,|panel,win,_|{
        if !panel.session.is_visible() || panel.is_peeking(){return;}
        let b=win.bounds();
        let logical=rolan_core::geometry::Rect::from_size(
            f32::from(b.origin.x).round() as i32,f32::from(b.origin.y).round() as i32,
            f32::from(b.size.width).round() as i32,f32::from(b.size.height).round() as i32);
        if panel.remember_geometry(logical){panel.save_if_changed(false);}
    }).detach();
}
