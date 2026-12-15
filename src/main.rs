//! Windows x64 GPUI host. No browser, JS bridge or plaintext credential store.
#![windows_subsystem="windows"]
#[cfg(not(all(target_os="windows",target_arch="x86_64",target_env="msvc")))]
compile_error!("PA desktop targets Windows x64 MSVC only");

mod crypto;
mod desk;
mod floating;
mod home;
mod migration;
mod launcher;
mod power;
mod popup;
mod remote;
mod rolan_badge;
mod shortcuts;
mod store;
mod wheel;

use std::{sync::{Arc,atomic::{AtomicBool,Ordering}},path::PathBuf};
use gpui::{App,Window,Context,WindowOptions,WindowBackgroundAppearance,WindowBounds,Bounds,size,px,prelude::*};
use rolan_core::{store::AppStore,persist::{Repository,DataPaths}};
use rolan_platform::{SingleInstance,HotkeyBinding,TrayCommand};
use rolan_platform_windows::{single_instance::WindowsSingleInstance,monitors};
use rolan_ui::{RolanApp,FaviconHttpClient};
use desk::Desk;

static HOME_REFRESH:AtomicBool=AtomicBool::new(false);
fn status_changed(){HOME_REFRESH.store(true,Ordering::Relaxed);rolan_platform_windows::wake();}

fn main()->anyhow::Result<()>{
    let smoke=std::env::args().any(|a|a=="--check-package");
    if smoke && std::env::var_os("GITHUB_ACTIONS").is_some(){
        // GUI binaries have no reliable stderr. Only an isolated CI run
        // records failures: never turn panics in real profiles into logs.
        std::panic::set_hook(Box::new(|info|{
            use std::io::Write as _;
            if let Ok(mut file)=std::fs::OpenOptions::new().append(true).create(true).open("desktop-smoke.txt"){
                let _=writeln!(file,"{info}\n{}",std::backtrace::Backtrace::force_capture());
            }
        }));
    }
    let _guard=if smoke{WindowsSingleInstance.acquire_for_check()}else{WindowsSingleInstance.acquire()};
    if !_guard.is_primary(){
        anyhow::ensure!(!smoke,"A running instance prevented the isolated package check");
        return Ok(());
    }
    let scratch=smoke.then(tempfile::tempdir).transpose()?;
    let version=rolan_platform_windows::capability::os_version();
    anyhow::ensure!(version.meets_minimum(),"Windows 10 1809 or newer required");
    monitors::enable_per_monitor_dpi_v2();
    let login=std::env::args().any(|arg|arg=="--autostart");
    let root=PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(||anyhow::anyhow!("需要本机用户数据目录"))?).join("io.github.sky0458.pa-work-tools").join("gpui-v2");
    let root=scratch.as_ref().map(|p|p.path().to_owned()).unwrap_or(root);
    let sources=if smoke{migration::Sources::default()}else{migration::Sources::detect(&root)};
    let base=std::env::current_exe()?.parent().map(|p|p.to_owned()).filter(|p|!smoke&&p.join("portable.flag").is_file()).unwrap_or_else(||root.clone());
    let paths=DataPaths::with_root(base.join("Launcher"));
    let repository=Repository::new(paths.clone());
    if smoke{
        // Only the private temporary profile above is populated. No real file,
        // app, credential, network endpoint, receiver or user hotkey is used.
        use rolan_core::model::{Database,Item,ItemKind};
        let mut db=Database::first_run();
        db.settings.onboarding_done=true;
        db.settings.search.search_installed_apps=false;
        db.settings.general.fetch_favicons=false;
        db.groups[0].items=(0..2000).map(|n|Item::new(format!("Quick {n:04}"),ItemKind::Url,format!("https://example.invalid/{n}"))).collect();
        repository.save(&mut db)?;
    }
    let (store,_,warnings)=AppStore::load(repository);
    let wake=rolan_platform_windows::listen();
    let desk=Arc::new(Desk::start(root,login));
    if !smoke{desk.activate(false);}
    let services=rolan_platform_windows::services(&paths);
    let completed=Arc::new(AtomicBool::new(false));
    let passed=completed.clone();
    let active={let state=desk.locked();!state.blocked && state.prefs.active("launcher",login)};
    let favicon=Arc::new(AtomicBool::new(active && store.settings().general.fetch_favicons));
    let restart=Arc::new(AtomicBool::new(false)); let signal=restart.clone();
    let app=gpui_platform::application().with_assets(rolan_ui::RolanAssets);
    let http=Arc::new(FaviconHttpClient::new(app.background_executor(),favicon.clone()));
    app.with_http_client(http).run(move|cx:&mut App|{
        rolan_ui::bind_default_keys(cx);
        let screens=monitors::enumerate();
        let options=rolan_ui::panel_window_options(store.settings(),&screens,cx);
        let hotkey_host=desk.clone();
        let open=cx.open_window(options,move|win,cx|{
            cx.new(|cx:&mut Context<RolanApp>| {
                let mut panel=RolanApp::new(store,services,cx);
                panel.native_window=rolan_ui::window::native_handle(win);
                panel.favicon_switch=Some(favicon);
                panel.hotkey_host=Some(Arc::new(move|pause|if pause{hotkey_host.begin_capture()}else{hotkey_host.end_capture()}));
                panel.monitors=screens;
                panel.jobs.enabled=active;
                panel.register_hotkeys();
                panel.restore_position(false);
                if !warnings.is_empty() {panel.warn("启动台从备用数据恢复，请检查数据页");}
                bind_lifecycle(&mut panel,win,cx);
                panel
            })
        });
        cx.spawn(async move |cx|{
            let panel=open.await.expect("GPUI launcher window");
            let tray=panel.update(cx,|p,_,_|{
                if let Some(hwnd)=p.native_window {
                    if popup::install(hwnd,popup::Role::Launcher).is_err(){
                        p.warn("系统未接受面板缩放边界，请检查窗口环境");
                    }else{p.restore_position(false);}
                }
                let installed=p.services.tray.install().is_ok();
                if !smoke && p.jobs.enabled {
                    p.jobs.verifier_status();
                    if p.store.settings().search.search_installed_apps {p.jobs.scan(false);}
                }
                installed
            }).unwrap();
            desk.locked().tray=tray;
            let initial=cx.update(|cx|Bounds::centered(None,size(px(1010.),px(704.)),cx));
            let host=desk.clone();
            // Let GPUI/USER32 place an interactive main HWND during creation.
            // A login-only parked window has no activation or deferred GPUI
            // placement call; its first reveal belongs to the same native path.
            let show_home=!login || desk.locked().prefs.login_visible || !tray;
            let main=cx.open_window(WindowOptions{
                window_bounds:Some(WindowBounds::Windowed(initial)),window_min_size:Some(size(px(800.),px(545.))),
                titlebar:Some(gpui::TitlebarOptions{title:Some("PA Work Tools".into()),appears_transparent:false,..Default::default()}),
                window_background:WindowBackgroundAppearance::Transparent,show:show_home,focus:show_home,
                ..Default::default()
            },move|win,cx|{
                win.set_window_title("PA Work Tools");
                cx.new(|cx:&mut Context<home::Home>|{
                    let weak=cx.weak_entity();
                    win.on_window_should_close(cx,move |w,cx|{
                        let _=weak.update(cx,|h,cx|{
                            if h.tray_ready{h.hide(w,cx);}else{h.tray(TrayCommand::Quit,w,cx);rolan_platform_windows::wake();}
                        });
                        false
                    });
                    if let Ok(root)=panel.entity(cx){
                        let mut seen=None;
                        cx.observe(&root,move |h,panel,cx|{
                            let p=panel.read(cx);
                            let projection=(p.store.revision(),p.restricted());
                            if seen.replace(projection)!=Some(projection) && h.shown{cx.notify();}
                        }).detach();
                    }
                    let home=home::Home::new(host,panel,signal,sources,cx);
                    home.bind_capture_lifecycle(win,cx);
                    home
                })
            }).await.expect("GPUI workbench");
            main.update(cx,|h,w,cx|{
                if show_home {h.mounted_visible(w,cx);}else{h.place_initial(w,cx);}
                h.reconfigure(w,cx);
                if !tray{h.feedback("托盘不可用，关闭主窗将退出",cx);}
            }).unwrap();

            let mut deck:Option<floating::Deck>=None;
            if smoke{
                // First actual, never-hidden workbench HWND, before controller,
                // tray commands or tests that re-activate the application.
                let hwnd=main.update(cx,|h,w,_|{
                    assert!(h.shown,"workbench must mount visible");
                    rolan_ui::window::native_handle(w).unwrap()
                }).unwrap();
                let mut report=popup::check_workbench(hwnd).expect("cold titlebar move contract");
                main.update(cx,|h,w,cx|h.check_capture_begin(w,cx)).unwrap();
                cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
                assert!(main.update(cx,|h,w,cx|h.check_capture_record(w,cx)).unwrap(),"capture field did not get focus");
                cx.background_executor().timer(std::time::Duration::from_millis(80)).await;
                let workbench:gpui::AnyWindowHandle=main.into();
                workbench.update(cx,|_,win,app|{
                    win.dispatch_keystroke(gpui::Keystroke::parse("ctrl-alt-shift-f10").unwrap(),app);
                }).unwrap();
                assert!(main.update(cx,|h,_,cx|h.check_capture_value(cx)).unwrap(),"recorded chord was not delivered in the capture field");
                workbench.update(cx,|_,win,app|{
                    win.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(),app);
                }).unwrap();
                assert!(main.update(cx,|h,_,_|h.check_capture_cancelled()).unwrap(),"Escape did not restore capture state");
                report.push_str("\nworkbench GPUI capture of previous shortcut and Escape-cancel validated");
                let mut controller=floating::Deck::new(cx).await.expect("native controller");
                let observed=controller.smoke(cx).expect("physical popup contract");
                report.push('\n');report.push_str(&observed.join("\n"));
                let inspect=std::env::var_os("GITHUB_ACTIONS").is_some();
                for page in ["settings","remote","wheel","power","workbench-launcher"]{
                    main.update(cx,|h,w,cx|{
                        h.command(page,w,cx);
                        if inspect{w.set_window_title(&format!("PA isolated view: {page}"));}
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(if inspect{420}else{90})).await;
                }
                main.update(cx,|h,w,cx|h.hide(w,cx)).unwrap();
                let shell_ready=panel.update(cx,|p,_,_|p.services.tray.poll_commands().into_iter().find_map(|c|if let TrayCommand::Presence(v)=c{Some(v)}else{None})).unwrap();
                report.push_str(&format!("\ntray_dispatch={tray} shell_icon_ack={shell_ready:?}"));
                let mut sample_us=Vec::new();
                for index in 0..31{
                    let at=std::time::Instant::now();
                    panel.update(cx,|p,w,cx|{
                        p.show_panel(None);p.focus_panel(w,cx);cx.notify();
                        assert!(p.session.is_visible()&&p.services.window.is_visible(p.native_window.unwrap()));
                    }).unwrap();
                    report.push_str(&format!("\nsummon[{index}] dispatch_to_visible_and_focus_requested_us={}",at.elapsed().as_micros()));
                    // Exercise GPUI's Windows input handler, not an OS-wide
                    // input hook or keyboard injection. No other window sees it.
                    let window:gpui::AnyWindowHandle=panel.into();
                    loop{
                        window.update(cx,|_,win,app|{
                            win.dispatch_keystroke(gpui::Keystroke::parse("q").unwrap(),app);
                        }).unwrap();
                        let accepted=panel.update(cx,|p,_,_|p.session.query()=="q" && p.session.hits().len()==60).unwrap();
                        if accepted {break;}
                        assert!(at.elapsed()<std::time::Duration::from_secs(2),"panel input did not become ready");
                        cx.background_executor().timer(std::time::Duration::from_millis(5)).await;
                    }
                    let us=at.elapsed().as_micros();
                    sample_us.push(us);
                    report.push_str(&format!("\nsummon[{index}] gpui_synthetic_character_and_search_us={us}"));
                    if index==0{
                        let hwnd=panel.update(cx,|p,_,_|p.native_window.unwrap()).unwrap();
                        report.push_str(&format!("\n{}",popup::check_launcher(hwnd).expect("launcher resize/focus contract")));
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(65)).await;
                    // Only after ALL timing samples; never include diagnostic
                    // printing in the operator's latency measurements.
                    if inspect && index==30{
                        for stage in ["rolan-search","rolan-browse"]{
                            panel.update(cx,|p,w,cx|{
                                if stage=="rolan-browse"{p.session.clear_query();}
                                w.set_window_title(&format!("PA isolated view: {stage}"));
                                cx.notify();
                            }).unwrap();
                            cx.background_executor().timer(std::time::Duration::from_millis(450)).await;
                        }
                    }
                    panel.update(cx,|p,_,cx|{p.hide_panel();cx.notify();}).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(32)).await;
                }
                let first=sample_us[0];
                sample_us.sort_unstable();
                report.push_str(&format!("\nGPUI synthetic samples={} items=2000 first_us={first} p50_us={} p95_us={} max_us={}",
                    sample_us.len(),sample_us[sample_us.len()/2],sample_us[(sample_us.len()*95).div_ceil(100)-1],sample_us.last().unwrap()));
                let (group,data_file,position)=check_rolan_drop_and_badge(panel,cx,&desk.root).await.expect("native Rolan badge/drop contract");
                assert!(close_if_durable(panel,cx).await,"temporary profile was not flushed");
                let bytes=std::fs::read(data_file).expect("isolated Rolan data missing");
                let saved:rolan_core::model::Database=serde_json::from_slice(&bytes).expect("isolated Rolan data invalid");
                let items=&saved.groups.iter().find(|g|g.id==group).expect("target drop group missing").items;
                assert_eq!(items.len(),1);
                assert_eq!(items[0].usage.launch_count,0);
                assert_eq!(saved.settings.summon.desktop_entry_position,Some(position));
                report.push_str("\nRolan own GPUI badge: left opens, drag only moves, right menu; Ctrl blur retention/release; FileDrop after keyboard in empty+populated, duplicate rejected, durable config, no launch");
                report.push_str("\nGPUI desktop lifecycle completed; no 17763, visual or true input latency claim\n");
                if std::env::var_os("GITHUB_ACTIONS").is_some(){std::fs::write("desktop-smoke.txt",report).unwrap();}
                passed.store(true,Ordering::Release);cx.update(|cx|cx.quit());return;
            }

            let mut badge:Option<rolan_badge::Badge>=None;
            let mut badge_failed=false;
            let mut edge_deadline=None;
            let mut ctrl_deadline=None;
            rolan_platform_windows::wake();
            while wake.recv().await.is_ok(){
                let Ok((commands,choose_summon))=panel.update(cx,|p,w,cx|{
                    let mut dirty=p.finish_work();
                    let now=std::time::Instant::now();
                    if p.waiting_for_ctrl_release() && ctrl_deadline.is_none_or(|at|now>=at){
                        ctrl_deadline=None;
                        dirty|=p.tick_ctrl_release(w.is_window_active(),now);
                        if p.waiting_for_ctrl_release(){
                            let delay=std::time::Duration::from_millis(24);
                            ctrl_deadline=Some(now+delay);
                            let timer=cx.background_executor().timer(delay);
                            cx.background_executor().spawn(async move{timer.await;rolan_platform_windows::wake();}).detach();
                        }
                    }
                    if p.jobs.enabled && p.store.settings().summon.edge_dock.enabled {
                        if !p.dock.is_docked(){
                            if let Some(edge)=p.store.settings().summon.edge_dock.docked_edge{p.dock_current_panel(edge);}
                        }
                        if p.dock.is_docked(){
                            let now=std::time::Instant::now();
                            if edge_deadline.is_none_or(|deadline|now>=deadline){
                                dirty|=p.tick_edge_dock(now);
                                let delay=std::time::Duration::from_millis(32);
                                edge_deadline=Some(now+delay);
                                let timer=cx.background_executor().timer(delay);
                                cx.background_executor().spawn(async move{timer.await;rolan_platform_windows::wake();}).detach();
                            }
                        }
                    }
                    for event in p.services.hotkeys.poll_events(){
                        match event.binding {
                            HotkeyBinding::Summon|HotkeyBinding::Search=>p.show_panel(None),
                            HotkeyBinding::Item(id)=>{
                                if p.restricted(){p.show_panel(None);}
                                else if p.jobs.pending.is_none(){p.activate_item(&id);if p.jobs.pending.is_some(){p.show_panel(None);}}
                            }
                        }
                        if p.session.is_visible(){p.focus_panel(w,cx);}
                        dirty=true;
                    }
                    if dirty{p.save_if_changed(false);if p.session.is_visible(){cx.notify();}}
                    (p.services.tray.poll_commands(),std::mem::take(&mut p.jobs.choose_summon))
                })else{break};
                let actions=desk.events();
                let floating_events=floating::collect();
                let Ok((enabled,config,refresh,quit))=main.update(cx,|h,w,cx|{
                    if choose_summon{h.command("choose-summon",w,cx);}
                    for command in commands{
                        if command==TrayCommand::Host{if let Some(d)=deck.as_mut(){floating::Deck::collapse(d);}}
                        h.tray(command,w,cx);
                    }
                    for action in actions {
                        if action=="host"{if let Some(d)=deck.as_mut(){d.collapse();}}
                        h.command(&action,w,cx);
                    }
                    if let Some(d)=deck.as_mut(){
                        use floating::Action;
                        for a in floating_events{
                            match d.react(a){
                                Some(Action::Pick(key))=>h.command(&key,w,cx),
                                Some(Action::Home)=>h.show(w,cx),Some(Action::Host)=>h.command("host",w,cx),
                                Some(Action::Close)=>h.command("controller",w,cx),Some(Action::Quit)=>h.tray(TrayCommand::Quit,w,cx),
                                Some(Action::Position(p))=>h.moved(p,cx),
                                _=>{}
                            }
                        }
                    }
                    let refresh=std::mem::take(&mut h.display_changed);
                    if h.pending_refresh{h.reconfigure(w,cx);}
                    if std::mem::take(&mut h.quit){return (false,h.prefs.controller.clone(),refresh,true);}
                    if HOME_REFRESH.swap(false,Ordering::Relaxed){h.refresh_status(cx);}
                    (h.active("remote")&&h.prefs.floating,h.prefs.controller.clone(),refresh,false)
                })else{break};
                if quit{
                    if close_if_durable(panel,cx).await{cx.update(|cx|cx.quit());break;}
                    let _=main.update(cx,|h,w,cx|{
                        h.restart.store(false,Ordering::Release);
                        h.show(w,cx);
                        h.feedback("启动台仍有未保存的数据，已取消退出。请检查写入权限或在启动台处理冲突后重试",cx);
                    });
                    continue;
                }
                if refresh{
                    let _=panel.update(cx,|p,_,cx|{
                        p.refresh_monitors();if !p.dock.is_docked(){p.restore_position(false);}
                        let dark=p.services.backdrop.system_is_dark();if !p.set_system_dark(dark){p.refresh_theme();}cx.notify();
                    });
                }
                let badge_events=rolan_badge::collect();
                if let Some(b)=badge.as_mut(){
                    for event in badge_events{
                        if let Some(action)=b.event(event){
                            let _=panel.update(cx,|p,w,cx|apply_badge_action(p,w,cx,action));
                        }
                    }
                }
                let (badge_enabled,badge_position)=panel.update(cx,|p,_,_|{
                    let prefs=&p.store.settings().summon;
                    (p.jobs.enabled && prefs.desktop_entry,prefs.desktop_entry_position)
                }).unwrap_or_default();
                if refresh || !badge_enabled{badge_failed=false;}
                if badge_enabled && badge.is_none() && !badge_failed{
                    match rolan_badge::Badge::new(cx).await{
                        Ok(created)=>badge=Some(created),
                        Err(_)=>{
                            badge_failed=true;
                            let _=main.update(cx,|h,_,cx|h.feedback("无法创建启动台浮标，仍可用托盘或快捷键",cx));
                        }
                    }
                }
                if let Some(b)=badge.as_mut(){
                    b.configure(badge_enabled&&!badge_failed,badge_position,refresh);
                    if b.paint(cx).await.is_err(){
                        badge_failed=true;
                        b.configure(false,badge_position,false);let _=b.paint(cx).await;
                        let _=main.update(cx,|h,_,cx|h.feedback("启动台浮标不可用，仍可用托盘或快捷键",cx));
                    }
                }
                if enabled && deck.is_none(){
                    match floating::Deck::new(cx).await{
                        Ok(d)=>deck=Some(d),
                        Err(_)=>{let _=main.update(cx,|h,_,cx|h.feedback("创建浮窗失败；可关闭后重试",cx));}
                    }
                }
                if let Some(d)=deck.as_mut(){
                    if refresh{d.refresh();}
                    d.configure(enabled,&config);
                    if let Err(err)=d.paint(cx){
                        d.configure(false,&config);let _=d.paint(cx);
                        let _=main.update(cx,|h,_,cx|h.feedback(err.to_string(),cx));
                    }
                }
            }
        }).detach();
    });
    if smoke {anyhow::ensure!(completed.load(Ordering::Acquire),"Native desktop smoke did not finish");}
    drop(_guard);
    if restart.load(Ordering::Acquire){std::process::Command::new(std::env::current_exe()?).spawn()?;}
    Ok(())
}

async fn check_rolan_drop_and_badge(panel:home::Panel,cx:&mut gpui::AsyncApp,root:&std::path::Path)
    ->anyhow::Result<(rolan_core::model::Id,PathBuf,(i32,i32))>{
    use anyhow::Context as _;
    use gpui::{ExternalPaths,FileDropEvent,MouseButton,PlatformInput,point};
    use rolan_badge::Action;
    let mut badge=rolan_badge::Badge::new(cx).await?;
    badge.configure(true,None,false);badge.paint(cx).await?;
    cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
    badge.validate_native()?;

    let actions=badge.smoke_press(cx,9.,MouseButton::Left)?;
    let [Action::Moved(position)]=actions.as_slice() else{anyhow::bail!("drag incorrectly opened the panel");};
    let position=*position;
    panel.update(cx,|p,w,cx|apply_badge_action(p,w,cx,Action::Moved(position)))?;
    badge.configure(true,Some(position),false);badge.paint(cx).await?;
    anyhow::ensure!(badge.smoke_press(cx,0.,MouseButton::Right)?.is_empty(),"right click unexpectedly opened Rolan");
    badge.paint(cx).await?;
    anyhow::ensure!(badge.menu_visible(),"badge context menu did not show");
    badge.event(rolan_badge::Event::Context);
    badge.paint(cx).await?;

    let actions=badge.smoke_press(cx,0.,MouseButton::Left)?;
    anyhow::ensure!(actions==[Action::Open],"single click did not open Rolan");
    let (group,data_file)=panel.update(cx,|p,w,cx|{
        apply_badge_action(p,w,cx,Action::Open);
        assert!(p.session.is_visible() && p.services.window.is_visible(p.native_window.unwrap()));
        let group=p.store.add_group("Synthetic drop target");
        p.select_group(&group);cx.notify();
        (group,p.store.paths().unwrap().data_file.clone())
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
    }
    panel.update(cx,|p,_,cx|{
        let at=std::time::Instant::now();
        assert!(!p.observe_blur_modifier(false,true));
        assert!(p.waiting_for_ctrl_release() && p.session.is_visible());
        assert!(!p.advance_ctrl_release(false,false,at));
        assert!(p.session.is_visible(),"keep the drop target through release handoff");
        assert!(p.advance_ctrl_release(false,false,at+std::time::Duration::from_millis(120)));
        assert!(!p.waiting_for_ctrl_release() && !p.session.is_visible());
        cx.notify();
    })?;
    Ok((group,data_file,position))
}

fn apply_badge_action(panel:&mut RolanApp,win:&mut Window,cx:&mut Context<RolanApp>,action:rolan_badge::Action){
    use rolan_badge::Action;
    if !panel.jobs.enabled || !panel.store.settings().summon.desktop_entry{return;}
    match action {
        Action::Open=>{
            // The first click opens; a second click is idempotent, not a toggle.
            panel.show_panel(None);
            if panel.session.is_visible(){panel.focus_panel(win,cx);}
        }
        Action::Disable=>panel.update_settings(|s|s.summon.desktop_entry=false),
        Action::Moved(point)=>panel.update_settings(|s|s.summon.desktop_entry_position=Some(point)),
    }
    cx.notify();
}

// Never block the GPUI thread waiting for a slow sync drive. If a save raced
// a new edit or an external change, keep this process and the live data intact.
async fn close_if_durable(panel:home::Panel,cx:&mut gpui::AsyncApp)->bool{
    let Ok((revision,barrier))=panel.update(cx,|p,_,_|(p.store.revision(),p.save_before_exit()))else{return false;};
    let ack=barrier.recv();
    let timeout=cx.background_executor().timer(std::time::Duration::from_secs(4));
    futures::pin_mut!(ack,timeout);
    let saved=matches!(futures::future::select(ack,timeout).await,futures::future::Either::Left((Ok(true),_)));
    panel.update(cx,|p,_,cx|{
        if p.finish_work(){cx.notify();}
        if !saved || p.jobs.hold || p.jobs.busy || p.jobs.intaking || p.store.revision()!=revision{return false;}
        p.end_item_capture();
        p.services.tray.remove();
        true
    }).unwrap_or(false)
}

fn bind_lifecycle(panel:&mut RolanApp,win:&mut Window,cx:&mut Context<RolanApp>){
    panel.focus_panel(win,cx);
    let weak=cx.weak_entity();
    win.on_window_should_close(cx,move |_,cx|{
        let _=weak.update(cx,|p,cx|{p.hide_panel();cx.notify();});
        false
    });
    let record=panel.hotkey_focus_handle();
    cx.on_blur(&record,win,|p,_,cx|{p.end_item_capture();cx.notify();}).detach();
    cx.observe_window_activation(win,|panel,win,cx|{
        if !win.is_window_active(){panel.end_item_capture();}
        if panel.on_window_active_changed(win.is_window_active()){cx.notify();}
    }).detach();
    cx.observe_window_bounds(win,|panel,win,_|{
        if !panel.session.is_visible() || panel.is_peeking(){return;}
        if let Some(hwnd)=panel.native_window{
            let mut r=windows_sys::Win32::Foundation::RECT::default();
            // SAFETY: observer is attached to this live GPUI window.
            if unsafe{windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd as _,&mut r)}!=0{
                let physical=rolan_core::geometry::Rect::from_size(r.left,r.top,r.right-r.left,r.bottom-r.top);
                if panel.remember_physical(physical){panel.save_if_changed(false);}
                return;
            }
        }
        let b=win.bounds();
        let logical=rolan_core::geometry::Rect::from_size(
            f32::from(b.origin.x).round() as i32,f32::from(b.origin.y).round() as i32,
            f32::from(b.size.width).round() as i32,f32::from(b.size.height).round() as i32);
        if panel.remember_geometry(logical){panel.save_if_changed(false);}
    }).detach();
}
