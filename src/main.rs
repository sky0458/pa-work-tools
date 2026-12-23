//! Windows x64 GPUI host. No browser, JS bridge or plaintext credential store.
#![windows_subsystem="windows"]
#[cfg(not(all(target_os="windows",target_arch="x86_64",target_env="msvc")))]
compile_error!("PA desktop targets Windows x64 MSVC only");

mod crypto;
mod desk;
mod floating;
mod home;
mod migration;
mod notes;
mod launcher;
mod power;
mod popup;
mod qualify_rolan;
mod qualify_wake;
mod qualify_tray;
mod remote;
mod rolan_badge;
mod session_labels;
mod shortcuts;
mod store;
mod startup_trace;
mod wheel;
mod workbench_caption;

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
    let package_ci=smoke && std::env::var("GITHUB_ACTIONS").as_deref()==Ok("true");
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
    if package_ci{
        // Start the real host from a written, private fixture with precisely
        // one uncommon chord. Do not reserve the machine's usual shortcuts.
        let mut prefs=store::Settings::default();
        prefs.keys.clear();
        prefs.keys.insert("launcher".into(),qualify_rolan::INITIAL_HOTKEY.into());
        prefs.save(&root)?;
    }
    let desk=Arc::new(Desk::start(root,login));
    if !smoke || package_ci{desk.activate(false);}
    let services=rolan_platform_windows::services(&paths);
    let completed=Arc::new(AtomicBool::new(false));
    let passed=completed.clone();
    let active={let state=desk.locked();!state.blocked && state.prefs.active("launcher",login)};
    let favicon=Arc::new(AtomicBool::new(active && store.settings().general.fetch_favicons));
    let restart=Arc::new(AtomicBool::new(false)); let signal=restart.clone();
    let app=gpui_platform::application().with_assets(rolan_ui::RolanAssets);
    let http=Arc::new(FaviconHttpClient::new(app.background_executor(),favicon.clone()));
    app.with_http_client(http).run(move|cx:&mut App|{
        startup_trace::start(version.build, login, &desk.root);
        rolan_ui::bind_default_keys(cx);
        let (notes,notes_link) = notes::start(desk.clone(),cx);
        let screens=monitors::enumerate();
        let options=rolan_ui::panel_window_options(store.settings(),&screens,cx);
        let hotkey_host=desk.clone();
        let open=cx.open_window(options,move|win,cx|{
            win.set_window_title("Rolan · 快速启动台");
            cx.new(|cx:&mut Context<RolanApp>| {
                let mut panel=RolanApp::new(store,services,cx);
                panel.native_window=rolan_ui::window::native_handle(win);
                if let Some(raw)=panel.native_window {
                    startup_trace::auxiliary(raw as _,startup_trace::Role::Launcher);
                }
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
            // GPUI's show:true asks USER32 to show the HWND before building its
            // root. Install the workbench's native input and lay out one frame
            // first. This is one reveal, never a show/hide/reopen workaround.
            let show_home=!login || desk.locked().prefs.login_visible || !tray;
            let home_notes=notes.clone();
            let overview=notes_link.state.clone();
            let main=cx.open_window(WindowOptions{
                window_bounds:Some(WindowBounds::Windowed(initial)),window_min_size:Some(size(px(800.),px(545.))),
                titlebar:Some(gpui::TitlebarOptions{title:Some("PA Work Tools".into()),appears_transparent:true,..Default::default()}),
                kind:gpui::WindowKind::Normal,is_movable:true,
                window_background:WindowBackgroundAppearance::Transparent,show:false,focus:false,
                ..Default::default()
            },move|win,cx|{
                win.set_window_title("PA Work Tools");
                let raw=rolan_ui::window::native_handle(win).expect("workbench HWND");
                let caption=workbench_caption::install(raw);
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
                            let projection=(p.store.revision(),p.restricted(),p.grid_metrics(),
                                p.grid_icon_revision(),p.theme.palette);
                            if seen.replace(projection)!=Some(projection) && h.shown && h.check_page()=="launcher" {
                                cx.notify();
                            }
                        }).detach();
                    }
                    let mut home=home::Home::new(host,panel,signal,sources,home_notes,overview,cx);
                    home.place_initial(win,cx);
                    startup_trace::mark("initial-bounds-applied");
                    // SetWindowPos can emit resize before the root is inserted
                    // into GPUI's window table. Synchronize the live viewport
                    // here so GPUI's mandatory initial draw uses final bounds.
                    win.bounds_changed(cx);
                    if show_home {home.mounted_visible(win,cx);}
                    if let Err(e)=caption {
                        assert!(!smoke,"workbench native caption install failed: {e}");
                        home.feedback("工作台页头拖动不可用，请拖动 Windows 标题栏",cx);
                    }
                    home.bind_capture_lifecycle(win,cx);
                    cx.observe_window_activation(win,|_,_,cx|cx.notify()).detach();
                    home
                })
            }).await.expect("GPUI workbench");
            notes_link.bind(main);
            let hwnd=main.update(cx,|h,w,cx|{
                h.reconfigure(w,cx);
                if !tray{h.feedback("托盘不可用，关闭主窗将退出",cx);}
                rolan_ui::window::native_handle(w).expect("workbench HWND")
            }).unwrap();
            if smoke {
                workbench_caption::check_before_reveal(hwnd).expect("workbench prepaint before first reveal");
            }
            if show_home {workbench_caption::reveal(hwnd);}
            else {startup_trace::mark("initial-workbench-hidden");}

            let mut deck:Option<floating::Deck>=None;
            if smoke{
                // The very first reveal of the actual packaged workbench,
                // before controllers, tray commands or any re-activation.
                assert!(main.update(cx,|h,_,_|h.shown).unwrap(),"workbench must mount visible");
                let mut report=popup::check_workbench(hwnd).expect("cold titlebar move contract");
                let epoch=main.update(cx,|h,_,_|h.check_refresh_epoch()).unwrap();
                workbench_caption::check_refresh_click(hwnd).expect("workbench refresh client hit");
                assert_eq!(main.update(cx,|h,_,_|h.check_refresh_epoch()).unwrap(),epoch.wrapping_add(1),
                    "measured first-visible Refresh click did not reach the GPUI handler");
                report.push_str("\nWorkbench first-visible caption: prepaint, custom caption/page hit zones, system commands and GPUI controls intact; keyboard Move is a separate structural check");
                assert_eq!(main.update(cx,|h,_,_|h.check_page()).unwrap(),"remote");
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
                check_field_input(main,cx,hwnd).await.expect("shared Field native client input");
                report.push_str("\nWorkbench Field: owned HWND client clicks on shaped grapheme coordinates; middle insertion and deletion verified");
                let mut controller=floating::Deck::new(cx).await.expect("native controller");
                let observed=controller.smoke(cx).expect("physical popup contract");
                report.push('\n');report.push_str(&observed.join("\n"));
                let inspect=package_ci;
                for page in ["settings","remote","wheel","power","workbench-launcher"]{
                    main.update(cx,|h,w,cx|{
                        h.command(page,w,cx);
                        if inspect{w.set_window_title(&format!("PA isolated view: {page}"));}
                    }).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(if inspect{420}else{90})).await;
                }
                report.push('\n');
                report.push_str(&home::check_workbench_grid(main,cx).await.expect("shared workbench launcher grid"));
                let peer=qualify_rolan::open_peer(cx).await.expect("isolated foreground peer");
                qualify_rolan::close_to_tray(main,panel,cx,hwnd).await.expect("real main HWND hidden to tray");
                report.push_str(&format!("\ntray_dispatch={tray} shell_icon_ack=true workbench_native_hidden=true"));
                if inspect {
                    let a=qualify_rolan::check_recall_and_caption(main,panel,cx,&desk,peer).await
                        .expect("cold Rolan header and registered show/hide");
                    report.push('\n');report.push_str(&a.join("\n"));
                    let b=qualify_rolan::check_hotkey_settings(main,panel,cx,&desk,hwnd,peer).await
                        .expect("live launcher hotkey configuration and capture fences");
                    report.push_str(&format!("\n{b}"));
                }
                let tray_report=qualify_tray::exercise(main,panel,cx,hwnd).await.expect("native notification-area menu contract");
                report.push_str(&format!("\n{tray_report}"));
                let left=controller.check_left(cx,floating::LeftClick::QuickLauncher).await.expect("RDP ball left click");
                let before=main.update(cx,|h,_,_|(h.check_page(),h.shown)).unwrap();
                main.update(cx,|h,w,cx|h.controller_click(left,w,cx)).unwrap();
                assert!(!before.1 && main.update(cx,|h,_,_|(h.check_page(),h.shown)).unwrap()==before);
                assert!(panel.update(cx,|p,_,_|p.screen==rolan_ui::Screen::Panel && p.session.is_visible() &&
                    p.services.window.is_visible(p.native_window.unwrap())).unwrap(),"RDP must open the independent quick launcher");
                panel.update(cx,|p,_,cx|{p.session.note_launch();p.hide_panel();cx.notify();}).unwrap();
                report.push_str("\nRDP ball click: real controller HWND opens only the independent quick launcher");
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
                let check=qualify_rolan::exercise(main,panel,cx,&desk.root,peer).await.expect("native Rolan desktop contract");
                qualify_tray::quit(main,panel,cx,hwnd).await.expect("real tray quit must win");
                assert!(close_if_durable(main,panel,cx).await,"temporary profile was not flushed");
                report.push_str("\nNative tray Quit: actual menu selection, no Workbench restore, save ACK before process termination");
                let stale_blur=check.reopen_profile().expect("durable Rolan add/remove verification");
                report.push_str(&format!("\nRolan stale GPUI blur notifications ignored using current Win32 foreground: {stale_blur}"));
                report.push_str("\nRolan R: real Win32 clicks open only the focused, searchable quick-launch HWND; hidden and visible Workbench page/placement/activation untouched");
                report.push_str("\nRolan context menu: actual right-click and release, isolated remove confirmation/cancel, stale confirmation rejected, Browse/Search, source sentinels and reopened data");
                report.push_str("\nRolan feedback: actual drop and removal toasts clear on idle; close/reopen drops transient feedback");
                report.push_str("\nRolan Alt reorder: GPUI fixture with owner-thread capture and release scope persisted a drop; native Alt release, cancellation, focus loss and reopen checked");
                report.push_str("\nRolan pin: actual toolbar click; native topmost, real focus transfer, explicit close, and automatic edge/blur after unpin");
                report.push_str("\nRolan Ctrl hold/release; same native badge drag/right menu; FileDrop after keyboard in empty+populated, duplicate skipped, durable config, no launch");
                report.push_str("\nGPUI desktop lifecycle completed; no 17763, visual or true input latency claim\n");
                if std::env::var_os("GITHUB_ACTIONS").is_some(){std::fs::write("desktop-smoke.txt",report).unwrap();}
                passed.store(true,Ordering::Release);cx.update(|cx|cx.quit());return;
            }

            let mut badge:Option<rolan_badge::Badge>=None;
            let mut badge_failed=false;
            let mut edge_deadline=None;
            let mut ctrl_deadline=None;
            let home_id=gpui::AnyWindowHandle::from(main).window_id();
            let panel_id=gpui::AnyWindowHandle::from(panel).window_id();
            cx.update(|app|{
                let on_quit=wake.clone();
                app.on_app_quit(move |_|{on_quit.close();std::future::ready(())}).detach();
                let on_close=wake.clone();
                app.on_window_closed(move |_,id|{
                    if id==home_id || id==panel_id {on_close.close();}
                }).detach();
            });
            qualify_wake::install(main,panel,cx,hwnd,desk.clone());
            rolan_platform_windows::wake();
            'dispatch: while wake.recv().await.is_ok(){
                // One GPUI borrow covers both windows. Neither the tray,
                // floating events nor hotkey queues are drained until both
                // windows are accessible. An error in AsyncApp's try_borrow_mut
                // during a Win32 modal loop does not close either window.
                let mut retry=WakeBackoff::default();
                let outcome=loop{
                    if wake.is_closed(){break 'dispatch;}
                    let update=main.update(cx,|h,w,cx|->anyhow::Result<_>{
                        let already_quitting=h.quit;
                        let (commands,floating_events,terminal,panel_updates)=panel.update(cx,|p,w,cx|{
                            let commands=p.services.tray.poll_commands();
                            let floating_events=floating::collect();
                            let terminal=exit_request(&commands,&floating_events);
                            // Quit wins over all pending restore, launch and
                            // ball clicks, even when this wake was deferred.
                            if already_quitting || terminal.is_some(){
                                return (commands,floating_events,terminal,None);
                            }
                            let projection=|p:&RolanApp|(p.store.revision(),p.restricted(),p.grid_icon_revision());
                            let before=projection(p);
                            let mut dirty=p.finish_work();
                            dirty|=p.settle_interrupted_layout();
                            let now=std::time::Instant::now();
                            if p.waiting_for_ctrl_release() && ctrl_deadline.is_none_or(|at|now>=at){
                                ctrl_deadline=None;
                                let active=p.activation_now(w);
                                dirty|=p.tick_ctrl_release(active,now);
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
                                if p.needs_edge_tick(){
                                    let now=std::time::Instant::now();
                                    if edge_deadline.is_none_or(|deadline|now>=deadline){
                                        dirty|=p.tick_edge_dock(now);
                                        let delay=std::time::Duration::from_millis(32);
                                        edge_deadline=Some(now+delay);
                                        let timer=cx.background_executor().timer(delay);
                                        cx.background_executor().spawn(async move{timer.await;rolan_platform_windows::wake();}).detach();
                                    }
                                }else{edge_deadline=None;}
                            }
                            for event in p.services.hotkeys.poll_events(){
                                match event.binding {
                                    HotkeyBinding::Summon=>{
                                        p.toggle_from_hotkey(w,cx);
                                        continue;
                                    }
                                    HotkeyBinding::Search=>{
                                        p.summon_from_hotkey(w,cx);
                                        continue;
                                    }
                                    HotkeyBinding::Item(id)=>{
                                        if p.restricted(){p.show_panel(None);}
                                        else if p.jobs.pending.is_none(){p.activate_item(&id);if p.jobs.pending.is_some(){p.show_panel(None);}}
                                    }
                                }
                                if p.session.is_visible(){p.focus_panel(w,cx);}
                                dirty=true;
                            }
                            if dirty{p.save_if_changed(false);if p.session.is_visible(){cx.notify();}}
                            let updates=(std::mem::take(&mut p.jobs.choose_summon),
                                !p.session.is_visible() && projection(p)!=before);
                            (commands,floating_events,terminal,Some(updates))
                        })?;
                        if let Some(request)=terminal{h.tray(request,w,cx);}
                        let Some((choose_summon,parked_grid_changed))=panel_updates else{return Ok(None);};
                        let actions=desk.events();
                        if choose_summon{h.command("choose-summon",w,cx);}
                        // Busy shell icons still complete while the panel is
                        // parked; redraw the visible grid, not that hidden HWND.
                        if parked_grid_changed && h.shown && h.check_page()=="launcher"{cx.notify();}
                        for command in commands{
                            match command{
                                TrayCommand::Notes=>{notes.send(notes::Command::Show);continue;}
                                TrayCommand::HideNotes=>{notes.send(notes::Command::HideAll);continue;}
                                TrayCommand::Refresh=>notes.send(notes::Command::Topology),
                                _=>{}
                            }
                            if command==TrayCommand::Host{if let Some(d)=deck.as_mut(){floating::Deck::collapse(d);}}
                            h.tray(command,w,cx);
                        }
                        for action in actions {
                            if action==notes::prefs::ACTION{notes.send(notes::Command::Toggle);continue;}
                            if action=="host"{if let Some(d)=deck.as_mut(){d.collapse();}}
                            if action=="launcher"{startup_trace::mark("rolan-registered-hotkey-dispatch");}
                            h.global_hotkey(&action,w,cx);
                        }
                        if let Some(d)=deck.as_mut(){
                            use floating::Action;
                            for a in floating_events{
                                match d.react(a){
                                    Some(Action::Pick(key))=>h.command(&key,w,cx),
                                    Some(Action::Open(target))=>h.controller_click(target,w,cx),
                                    Some(Action::Home)=>h.show(w,cx),Some(Action::Host)=>h.command("host",w,cx),
                                    Some(Action::Close)=>h.command("controller",w,cx),Some(Action::Quit)=>h.tray(TrayCommand::Quit,w,cx),
                                    Some(Action::Position(p))=>h.moved(p,cx),
                                    _=>{}
                                }
                            }
                        }
                        let refresh=std::mem::take(&mut h.display_changed);
                        if h.pending_refresh || workbench_caption::style_changed(){h.reconfigure(w,cx);}
                        if HOME_REFRESH.swap(false,Ordering::Relaxed){h.refresh_status(cx);}
                        Ok(Some((h.active("remote")&&h.prefs.floating,h.prefs.controller.clone(),refresh)))
                    });
                    match update.and_then(|work|work){
                        Ok(outcome)=>{
                            if retry.delayed(){startup_trace::mark("desktop-wake-recovered");}
                            break outcome;
                        }
                        Err(error)=>{
                            if !retry.delayed(){
                                startup_trace::mark(desktop_wake_reason(&error));
                            }
                            // Back off only while this undelivered wake is
                            // pending. No timer, retry or key polling at idle.
                            cx.background_executor().timer(retry.next()).await;
                        }
                    }
                };
                let Some((enabled,config,refresh))=outcome else{
                    if notes.flush(cx).await && close_if_durable(main,panel,cx).await{cx.update(|cx|cx.quit());break;}
                    notes.send(notes::Command::Resume);
                    let _=main.update(cx,|h,_,cx|{
                        h.quit=false;
                        h.restart.store(false,Ordering::Release);
                        // A conflict must never silently discard the user's
                        // data. Notify via the tray, not an unsolicited restore.
                        h.feedback("暂不能安全退出。请结束正在进行的操作，或在启动台与便签检查保存状态后再试。",cx);
                    });
                    continue;
                };
                if refresh{
                    let _=panel.update(cx,|p,_,cx|{
                        p.refresh_monitors();if !p.dock.is_docked(){p.restore_position(false);}
                        let dark=p.services.backdrop.system_is_dark();if !p.set_system_dark(dark){p.refresh_theme();}cx.notify();
                    });
                }
                if let Some(b)=badge.as_mut(){
                    let _=b.dispatch_pending(panel,cx);
                }else{rolan_badge::discard_pending();}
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

async fn check_field_input(main:gpui::WindowHandle<home::Home>,cx:&mut gpui::AsyncApp,raw:u64)->anyhow::Result<()> {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::UI::{WindowsAndMessaging::*, Input::KeyboardAndMouse::VK_DELETE};
    for (initial, index, edit, expected) in [
        ("abcd",2,Some('X'),"abXcd"),
        ("m中á🧑‍💻z","m中á".len(),None,"m中áz"),
    ]{
        main.update(cx,|h,w,cx|h.check_text_begin(initial,w,cx))?;
        let deadline=Instant::now()+Duration::from_secs(2);
        let (x,y)=loop{
            if let Some(pos)=main.update(cx,|h,w,cx|{
                let (point,text,_)=h.check_text_state(index,cx)?;
                if text!=initial{return None;}
                let scale=w.scale_factor();
                Some(((f32::from(point.x)*scale).round() as i32,
                    (f32::from(point.y)*scale).round() as i32))
            })?{break pos;}
            anyhow::ensure!(Instant::now()<deadline,"Field did not publish its actual painted shape");
            cx.background_executor().timer(Duration::from_millis(12)).await;
        };
        workbench_caption::check_client_click(raw,(x,y))?;
        cx.background_executor().timer(Duration::from_millis(45)).await;
        anyhow::ensure!(main.update(cx,|h,_,cx|h.check_text_state(index,cx).is_some_and(|(_,_,cursor)|cursor==index))?,
            "click did not set the middle grapheme caret");
        // SAFETY: this is the self-owned disposable Workbench only. Post
        // through the actual Windows queue: GPUI handles keydowns in its
        // message pump, not in a directly sent window-procedure call.
        unsafe {
            if let Some(c)=edit {
                anyhow::ensure!(PostMessageW(raw as _,WM_CHAR,c as usize,1)!=0,"could not enqueue fixture character");
            } else {
                anyhow::ensure!(PostMessageW(raw as _,WM_KEYDOWN,VK_DELETE as usize,1)!=0 &&
                    PostMessageW(raw as _,WM_KEYUP,VK_DELETE as usize,0xc000_0001)!=0,
                    "could not enqueue fixture Delete");
            }
        }
        let deadline=Instant::now()+Duration::from_secs(1);
        loop {
            let state=main.update(cx,|h,_,cx|h.check_text_state(index,cx).map(|(_,text,_)|text))?;
            if state.as_deref()==Some(expected){break;}
            anyhow::ensure!(Instant::now()<deadline,"isolated native editing at {index} expected {expected:?}, saw {state:?}");
            cx.background_executor().timer(Duration::from_millis(15)).await;
        }
        main.update(cx,|h,w,cx|h.check_text_end(w,cx))?;
    }
    Ok(())
}

// This affects diagnostic labels only, never the retry or shutdown path.
fn desktop_wake_reason(error:&anyhow::Error)->&'static str{
    // The pinned GPUI AppCell wraps RefCell's error in its own private
    // AppBorrowError. Never export the error text, which includes source locations.
    if error.is::<std::cell::BorrowMutError>() ||
        error.root_cause().to_string().starts_with("RefCell already borrowed: attempted mutable App borrow") {
        "desktop-wake-deferred-borrow"
    } else {
        "desktop-wake-deferred-window"
    }
}

#[derive(Default)]
struct WakeBackoff(u32);
impl WakeBackoff {
    fn delayed(&self)->bool{self.0!=0}
    fn next(&mut self)->std::time::Duration{
        let delay=std::time::Duration::from_millis(8 << self.0.min(4));
        self.0=self.0.saturating_add(1);
        delay
    }
}

fn exit_request(commands:&[TrayCommand],events:&[floating::Action])->Option<TrayCommand> {
    if commands.contains(&TrayCommand::Quit) || events.contains(&floating::Action::Quit) {
        Some(TrayCommand::Quit)
    } else if commands.contains(&TrayCommand::Restart) {
        Some(TrayCommand::Restart)
    } else {None}
}

// Drain existing work on the UI executor, then require an ACK of this exact
// revision. If a drop or a launch reply won the race, flush the NEW revision
// within the same deadline instead of reopening the Workbench or losing data.
async fn close_if_durable(main:gpui::WindowHandle<home::Home>,panel:home::Panel,cx:&mut gpui::AsyncApp)->bool{
    use std::time::{Duration,Instant};
    let deadline=Instant::now()+Duration::from_secs(4);
    loop {
        if Instant::now()>=deadline {return false;}
        let Ok(ready)=main.update(cx,|h,_,_|h.ready_to_exit()) else{return false;};
        let Ok((blocked,barrier))=panel.update(cx,|p,_,cx|{
            p.end_item_capture();
            let changed=p.end_layout_gesture();
            if p.finish_work() || changed {cx.notify();}
            let busy=p.jobs.busy || p.jobs.intaking || p.jobs.dialog || p.jobs.verifying;
            let barrier=(ready && !busy && !p.jobs.hold).then(||(p.store.revision(),p.save_before_exit()));
            (p.jobs.hold,barrier)
        })else{return false;};
        if blocked{return false;}
        let Some((revision,barrier))=barrier else{
            cx.background_executor().timer(Duration::from_millis(20)).await;
            continue;
        };
        let ack=barrier.recv();
        let timeout=cx.background_executor().timer(deadline.saturating_duration_since(Instant::now()));
        futures::pin_mut!(ack,timeout);
        let saved=matches!(futures::future::select(ack,timeout).await,futures::future::Either::Left((Ok(true),_)));
        let Ok((hold,done))=panel.update(cx,|p,_,cx|{
            if p.finish_work(){cx.notify();}
            let done=saved && !p.jobs.hold && !p.jobs.busy && !p.jobs.intaking
                && !p.jobs.dialog && !p.jobs.verifying && p.store.revision()==revision;
            if done{p.services.tray.remove();}
            (p.jobs.hold,done)
        })else{return false;};
        if done{return true;}
        if hold || !saved{return false;}
    }
}

#[cfg(test)]
mod exit_tests {
    use super::*;
    #[test]
    fn pending_wake_backoff_is_bounded_and_resets_after_a_delivery(){
        let mut retry=WakeBackoff::default();
        assert!(!retry.delayed());
        let samples=(0..8).map(|_|retry.next().as_millis()).collect::<Vec<_>>();
        assert_eq!(samples,[8,16,32,64,128,128,128,128]);
        assert!(retry.delayed());
        assert_eq!(WakeBackoff::default().next().as_millis(),8);
    }

    #[test]
    fn quit_dominates_stale_restore_clicks_restart_and_controller() {
        use TrayCommand::*;
        assert_eq!(exit_request(&[Presence(false),Restart,Quit,Toggle,LeftClick,Workbench], &[floating::Action::Home]), Some(Quit));
        assert_eq!(exit_request(&[Workbench, Restart], &[floating::Action::Quit]), Some(Quit));
        assert_eq!(exit_request(&[Restart, Toggle], &[]), Some(Restart));
        assert_eq!(exit_request(&[Workbench, Toggle], &[floating::Action::Home]), None);
    }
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
        let active=panel.activation_now(win);
        if active && !win.is_window_active(){
            if let Some(probe)=&panel.package_controls{probe.record_stale_blur();}
        }
        if !active{panel.end_item_capture();}
        if panel.on_window_active_changed(active){cx.notify();}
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
