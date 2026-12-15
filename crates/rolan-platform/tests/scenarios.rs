// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! PRD §2 使用场景的端到端集成测试（不含 GUI）。
//!
//! 每个测试对应 PRD 的一个场景编号，把“核心逻辑 + 平台抽象”串起来跑一遍，
//! 用假平台实现替代真实系统调用。

use std::time::{Duration, Instant};

use rolan_core::model::{
    FolderMode, Group, Hotkey, Item, ItemKind, LinkState, ScreenEdge, SystemAction, TerminalKind,
};
use rolan_core::persist::{DataPaths, ImportMode, LoadSource, Repository, import_from_str};
use rolan_core::reorder::GridMetrics;
use rolan_core::search::QueryMode;
use rolan_core::session::{PanelMode, PanelSession};
use rolan_core::store::AppStore;

fn metrics(columns: usize) -> GridMetrics {
    GridMetrics {
        cell_width: 80.0,
        cell_height: 88.0,
        gap_x: 8.0,
        gap_y: 8.0,
        padding_x: 12.0,
        padding_y: 12.0,
        columns,
    }
}

fn new_repo() -> (tempfile::TempDir, Repository) {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataPaths::with_root(tmp.path().join("Rolan"));
    paths.ensure_dirs().unwrap();
    (tmp, Repository::new(paths))
}

/// S1：把桌面/任务栏图标拖进分组，重启后完全恢复。
#[test]
fn s1_add_items_group_them_and_survive_restart() {
    let (_tmp, repo) = new_repo();
    let (mut store, source, _) = AppStore::load(repo.clone());
    assert_eq!(source, LoadSource::FirstRun);

    let common = store.selected_group_id().unwrap();
    store.rename_group(&common, "常用");
    let dev = store.add_group("开发");
    store.set_group_emoji(&dev, Some("🛠".into()));

    store.add_item(
        &common,
        Item::new("微信", ItemKind::App, r"C:\Program Files\WeChat\WeChat.exe"),
    );
    store.add_item(
        &common,
        Item::new("文档", ItemKind::Folder, r"D:\我的 文档"),
    );
    store.add_item(
        &dev,
        Item::new("VS Code", ItemKind::App, r"C:\Code\Code.exe"),
    );
    let uwp = store
        .add_item(
            &dev,
            Item::new(
                "计算器",
                ItemKind::UwpApp,
                "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            ),
        )
        .unwrap()
        .0;

    // 调整组内顺序，验证顺序也会被持久化
    store.move_item_within_group(&dev, 0, 2);
    assert!(store.save_now());

    // “重启”
    let (reloaded, source, warnings) = AppStore::load(repo);
    assert_eq!(source, LoadSource::DataFile);
    assert!(warnings.is_empty());
    assert_eq!(reloaded.groups().len(), 2);
    assert_eq!(reloaded.groups()[1].tab_label(), "🛠 开发");
    let dev_items: Vec<&str> = reloaded.groups()[1]
        .items
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(dev_items, vec!["计算器", "VS Code"], "组内顺序必须恢复");
    assert_eq!(
        reloaded.database().find_item(&uwp).unwrap().kind,
        ItemKind::UwpApp
    );
}

/// S2：呼出 → 打开项目 → 用完自动隐藏（且不归还焦点）。
#[test]
fn s2_summon_launch_then_auto_hide_without_focus_return() {
    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    let id = store
        .add_item(&group, Item::new("项目目录", ItemKind::Folder, r"D:\proj"))
        .unwrap()
        .0;

    let mut session = PanelSession::default();
    session.show(Some(0x1234_5678), false);
    assert!(session.is_visible());

    // 启动项目
    store.record_launch(&id);
    session.note_launch();
    assert!(store.settings().summon.hide_after_launch);
    assert_eq!(session.hide(), None, "启动了项目就不该归还焦点");
}

/// S2b / §5.3.1b：ESC 关闭且未启动任何项目时，焦点必须归还。
#[test]
fn s2b_escape_returns_focus_to_previous_window() {
    let mut session = PanelSession::default();
    session.show(Some(0xC0DE), false);
    session.push_char('w');
    assert_eq!(session.hide(), Some(0xC0DE));
}

/// S3：贴边吸附 —— 感应条与滑出/收起位置在混合 DPI 下都正确。
#[test]
fn s3_edge_dock_geometry_on_mixed_dpi() {
    use rolan_core::geometry::{MonitorInfo, Rect, concealed_rect, revealed_rect, sensor_bar_rect};

    let hidpi = MonitorInfo {
        key: r"\\.\DISPLAY2".into(),
        monitor_rect: Rect::new(1920, 0, 1920 + 3840, 2160),
        work_rect: Rect::new(1920, 0, 1920 + 3840, 2160),
        scale: 2.0,
        is_primary: false,
    };
    let panel = Rect::from_size(1920, 300, 1440, 920);

    let revealed = revealed_rect(ScreenEdge::Right, &hidpi, panel);
    assert_eq!(revealed.right, hidpi.monitor_rect.right);

    let concealed = concealed_rect(ScreenEdge::Right, &hidpi, revealed, 3.0);
    assert_eq!(concealed.left, hidpi.monitor_rect.right - 6, "3 DIP × 2 = 6px");

    let bar = sensor_bar_rect(ScreenEdge::Right, &hidpi, 3.0, revealed);
    assert_eq!(bar.width(), 6);
    assert_eq!(bar.right, hidpi.monitor_rect.right);
}

/// S4：输入 `wx` 搜到微信，输入 `vsc` 搜到 VS Code，Enter 打开第一项。
#[test]
fn s4_pinyin_search_then_enter_opens_first_hit() {
    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    for (name, target) in [
        ("微信", r"C:\WeChat.exe"),
        ("Visual Studio Code", r"C:\Code.exe"),
        ("网易云音乐", r"C:\cloudmusic.exe"),
    ] {
        store.add_item(&group, Item::new(name, ItemKind::App, target));
    }

    let mut session = PanelSession::default();
    session.show(None, false);
    for c in "wx".chars() {
        session.push_char(c);
    }
    let hits = store.search(session.query(), 20);
    session.set_query(session.query().to_string(), hits);
    assert_eq!(session.mode(), PanelMode::Search);
    assert_eq!(session.active_hit().unwrap().name, "微信");

    session.clear_query();
    for c in "vsc".chars() {
        session.push_char(c);
    }
    let hits = store.search(session.query(), 20);
    session.set_query(session.query().to_string(), hits);
    assert_eq!(session.active_hit().unwrap().name, "Visual Studio Code");
}

/// S5：Alt+1 直接起微信，面板都不用开。
#[test]
fn s5_per_item_hotkey_binding_and_conflicts() {
    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    let wechat = store
        .add_item(&group, Item::new("微信", ItemKind::App, r"C:\WeChat.exe"))
        .unwrap()
        .0;
    let qq = store
        .add_item(&group, Item::new("QQ", ItemKind::App, r"C:\QQ.exe"))
        .unwrap()
        .0;

    let alt1 = Hotkey::parse("Alt+1").unwrap();
    assert!(store.set_item_hotkey(&wechat, Some(alt1)));
    assert!(!store.set_item_hotkey(&qq, Some(alt1)), "应用内冲突必须阻止");
    assert!(!store.set_item_hotkey(&qq, Some(Hotkey::default_summon())), "与呼出键冲突");

    // 平台层批量注册
    let mut manager = rolan_platform::NoopHotkeyManager::default();
    let mut desired = vec![(
        rolan_platform::HotkeyBinding::Summon,
        store.settings().summon.hotkey,
    )];
    for (id, hk) in store.item_hotkeys() {
        desired.push((rolan_platform::HotkeyBinding::Item(id), hk));
    }
    let failures = rolan_platform::hotkey::apply_bindings(&mut manager, &desired);
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(manager.active_bindings().len(), 2);

    // 触发单项热键
    use rolan_platform::HotkeyManager;
    manager.simulate(alt1);
    let events = manager.poll_events();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].binding,
        rolan_platform::HotkeyBinding::Item(wechat.clone())
    );

    // 解绑后立即释放
    assert!(store.set_item_hotkey(&wechat, None));
    assert!(store.item_hotkeys().is_empty());
}

/// S6：`>ipconfig /all` 在终端里执行。
#[test]
fn s6_command_mode_builds_terminal_invocation() {
    let mut session = PanelSession::default();
    session.show(None, false);
    for c in ">ipconfig /all".chars() {
        session.push_char(c);
    }
    let QueryMode::Command(command) = session.query_mode() else {
        panic!("应进入命令模式");
    };
    assert_eq!(command, "ipconfig /all");

    let wt_available = |program: &str| program == "wt.exe";
    let process = rolan_core::cmdline::terminal_command(TerminalKind::Auto, &command, &wt_available);
    assert_eq!(process.program, "wt.exe");
    // 完整命令行必须能被 CommandLineToArgvW 规则原样解析回来
    let parsed = rolan_core::cmdline::parse_arguments(&process.command_line());
    assert_eq!(parsed[0], "wt.exe");
    assert_eq!(parsed.last().unwrap(), "ipconfig /all");
}

/// S7：把 `ms-settings:bluetooth` 做成一个图标。
#[test]
fn s7_shell_uri_item_becomes_a_launch_request() {
    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    let id = store
        .add_item(
            &group,
            Item::new("蓝牙设置", ItemKind::ShellUri, "ms-settings:bluetooth"),
        )
        .unwrap()
        .0;
    let item = store.database().find_item(&id).unwrap();
    let request = rolan_platform::LaunchRequest::from_item(item, TerminalKind::Auto, &|_| false);
    assert_eq!(
        request,
        rolan_platform::LaunchRequest::ShellUri {
            uri: "ms-settings:bluetooth".into()
        }
    );

    let launcher = rolan_platform::NoopLauncher::default();
    use rolan_platform::Launcher;
    launcher.launch(&request).unwrap();
    assert_eq!(launcher.recorded().len(), 1);
}

/// S8：隐藏后再呼出需要验证；无 Hello / PIN 时保持锁定。
#[test]
fn s8_lock_when_hidden_flow() {
    use rolan_platform::{NoopVerifier, UserVerifier};

    let mut session = PanelSession::default();
    session.show(None, true);
    assert_eq!(session.mode(), PanelMode::Locked);

    let verifier = NoopVerifier;
    let outcome = verifier.verify("解锁 Rolan 面板");
    assert!(!outcome.should_unlock(), "无 Hello/PIN 应保持锁定");
    assert!(outcome.user_message().is_some(), "但要给出提示");
    assert_eq!(session.mode(), PanelMode::Locked);
    if rolan_platform::VerificationOutcome::Verified.should_unlock() { session.unlock(); }
    assert_eq!(session.mode(), PanelMode::Browse);
}

/// S9：换机时把数据目录整个拷走即可恢复；导出再导入还原率 100%。
#[test]
fn s9_export_import_round_trip_and_snapshot_recovery() {
    let (tmp, repo) = new_repo();
    let (mut store, _, _) = AppStore::load(repo.clone());
    let group = store.selected_group_id().unwrap();
    store.add_item(&group, Item::new("微信", ItemKind::App, r"C:\WeChat.exe"));
    let mut extra = Group::new("网址");
    extra
        .items
        .push(Item::new("GitHub", ItemKind::Url, "https://github.com"));
    store.database_mut_for_import().groups.push(extra);
    store.save_now();

    // 导出
    let out = tmp.path().join("rolan-export.json");
    repo.export(store.database(), &out).unwrap();
    let text = std::fs::read_to_string(&out).unwrap();

    // 到一台“新机器”上覆盖导入
    let (_tmp2, repo2) = new_repo();
    let (mut fresh, _, _) = AppStore::load(repo2);
    let report = {
        let db = fresh.database_mut_for_import();
        import_from_str(db, &text, ImportMode::Overwrite).unwrap()
    };
    assert_eq!(report.items_added, 2);
    assert_eq!(fresh.database().groups.len(), 2);
    assert_eq!(fresh.database().total_items(), 2);

    // 快照恢复：写坏 data.json 后仍能从 .bak 起来
    store.add_item(&group, Item::new("QQ", ItemKind::App, r"C:\QQ.exe"));
    store.save_now();
    std::fs::write(&repo.paths.data_file, b"{ corrupted").unwrap();
    let (recovered, source, warnings) = AppStore::load(repo);
    assert!(
        matches!(source, LoadSource::Backup | LoadSource::Snapshot(_)),
        "{source:?}"
    );
    assert!(!warnings.is_empty());
    assert!(recovered.database().total_items() >= 1);
}

/// §5.1.3：排序模式下的拖拽与批量移动，提交到数据后顺序正确。
#[test]
fn reorder_mode_drag_commits_expected_order() {
    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    for name in ["A", "B", "C", "D", "E"] {
        store.add_item(&group, Item::new(name, ItemKind::File, "x"));
    }

    let mut session = PanelSession::default();
    session.show(None, false);
    assert!(session.set_reorder_mode(true));

    let m = metrics(4);
    session.select_only(0);
    session.begin_reorder(0, m.cell_center(0));
    // 拖到第 3 格右半边 → 插入下标 3
    let (cx, cy) = m.cell_center(2);
    session.update_reorder((cx + m.cell_width * 0.45, cy), &m, 5);
    let snapshot = session.reorder.clone().unwrap();
    assert!(snapshot.started);
    assert!(store.move_item_within_group(&group, snapshot.from, snapshot.to));
    session.cancel_reorder();

    let names: Vec<&str> = store.groups()[0]
        .items
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(names, vec!["B", "C", "A", "D", "E"]);

    // 松开 Alt 退出排序模式
    assert!(session.set_reorder_mode(false));
    assert_eq!(session.mode(), PanelMode::Browse);
}

/// §5.1.3c：框选 + 批量删除。
#[test]
fn marquee_select_then_batch_delete() {
    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    let mut ids = Vec::new();
    for name in ["A", "B", "C", "D"] {
        ids.push(
            store
                .add_item(&group, Item::new(name, ItemKind::File, "x"))
                .unwrap()
                .0,
        );
    }

    let m = metrics(4);
    let mut session = PanelSession::default();
    session.begin_marquee((10.0, 10.0), false);
    session.update_marquee((150.0, 60.0), &m, 4);
    let selected = session.selection();
    assert_eq!(selected, vec![0, 1]);

    let to_remove: Vec<_> = selected.iter().map(|i| ids[*i].clone()).collect();
    assert_eq!(store.remove_items(&to_remove), 2);
    let names: Vec<&str> = store.groups()[0]
        .items
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(names, vec!["C", "D"]);
}

/// §5.2.5：断链 → 重新定位 → 恢复可用。
#[test]
fn broken_link_then_relocate() {
    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    let id = store
        .add_item(&group, Item::new("报告", ItemKind::File, r"D:\旧\报告.docx"))
        .unwrap()
        .0;

    store.set_link_state(&id, LinkState::Broken);
    assert!(store.database().find_item(&id).unwrap().is_broken());
    assert!(store.relocate_item(&id, r"E:\新\报告.docx"));
    let item = store.database().find_item(&id).unwrap();
    assert_eq!(item.link_state, LinkState::Ok);
    assert_eq!(item.target, r"E:\新\报告.docx");
}

/// §5.6：系统操作项目走 SystemActions，破坏性操作被标注。
#[test]
fn system_action_items_route_to_platform() {
    use rolan_platform::{NoopSystemActions, SystemActions};

    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    let added = store.add_system_action_items(
        &group,
        &[SystemAction::LockScreen, SystemAction::Shutdown, SystemAction::ScreenClip],
    );
    assert_eq!(added, 3);

    let service = NoopSystemActions::default();
    for item in store.groups()[0].items.iter() {
        let action = item.system_action.unwrap();
        service.perform(action).unwrap();
    }
    assert_eq!(service.recorded().len(), 3);
    assert!(SystemAction::Shutdown.is_destructive());
    assert!(!SystemAction::LockScreen.is_destructive());
}

/// §5.2.7：文件夹“在此处打开终端”会转成进程命令而不是 Shell 打开。
#[test]
fn folder_open_terminal_here_becomes_process_command() {
    let mut item = Item::new("项目", ItemKind::Folder, r"D:\proj 1");
    item.launch.folder_mode = FolderMode::OpenTerminalHere;
    let request = rolan_platform::LaunchRequest::from_item(&item, TerminalKind::Cmd, &|_| false);
    match request {
        rolan_platform::LaunchRequest::Process {
            command,
            working_directory,
        } => {
            assert_eq!(command.program, "cmd.exe");
            assert_eq!(working_directory.as_deref(), Some(r"D:\proj 1"));
            assert_eq!(command.args[1], r#"cd /d "D:\proj 1""#);
        }
        other => panic!("unexpected: {other:?}"),
    }
}

/// §5.8.2：防抖写入既不会太早写，也不会一直不写。
#[test]
fn debounced_write_eventually_flushes() {
    let (_tmp, repo) = new_repo();
    let paths = repo.paths.clone();
    let (mut store, _, _) = AppStore::load(repo);
    let group = store.selected_group_id().unwrap();
    store.add_item(&group, Item::new("A", ItemKind::File, "x"));

    let t0 = Instant::now();
    assert!(!store.flush_if_needed(t0), "刚变更不该立即落盘");
    assert!(!paths.data_file.exists());
    assert!(store.flush_if_needed(t0 + Duration::from_secs(1)));
    assert!(paths.data_file.exists());
    assert!(!store.is_dirty());
}

/// §5.4.3：已安装应用并入搜索，被选中后加入分组即变成普通项目。
#[test]
fn installed_app_search_then_adopt() {
    use rolan_platform::app_scan::InstalledApp;

    let mut store = AppStore::new(rolan_core::model::Database::first_run());
    let group = store.selected_group_id().unwrap();
    let scanned = vec![
        InstalledApp::win32("画图", r"C:\Windows\system32\mspaint.exe"),
        InstalledApp::uwp("计算器", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
    ];
    let payload: Vec<(String, String, ItemKind)> = scanned
        .iter()
        .map(|a| (a.name.clone(), a.target.clone(), a.kind))
        .collect();
    store.index_installed_apps(&payload);

    let hits = store.search("ht", 10);
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].name, "画图");
    assert_eq!(hits[0].source, rolan_core::search::HitSource::InstalledApp);
    assert!(hits[0].group_id.is_none());

    // 采纳后成为面板项目
    store.add_item(&group, scanned[0].to_item());
    let hits = store.search("ht", 10);
    assert!(hits.iter().any(|h| h.source == rolan_core::search::HitSource::Panel));
}
