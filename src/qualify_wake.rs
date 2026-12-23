//! Narrow hosted probes for the ordinary packaged application's Windows
//! qualification. Disabled unless its existing isolated trace is enabled.
//! The fixture does not post WM_HOTKEY, invoke actions or force activation.
use gpui::{AsyncApp, WindowHandle};
use std::{cell::RefCell, sync::Arc};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{
        EndMenu, GetGUIThreadInfo, GUITHREADINFO, GUI_INMENUMODE, SendMessageW,
        SC_KEYMENU, WM_APP, WM_SYSCOMMAND,
    },
};

pub const REQUEST: u32 = WM_APP + 0x3d1;
pub const RELEASE_CAPTURE: u32 = WM_APP + 0x3d2;

#[derive(Clone, Copy)]
enum Fixture { Snapshot, Modal }

thread_local! {
    static SINK: RefCell<Option<async_channel::Sender<Fixture>>> = const { RefCell::new(None) };
}

pub fn request(hwnd: HWND, command: usize) -> bool {
    let command = match command {
        1 => Fixture::Snapshot,
        2 => Fixture::Modal,
        3 if crate::startup_trace::ci_enabled() => {
            // End the hosted fixture's own real menu on its owner thread,
            // independent of which inner popup USER32 reports as foreground.
            // This never sends a key, changes focus, drains or routes events.
            let mut gui = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default()
            };
            // SAFETY: already executing in this fixture Workbench subclass.
            return unsafe {
                GetGUIThreadInfo(GetCurrentThreadId(), &mut gui) != 0
                    && gui.hwndMenuOwner == hwnd
                    && gui.flags & GUI_INMENUMODE != 0
                    && EndMenu() != 0
            };
        }
        _ => return false,
    };
    SINK.with_borrow(|slot| slot.as_ref().is_some_and(|tx| tx.try_send(command).is_ok()))
}

pub fn install(
    main: WindowHandle<crate::home::Home>,
    panel: crate::home::Panel,
    cx: &mut AsyncApp,
    raw: u64,
    desk: Arc<crate::desk::Desk>,
) {
    if !crate::startup_trace::ci_enabled() { return; }
    let (tx,rx) = async_channel::bounded(1);
    SINK.with_borrow_mut(|slot| *slot = Some(tx));
    cx.spawn(async move |cx| {
        let report = desk.root.join("launcher-fixture.json");
        while let Ok(command) = rx.recv().await {
            match command {
                Fixture::Snapshot => {
                    let observation = panel.update(cx, |p,w,_| {
                        let grid = p.grid_bounds_slot().get().filter(|b| b.size.width > gpui::px(0.));
                        let metrics = p.grid_metrics();
                        let scale = w.scale_factor();
                        let cells = grid.map(|bounds| [0,1].map(|index| {
                            let (x,y) = metrics.cell_origin(index);
                            let width = metrics.cell_width * if index == 0 {0.48} else {0.82};
                            let x = f32::from(bounds.origin.x) + x + width;
                            let y = f32::from(bounds.origin.y) + y + metrics.cell_height * 0.5 - p.scroll_top;
                            [(x*scale).round() as i32, (y*scale).round() as i32]
                        }));
                        serde_json::json!({
                            "cells": cells,
                            "visible": p.session.is_visible(),
                            "pinned": p.is_pinned(),
                            "dragging": p.session.is_reordering(),
                            "settled": !p.reorder_mod_held && p.session.reorder.is_none() && p.drag_hover_group.is_none(),
                            "launch_pending": p.jobs.pending.is_some(),
                        })
                    });
                    if let Ok(value) = observation {
                        if let Ok(bytes) = serde_json::to_vec(&value) { let _ = crate::store::atomic(&report, &bytes); }
                    }
                }
                Fixture::Modal => {
                    // Deliberately hold the GPUI App borrow across USER32's
                    // real system-menu loop. GPUI's menu timer polls the
                    // *independent* desktop wake task within this borrow.
                    let _ = main.update(cx, |_, _, _| {
                        crate::startup_trace::mark("fixture-menu-enter");
                        // SAFETY: only the fixture's own live Workbench.
                        unsafe { SendMessageW(raw as _, WM_SYSCOMMAND, SC_KEYMENU as usize, 0x20); }
                        if desk.hotkeys.lock().is_ok_and(|manager| manager.received_for_fixture()) {
                            crate::startup_trace::mark("fixture-wm-hotkey-pending-before-unwind");
                        }
                        crate::startup_trace::mark("fixture-menu-returned");
                    });
                }
            }
        }
    }).detach();
}
