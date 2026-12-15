#![cfg_attr(windows, windows_subsystem = "windows")]

mod catalog;
#[cfg(windows)]
mod crypto;
mod desk;
mod launcher;
mod power;
#[cfg(any(windows, test))]
mod remote;
mod shortcuts;
mod store;
#[cfg(windows)]
mod wheel;

use anyhow::{bail, ensure, Context, Result};
use desk::Desk;
use serde_json::{json, Value};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WebviewWindow, WindowEvent,
};
use tauri_plugin_global_shortcut::ShortcutState;

fn tray_menu(app: &AppHandle) -> Result<Menu<tauri::Wry>> {
    let desk = app.state::<Desk>();
    let s = desk.locked();
    let menu = Menu::new(app)?;
    let entry = |id: &str, label: &str, enabled: bool| -> Result<()> {
        menu.append(&MenuItem::with_id(app, id, label, enabled, None::<&str>)?)?;
        Ok(())
    };
    let separator = || -> Result<()> {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        Ok(())
    };
    let active = |module| s.prefs.active(module, s.login_only);
    entry("home", "打开工作台", true)?;
    if active("launcher") {
        entry("launcher", "搜索启动项…", true)?;
        for item in s.prefs.library.items.iter().filter(|i| i.pinned).take(5) {
            entry(
                &format!("item:{}", item.id),
                &format!("  {}", item.name.replace('&', "&&")),
                true,
            )?;
        }
    }
    if active("power") || active("wheel") || active("remote") {
        separator()?;
    }
    if active("power") {
        entry(
            "power-toggle",
            if s.power.is_some() {
                "暂停保持唤醒"
            } else {
                "恢复保持唤醒"
            },
            true,
        )?;
    }
    if active("remote") {
        entry("remote", "远程桌面…", true)?;
        entry("next", "切换到下一会话", true)?;
        entry("host", "返回本机桌面", true)?;
    }
    if active("wheel") {
        entry("wheel", "滚轮与接收器…", true)?;
        entry("wheel-pause", "暂停 / 恢复自动修复", true)?;
        entry("wheel-fix", "按当前策略检查滚轮", true)?;
    }
    separator()?;
    entry("settings", "设置与快捷键…", true)?;
    entry("quit", "退出 PA Work Tools", true)?;
    Ok(menu)
}

fn report(app: &AppHandle, message: String) {
    if let Some(desk) = app.try_state::<Desk>() {
        desk.locked().error = Some(message.clone());
    }
    let _ = app.emit_to("main", "problem", message);
}
fn refresh(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id("desk") {
        if let Err(e) = tray_menu(app).and_then(|m| Ok(tray.set_menu(Some(m))?)) {
            report(app, format!("无法更新托盘：{e}"));
        }
    }
    #[cfg(windows)]
    sync_switcher(app);
}

#[cfg(windows)]
fn sync_switcher(app: &AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static CREATING: AtomicBool = AtomicBool::new(false);
    let enabled = |app: &AppHandle| {
        let desk = app.state::<Desk>();
        let s = desk.locked();
        s.prefs.floating && s.prefs.active("remote", s.login_only)
    };
    if let Some(w) = app.get_webview_window("switcher") {
        if enabled(app) {
            let _ = w.show();
        } else {
            let _ = w.hide();
        }
    } else if enabled(app) && !CREATING.swap(true, Ordering::SeqCst) {
        let app = app.clone();
        // WebView2 window construction must not block the IPC/main thread.
        std::thread::spawn(move || {
            let window = tauri::WebviewWindowBuilder::new(
                &app,
                "switcher",
                tauri::WebviewUrl::App("switcher.html".into()),
            )
            .title("PA · 会话切换")
            .always_on_top(true)
            .skip_taskbar(true)
            .inner_size(298., 220.)
            .min_inner_size(220., 130.)
            .visible(false)
            .build();
            CREATING.store(false, Ordering::SeqCst);
            match window {
                Ok(w) if enabled(&app) => {
                    let _ = w.show();
                }
                Err(e) => report(&app, format!("无法显示悬浮切换器：{e}")),
                _ => {}
            }
        });
    }
}

fn show(app: &AppHandle, page: &str) -> Result<()> {
    if let Some(d) = app.try_state::<Desk>() {
        d.activate(app, true);
        refresh(app);
    }
    let win = app.get_webview_window("main").context("主窗口不存在")?;
    win.unminimize()?;
    win.show()?;
    win.set_focus()?;
    if !page.is_empty() {
        app.emit_to("main", "navigate", page)?;
    }
    Ok(())
}

fn dispatch(app: &AppHandle, action: &str) -> Result<()> {
    let desk = app.state::<Desk>();
    match action {
        "quit" => app.exit(0),
        "home" | "settings" | "remote" | "wheel" | "launcher" | "power" => show(app, action)?,
        "power-toggle" => {
            desk.toggle_power()?;
            refresh(app);
            app.emit_to("main", "monitor", ())?;
        }
        "wheel-pause" | "wheel-fix" => desk.wheel_op(&action[6..], Value::Null)?,
        "host" | "next" | "previous" => {
            desk.remote(action, Value::Null)?;
            if action == "host" {
                if let Some(w) = app.get_webview_window("main") {
                    if desk.locked().tray {
                        w.hide()?;
                    } else {
                        w.minimize()?;
                    }
                }
            }
        }
        key if key.starts_with("slot:") => {
            desk.remote(key, Value::Null)?;
        }
        key if key.starts_with("item:") => desk.launch(&key[5..], false)?,
        _ => bail!("操作不存在"),
    }
    Ok(())
}

fn handle(app: &AppHandle, action: &str) {
    if let Err(e) = dispatch(app, action) {
        report(app, e.to_string());
        let _ = show(app, "");
    }
}

fn desk_request(win: &WebviewWindow, op: &str, data: Value) -> Result<Value> {
    let app = win.app_handle();
    let desk = app.state::<Desk>();
    if win.label() == "switcher" {
        return match op {
            "monitor" => desk.monitor("switcher"),
            "activate" => {
                let id = data.as_str().context("缺少会话")?;
                ensure!(
                    id == "host"
                        || id == "next"
                        || id == "previous"
                        || id.split_once(':').is_some_and(
                            |(p, h)| p.parse::<u32>().is_ok() && h.parse::<isize>().is_ok()
                        ),
                    "会话格式错误"
                );
                desk.remote(id, Value::Null)
            }
            _ => bail!("操作不允许"),
        };
    }
    ensure!(win.label() == "main", "未知窗口");
    match op {
        "state" => return Ok(desk.view(app)),
        "monitor" => return desk.monitor(data.as_str().unwrap_or("")),
        "save" | "restore" => {
            let revision = data["revision"].as_u64().context("缺少版本")?;
            if op == "restore" {
                desk.restore(app, revision)?;
            } else {
                let prefs = serde_json::from_value(data["prefs"].clone())?;
                desk.save(
                    app,
                    prefs,
                    revision,
                    data["sync"].as_bool().unwrap_or(false),
                )?;
            }
            refresh(app);
            return Ok(desk.view(app));
        }
        "launch" => desk.launch(
            data["id"].as_str().context("缺少条目标识")?,
            data["reveal"] == true,
        )?,
        "wheel" => desk.wheel_op(
            data["action"].as_str().context("缺少操作")?,
            data["value"].clone(),
        )?,
        "remote" => {
            return desk.remote(
                data["action"].as_str().context("缺少操作")?,
                data["value"].clone(),
            )
        }
        "action" => dispatch(app, data.as_str().context("未知操作")?)?,
        "id" => return Ok(json!(uuid::Uuid::new_v4().to_string())),
        _ => bail!("未知请求"),
    }
    Ok(Value::Null)
}

#[tauri::command]
fn request(window: WebviewWindow, op: String, data: Value) -> Result<Value, String> {
    desk_request(&window, &op, data).map_err(|e| e.to_string())
}

async fn file_request(win: WebviewWindow, op: String) -> Result<Value> {
    ensure!(win.label() == "main", "仅主窗口可选择文件");
    if op == "catalog" {
        let desk = win.state::<Desk>();
        {
            let s = desk.locked();
            ensure!(
                s.prefs.active("launcher", s.login_only) && !s.prefs.library.locked,
                "请先开启并解锁启动台"
            );
        }
        let apps = tauri::async_runtime::spawn_blocking(catalog::applications).await?;
        return Ok(json!(apps));
    }
    let dialog = rfd::AsyncFileDialog::new();
    match op.as_str() {
        "file" | "folder" => {
            let file = if op == "file" {
                dialog.pick_file().await
            } else {
                dialog.pick_folder().await
            };
            if let Some(file) = file {
                return Ok(json!(file.path().to_string_lossy()));
            }
        }
        "import" => {
            if let Some(file) = dialog
                .add_filter("启动台 JSON", &["json"])
                .pick_file()
                .await
            {
                let bytes = store::read(file.path())?;
                return Ok(json!(launcher::preview(&bytes)?));
            }
        }
        "export" => {
            if let Some(file) = dialog
                .set_file_name("launcher.json")
                .add_filter("JSON", &["json"])
                .save_file()
                .await
            {
                let desk = win.state::<Desk>();
                let mut library = desk.locked().prefs.library.clone();
                for i in &mut library.items {
                    i.hotkey.clear();
                }
                store::atomic(file.path(), &serde_json::to_vec_pretty(&library)?)?;
                return Ok(json!(true));
            }
        }
        #[cfg(windows)]
        "import-vault" | "export-vault" => {
            let desk = win.state::<Desk>();
            {
                let s = desk.locked();
                ensure!(s.prefs.active("remote", s.login_only), "先启用远程桌面");
            }
            if op == "import-vault" {
                if let Some(file) = dialog.pick_file().await {
                    return Ok(json!(remote::native::load(file.path())?));
                }
            } else if let Some(file) = dialog.set_file_name("sessions.dat").save_file().await {
                let p = remote::native::load(&desk.root.join("sessions.dat"))?;
                remote::native::save(file.path(), &p)?;
                return Ok(json!(true));
            }
        }
        _ => bail!("不支持的文件操作"),
    }
    Ok(Value::Null)
}

#[tauri::command]
async fn choose(window: WebviewWindow, op: String) -> Result<Value, String> {
    file_request(window, op).await.map_err(|e| e.to_string())
}

fn main() {
    let context = tauri::generate_context!();
    if std::env::args().any(|a| a == "--check-package") {
        // CI entry point: never registers a shortcut, touches HID or modifies login items.
        store::Settings::default()
            .validate()
            .expect("invalid defaults");
        assert!(context.default_window_icon().is_some());
        assert!(include_str!("../web/index.html").contains("desk.js"));
        return;
    }
    let login = std::env::args().any(|a| a == "--login");
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|s| s == "--login") {
                let _ = show(app, "home");
            }
        }))
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg("--login")
                .build(),
        )
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, key, event| {
                    if event.state == ShortcutState::Pressed {
                        let action = app
                            .try_state::<Desk>()
                            .and_then(|d| d.locked().bound.get(&key.id()).map(|(_, a)| a.clone()));
                        if let Some(action) = action {
                            handle(app, &action);
                        }
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![request, choose])
        .setup(move |app| {
            let root = app.path().app_local_data_dir()?;
            app.manage(Desk::start(root, login));
            let desk = app.state::<Desk>();
            let register = || -> Result<()> {
                let menu = tray_menu(app.handle())?;
                TrayIconBuilder::with_id("desk")
                    .icon(app.default_window_icon().context("没有图标")?.clone())
                    .tooltip("PA Work Tools")
                    .menu(&menu)
                    .show_menu_on_left_click(cfg!(target_os = "macos"))
                    .on_menu_event(|app, e| handle(app, e.id().as_ref()))
                    .on_tray_icon_event(|tray, event| {
                        if !cfg!(target_os = "macos")
                            && matches!(
                                event,
                                TrayIconEvent::Click {
                                    button: MouseButton::Left,
                                    button_state: MouseButtonState::Up,
                                    ..
                                }
                            )
                        {
                            let _ = show(tray.app_handle(), "home");
                        }
                    })
                    .build(app)?;
                Ok(())
            };
            match register() {
                Ok(()) => desk.locked().tray = true,
                Err(e) => report(app.handle(), format!("托盘不可用，关闭窗口将退出：{e}")),
            }
            desk.activate(app.handle(), false);
            refresh(app.handle());
            let must_show = {
                let s = desk.locked();
                !login || !s.tray || s.error.is_some()
            };
            if must_show {
                let main = app
                    .get_webview_window("main")
                    .expect("configured main webview");
                main.show()?;
                main.set_focus()?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main"
                    && window.try_state::<Desk>().is_some_and(|d| d.locked().tray)
                {
                    if window.hide().is_ok() {
                        api.prevent_close();
                    }
                }
            }
            if let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                if window.label() == "main" {
                    let _ = window.emit_to(
                        "main",
                        "dropped",
                        paths.iter().take(100).collect::<Vec<_>>(),
                    );
                }
            }
        })
        .build(context)
        .expect("PA Work Tools failed to initialize");
    app.run(|handle, event| {
        #[cfg(target_os = "macos")]
        if matches!(event, tauri::RunEvent::Reopen { .. }) {
            let _ = show(handle, "");
        }
        if matches!(event, tauri::RunEvent::Exit) {
            if let Some(desk) = handle.try_state::<Desk>() {
                let mut s = desk.locked();
                s.power = None;
                #[cfg(windows)]
                {
                    s.wheel = None;
                }
            }
        }
    });
}
