// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 绘制实现（PRD §5.1、§5.4、§8.1–8.3）。
//!
//! 面板布局（对齐 macOS 参考版）：
//! 1. 顶栏一行：组签 + 内嵌搜索胶囊 + `+` / 图钉 / 齿轮；
//! 2. 内容区：图标网格（justified 自适应列）；
//! 3. 排序态浮动提示胶囊；浮层：右键菜单、框选、设置。

use std::{cell::Cell, rc::Rc};

use gpui::{
    Animation, AnimationExt as _, Bounds, Context, ElementInputHandler, ExternalPaths, MouseButton,
    MouseDownEvent, PathPromptOptions, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Size, Window,
    canvas, div, ease_out_quint, img, point, prelude::*, px, size, svg,
};
use rolan_core::l10n::s;
use rolan_core::model::{
    IconSize, NamePosition, ScreenEdge, SettingsTab, ThemeId, tokens, AppearanceMode, LayoutDirection,
};
use rolan_core::reorder::middle_truncate;
use rolan_core::session::PanelMode;
use rolan_core::store::CapacityWarning;

use crate::app::{
    CellStyleFlags, CellView, MenuCommand, OnboardingStep, Overlay, RolanApp, Screen, is_mac_host, keycap_for,
    terminal_label,
};
use crate::editor::{EditorField, GROUP_EMOJIS};
use crate::icons;
use crate::theme::{radius_cell, radius_keycap, radius_panel, space};

/// 顶部条高度（DIP）。
const HEADER_HEIGHT: f32 = 44.0;
const MENU_MARGIN: f32 = 5.0;
const MENU_WIDTH: f32 = 190.0;
const MENU_ROW: f32 = 28.0;

fn note_caption(hwnd: Option<u64>, bounds: Bounds<Pixels>, win: &Window, header: bool) {
    if let Some(hwnd) = hwnd {
        // Scrollable/clipped group tabs only claim their visible pixels.
        let painted = bounds.intersect(&win.content_mask().bounds);
        crate::window::paint_caption(hwnd, painted, win.scale_factor(), header);
    }
}
fn caption_area(hwnd: Option<u64>, header: bool) -> impl IntoElement {
    canvas(|_,_,_|{}, move |bounds,_,win,_|note_caption(hwnd,bounds,win,header))
        .absolute().left_0().top_0().size_full()
}

fn menu_bounds(at:Point<Pixels>, viewport:Size<Pixels>, count:usize)->Bounds<Pixels>{
    let width=f32::from(viewport.width);
    let height=f32::from(viewport.height);
    let w=MENU_WIDTH.min((width-MENU_MARGIN*2.).max(0.));
    let h=(MENU_ROW*count as f32+2.).min((height-MENU_MARGIN*2.).max(0.));
    let x=f32::from(at.x).clamp(MENU_MARGIN,(width-w-MENU_MARGIN).max(MENU_MARGIN));
    let y=f32::from(at.y).clamp(MENU_MARGIN,(height-h-MENU_MARGIN).max(MENU_MARGIN));
    Bounds{origin:point(px(x),px(y)),size:size(px(w),px(h))}
}

/// Captures actual GPUI hit boxes only in the isolated shipping-binary check.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum CheckControl { RemoveRow, Confirm, Cancel, Pin, Search, Add, Settings }
#[doc(hidden)]
#[derive(Clone, Default)]
pub struct PackageControls{
    marks:Rc<Cell<[Option<Bounds<Pixels>>;7]>>,
    stale_blur:Rc<Cell<usize>>,
    gate_press:Rc<Cell<Option<bool>>>,
    gate_click:Rc<Cell<Option<bool>>>,
}
impl PackageControls {
    pub fn take(&self, control:CheckControl)->Option<Bounds<Pixels>> {
        let mut all=self.marks.get();
        let value=all[control as usize].take();
        self.marks.set(all);
        value
    }
    pub fn stale_blur_count(&self)->usize{self.stale_blur.get()}
    pub fn record_stale_blur(&self){self.stale_blur.set(self.stale_blur.get()+1);}
    pub fn take_gate_input(&self)->(Option<bool>,Option<bool>){
        (self.gate_press.take(),self.gate_click.take())
    }
}

#[derive(Clone)]
struct TabDrag(rolan_core::model::Id,String);
impl Render for TabDrag{
    fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement{
        div().px_3().py_1().rounded_full().bg(gpui::rgb(0x1d4ed8)).text_color(gpui::rgb(0xffffff)).child(self.1.clone())
    }
}

/// The launcher's icon tile, independent of window ownership and gestures.
pub fn launcher_tile(
    cell: &CellView,
    theme: crate::theme::UiTheme,
    metrics: rolan_core::reorder::GridMetrics,
    style: CellStyleFlags,
) -> gpui::Div {
    let icon_px = f32::from(theme.icon_dip());
    let name_below = theme.name_position == NamePosition::Below;
    let show_name = theme.name_position != NamePosition::Hidden;
    let text_color = if cell.broken {
        theme.text_disabled()
    } else {
        theme.text_primary()
    };

    let glyph_color = if cell.broken {
        theme.text_disabled()
    } else {
        theme.accent()
    };
    let has_real_icon = cell.icon_file.is_some();
    let glyph: gpui::AnyElement = if let Some(path) = &cell.icon_file {
        img(path.clone())
            .w(px(icon_px))
            .h(px(icon_px))
            .into_any_element()
    } else if cell.favicons.is_empty() {
        svg()
            .path(icons::icon_path(cell.icon))
            .w(px(icon_px * 0.55))
            .h(px(icon_px * 0.55))
            .text_color(glyph_color)
            .into_any_element()
    } else {
        RolanApp::favicon_chain_element(&cell.favicons, icon_px, glyph_color, cell.icon)
    };
    let icon = div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(icon_px))
        .h(px(icon_px))
        .rounded(radius_cell())
        // 有真实图标时不画灰底板
        .when(!has_real_icon, |el| el.bg(theme.cell_bg()))
        .text_color(glyph_color)
        .child(glyph);

    let label_budget = ((metrics.cell_width - 8.0) / 7.0).floor().max(4.0) as usize;
    let display_name = middle_truncate(&cell.name, label_budget);

    let mut label_children: Vec<gpui::AnyElement> = Vec::new();
    if show_name {
        label_children.push(
            div()
                .max_w(px(metrics.cell_width - 8.0))
                .text_size(px(11.5))
                .text_color(text_color)
                .when(name_below, |el| el.text_center())
                .child(display_name)
                .into_any_element(),
        );
        if !name_below {
            label_children.push(
                div()
                    .max_w(px(metrics.cell_width - 8.0))
                    .text_size(px(11.0))
                    .text_color(theme.text_secondary())
                    .child(middle_truncate(&cell.subtitle, label_budget + 4))
                    .into_any_element(),
            );
        }
    }

    let inner = if name_below {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(space(1.0))
            .child(icon)
            .children(label_children)
            .into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .gap(space(2.0))
            .child(icon)
            .child(div().flex().flex_col().children(label_children))
            .into_any_element()
    };

    div()
        .w(px(metrics.cell_width))
        .h(px(metrics.cell_height))
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius_cell())
        .cursor_pointer()
        .opacity(style.opacity())
        .when(style.show_hover_fill(), |el| el.bg(theme.cell_hover()))
        .when(style.show_selection_ring(), |el| {
            el.bg(theme.cell_selected_fill())
                .border_1()
                .border_color(theme.accent())
        })
        .when(style.show_focus_ring(), |el| {
            el.border_2().border_color(theme.accent())
        })
        .when(style.show_dashed_reorder(), |el| {
            el.border_1().border_dashed().border_color(theme.separator())
        })
        .when(style.dragging, |el| el.shadow_md())
        .child(inner)
        // 断链角标右下角
        .when(cell.broken, |el| {
            el.child(
                div()
                    .absolute()
                    .right(px(4.0))
                    .bottom(px(4.0))
                    .child(
                        svg()
                            .path(icons::icon_path("broken-link"))
                            .w(px(12.0))
                            .h(px(12.0))
                            .text_color(theme.danger()),
                    ),
            )
        })
        // 单项热键键帽（右下角；与断链不叠时优先热键）
        .when_some(cell.hotkey_label.clone(), |el, keys| {
            el.child(
                div()
                    .absolute()
                    .right(px(3.0))
                    .bottom(px(3.0))
                    .px(px(3.0))
                    .rounded(radius_keycap())
                    .bg(theme.cell_hover())
                    .text_size(px(9.0))
                    .text_color(theme.text_secondary())
                    .child(keys),
            )
        })
}

impl Render for RolanApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.arm_toast_expiry(cx);
        self.save_if_changed(false);
        self.store.drain_events();
        let theme=self.theme;
        if self.screen != Screen::Panel || self.restricted() || self.jobs.pending.is_some()
            || self.context_menu.is_some() || self.overlay.is_some() || self.is_peeking()
        {
            if let Some(hwnd) = self.native_window { crate::window::clear_caption(hwnd); }
        }
        if self.restricted() || self.jobs.pending.is_some() {
            return self.gate(cx).into_any_element();
        }
        let body = match &self.screen {
            Screen::Panel => self.render_panel(cx).into_any_element(),
            Screen::Settings => self.render_settings(cx).into_any_element(),
            Screen::Onboarding(step) => self.render_onboarding(*step, cx).into_any_element(),
            Screen::ItemEditor => self.render_item_editor(cx).into_any_element(),
            Screen::AppImport => self.render_app_import(cx).into_any_element(),
        };

        let animate = self.animations_enabled() && self.session.is_visible();
        let epoch = self.summon_epoch;
        let overlay = self.render_overlay(cx);

        div()
            .key_context(if self.screen==Screen::Panel && self.overlay.is_none() {crate::actions::CONTEXT_PANEL}else{"RolanForm"})
            .track_focus(self.focus_handle_ref())
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.panel_bg())
            .rounded(radius_panel())
            .border_1()
            .border_color(theme.panel_border())
            .text_color(theme.text_primary())
            .text_size(px(13.0))
            .overflow_hidden()
            .capture_key_down(cx.listener(Self::capture_item_key))
            .on_key_down(cx.listener(|this, event:&gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key=="tab" && this.screen==Screen::ItemEditor && !this.edit_fields.is_empty(){
                    let n=this.edit_fields.len();
                    let index=this.edit_fields.iter().position(|(_,f)|f.read(cx).focused(window)).unwrap_or(n-1);
                    let next=if event.keystroke.modifiers.shift{(index+n-1)%n}else{(index+1)%n};
                    this.edit_fields[next].1.update(cx,|f,cx|f.focus(window,cx));
                    cx.stop_propagation();return;
                }
                this.on_key_down(event,cx);
            }))
            .on_modifiers_changed(cx.listener(|this, event, _window, cx| {
                this.on_modifiers_changed(event, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::actions::HidePanel, _window, cx| {
                if this.session.input().is_composing() && this.screen==Screen::Panel{return;}
                if this.recording_item {
                    this.end_item_capture();
                    this.focus_panel(_window,cx);
                }else if this.overlay.take().is_some() || this.context_menu.take().is_some() {
                    // 先关浮层
                } else if matches!(
                    this.screen,
                    Screen::Settings | Screen::ItemEditor | Screen::AppImport
                ) {
                    this.edit_fields.clear();this.filter_field=None;
                    this.end_item_capture();
                    this.item_editor = None;
                    this.app_import = None;
                    this.screen = Screen::Panel;
                    this.focus_panel(_window,cx);
                } else if this.session.mode() == PanelMode::Search {
                    this.session.clear_query();
                    this.search_gesture.reset();
                } else {
                    this.hide_panel();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::RenameSelection, _window, cx| {
                this.rename_selection();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::Activate, _window, cx| {
                if !this.session.input().is_composing(){this.activate_current();}
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::Backspace, window, cx| {
                this.backspace();
                window.notify_text_input_changed(this.focus_handle_ref());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::ClearSearch, _window, cx| {
                this.session.clear_query();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::MoveDown, _window, cx| {
                let count = this.cell_count();
                this.session.move_cursor(1, count);this.reveal_cursor();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::MoveUp, _window, cx| {
                let count = this.cell_count();
                this.session.move_cursor(-1, count);this.reveal_cursor();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::MoveRight, window, cx| {
                this.move_horizontally(1);
                window.notify_text_selection_changed(this.focus_handle_ref());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::MoveLeft, window, cx| {
                this.move_horizontally(-1);
                window.notify_text_selection_changed(this.focus_handle_ref());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::NextGroup, _window, cx| {
                this.store.select_relative_group(1);this.session.clear_selection();
                this.scroll_top = 0.0;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::PreviousGroup, _window, cx| {
                this.store.select_relative_group(-1);this.session.clear_selection();
                this.scroll_top = 0.0;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::NewGroup, _window, cx| {
                if this.store.settings().general.layout_locked{return;}
                let name = format!("分组 {}", this.store.groups().len() + 1);
                this.store.add_group(name);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::OpenSettings, _window, cx| {
                this.screen = Screen::Settings;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::SelectAll, window, cx| {
                if this.screen == Screen::Panel && this.session.mode() == PanelMode::Search {
                    if !this.session.input().is_composing() {
                        this.search_gesture.reset();
                        this.session.input_mut().select_all();
                        window.notify_text_selection_changed(this.focus_handle_ref());
                    }
                } else {
                    let count = this.cell_count();
                    this.session.select_all(count);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::DeleteSelection, window, cx| {
                if this.screen == Screen::Panel && this.session.mode() == PanelMode::Search {
                    if !this.session.input().is_composing() {
                        this.search_gesture.reset();
                        if this.session.input_mut().delete_forward() {
                            this.refresh_search();
                            window.notify_text_input_changed(this.focus_handle_ref());
                        }
                    }
                } else { this.delete_selection(); }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::CopyPath, _window, cx| {
                this.copy_selection_path();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::Paste, _window, cx| {
                // PRD §5.2.2d：粘贴 URL 自动识别为网址项目
                this.paste_from_clipboard();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::actions::Direct1, _w, cx| this.direct(0, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::Direct2, _w, cx| this.direct(1, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::Direct3, _w, cx| this.direct(2, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::Direct4, _w, cx| this.direct(3, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::Direct5, _w, cx| this.direct(4, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::Direct6, _w, cx| this.direct(5, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::Direct7, _w, cx| this.direct(6, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::Direct8, _w, cx| this.direct(7, cx)))
            .on_action(cx.listener(|this, _: &crate::actions::Direct9, _w, cx| this.direct(8, cx)))
            .relative()
            .child(if animate {
                // PRD §5.3.6：淡入 + 轻微上移，≤160ms，遵循系统动画开关
                div()
                    .size_full()
                    .child(body)
                    .with_animation(
                        ("panel-summon", epoch),
                        Animation::new(std::time::Duration::from_millis(tokens::ANIM_SUMMON_MS))
                            .with_easing(ease_out_quint()),
                        |el, delta| {
                            el.opacity(delta)
                                .relative()
                                .top(px((1.0 - delta) * SUMMON_RISE))
                        },
                    )
                    .into_any_element()
            } else {
                body
            })
            .children(self.render_toast(cx))
            .children(self.render_context_menu(window,cx))
            .children(overlay).into_any_element()
    }
}

/// 呼出动效的上移距离（DIP，PRD §5.3.6 "轻微上移"）。
const SUMMON_RISE: f32 = 8.0;

impl RolanApp {
    /// Ctrl+1–9 直达（PRD §5.4.2）。
    fn direct(&mut self, index: usize, cx: &mut Context<Self>) {
        self.activate_index(index);
        cx.notify();
    }

    /// Delete：删除选中项目（支持批量，PRD §5.1.3c）。
    pub fn delete_selection(&mut self) {
        let ids: Vec<rolan_core::model::Id> = self
            .session
            .selection()
            .iter()
            .filter_map(|i| self.panel_id_at(*i))
            .collect();
        if ids.is_empty() {return;}
        if !self.store.settings().general.layout_locked {
            self.jobs.pending=Some(crate::jobs::Pending::Remove(ids));
        }
    }

    /// Ctrl+C：复制选中项的路径。
    pub fn copy_selection_path(&mut self) {
        let Some(index) = self.session.selection().first().copied() else {
            return;
        };
        let Some(id)=self.panel_id_at(index) else{return;};
        let Some(item) = self.store.database().find_item(&id).cloned() else {
            return;
        };
        match self.services.launcher.copy_to_clipboard(&item.target) {
            Ok(()) => self.info("路径已复制".to_string()),
            Err(err) => self.warn(format!("复制路径失败：{err}")),
        }
    }

    // ---------------- 面板 ----------------

    fn render_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.session.mode() == PanelMode::Locked;
        let show_reorder_hint = self.session.mode() == PanelMode::Reorder;

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_header(cx))
            .child(if locked {
                self.render_locked().into_any_element()
            } else {
                self.render_drop_zone(cx).into_any_element()
            })
            .when(show_reorder_hint, |el| {
                el.child(self.render_reorder_hint_capsule())
            })

    }

    /// 顶部条一行：组签 + 搜索胶囊 + + / 图钉 / 齿轮。
    fn render_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let selected = self.store.selected_group_id();
        if self.last_tab!=selected{
            if let Some(index)=selected.as_ref().and_then(|id|self.store.database().group_index(id)){
                self.tab_strip.scroll_to_item(index);
            }
            self.last_tab=selected.clone();
        }
        let unlocked=!self.store.settings().general.layout_locked;
        let pinned = self.is_pinned();
        let caption = self.native_window.filter(|_| self.overlay.is_none() &&
            self.context_menu.is_none() && !self.is_peeking());
        let drag_hover = self.drag_hover_group.clone();
        let groups: Vec<(rolan_core::model::Id, String)> = self
            .store
            .groups()
            .iter()
            .map(|g| (g.id.clone(), g.tab_label()))
            .collect();
        let tab_slot = self.tab_bounds_slot();
        // 每帧清空后由各 tab canvas 回填
        tab_slot.borrow_mut().clear();

        div()
            .relative()
            .flex()
            .items_center()
            .gap(space(2.0))
            .px(px(tokens::PANEL_PADDING))
            .h(px(HEADER_HEIGHT))
            .border_b_1()
            .border_color(theme.separator())
            .id("rolan-header")
            // Paint the header first, then subtract the actual interactive
            // children. The decorative grip and all whitespace act like a caption.
            .child(caption_area(caption, true))
            .child(div().flex_none().px_1().h_full().flex().items_center().text_color(theme.text_secondary())
                .child("⠿"))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                let delta = wheel_delta_y(event);
                if this.scroll_tabs(delta) {
                    this.scroll_top = 0.0;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space(1.0))
                    .id("tab-strip").flex_1().min_w_0().overflow_x_scroll().track_scroll(&self.tab_strip)
                    .children(groups.into_iter().enumerate().map(|(index, (id, label))| {
                        let active = selected.as_ref() == Some(&id);
                        let drop_target = drag_hover.as_ref() == Some(&id);
                        let tab_id = id.clone();
                        let tab_id_right = id.clone();
                        let tab_id_bounds = id.clone();
                        let drop_id=id.clone();
                        let payload=TabDrag(id.clone(),label.clone());
                        let bounds_slot = Rc::clone(&tab_slot);
                        div()
                            .id(("group-tab", index))
                            .flex_none()
                            .when(unlocked,|tab|tab
                                .on_drag(payload,|payload,_,_,cx|cx.new(|_|(*payload).clone()))
                                .drag_over::<TabDrag>(move|s,_,_,_|s.bg(theme.cell_selected_fill()).border_1().border_color(theme.accent()))
                                .on_drop(cx.listener(move|this,drag:&TabDrag,_,cx|{
                                    if this.restricted()||this.store.settings().general.layout_locked{return;}
                                    let db=this.store.database();
                                    let (Some(from),Some(to))=(db.group_index(&drag.0),db.group_index(&drop_id))else{return;};
                                    if this.store.move_group(from,to){this.last_tab=None;cx.notify();}
                                })))
                            .relative()
                            .flex()
                            .items_center()
                            .px(space(2.5))
                            .py(space(1.0))
                            .rounded(px(999.0))
                            .cursor_pointer()
                            .when(active, |el| {
                                el.bg(theme.tab_active_bg())
                                    .text_color(theme.tab_active_text())
                            })
                            .when(!active && !drop_target, |el| {
                                el.text_color(theme.tab_inactive_text())
                            })
                            .when(drop_target, |el| {
                                el.bg(theme.cell_selected_fill())
                                    .border_1()
                                    .border_color(theme.accent())
                            })
                            .hover(|el| el.bg(theme.cell_hover()))
                            .child(label)
                            .child(
                                canvas(
                                    move |bounds, _window, _cx| {
                                        bounds_slot
                                            .borrow_mut()
                                            .push((tab_id_bounds.clone(), bounds));
                                    },
                                    move |bounds, _, win, _| note_caption(caption,bounds,win,false),
                                )
                                .absolute()
                                .size_full(),
                            )
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                this.select_group(&tab_id);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _e, _w, cx| {
                                    if this.store.settings().general.layout_locked{return;}
                                    this.overlay = Some(Overlay::EmojiPicker {
                                        group_id: tab_id_right.clone(),
                                    });
                                    cx.notify();
                                }),
                            )
                    })),
            )
            .child(self.render_search_capsule(caption, cx))
            .child(self.header_button(
                "plus", caption, CheckControl::Add,
                cx.listener(|this, _e, window: &mut Window, cx| {
                    this.pick_paths(window, cx);
                }),
            ))
            .child({
                let pin_icon = if pinned { "pin-fill" } else { "pin" };
                let pin_color = if pinned {
                    theme.accent()
                } else {
                    theme.text_secondary()
                };
                div()
                    .id("header-button-pin")
                    .relative()
                    .when(pinned,|e|e.bg(theme.cell_selected_fill()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(radius_keycap())
                    .cursor_pointer()
                    .hover(|el| el.bg(theme.cell_hover()))
                    .child(
                        svg()
                            .path(icons::icon_path(pin_icon))
                            .w(px(14.0))
                            .h(px(14.0))
                            .text_color(pin_color),
                    )
                    .child(caption_area(caption, false))
                    .children(self.measure(CheckControl::Pin))
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.toggle_pin();
                        cx.notify();
                    }))
            })
            .child(self.header_button(
                "gear", caption, CheckControl::Settings,
                cx.listener(|this, _e, _w, cx| {
                    this.screen = Screen::Settings;
                    this.settings_tab = SettingsTab::General;
                    cx.notify();
                }),
            ))
    }

    fn header_button(
        &self,
        icon: &'static str,
        caption: Option<u64>,
        check: CheckControl,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let theme = self.theme;
        div()
            .id(SharedString::from(format!("header-button-{icon}")))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(radius_keycap())
            .cursor_pointer()
            .text_color(theme.text_secondary())
            .hover(|el| el.bg(theme.cell_hover()).text_color(theme.text_primary()))
            .child(
                svg()
                    .path(icons::icon_path(icon))
                    .w(px(16.0))
                    .h(px(16.0))
                    .text_color(theme.text_secondary()),
            )
            .child(caption_area(caption, false))
            .children(self.measure(check))
            .on_click(on_click)
    }

    /// 顶栏内嵌搜索胶囊（min 110 / ideal 190 / max 240）。
    ///
    /// `ElementInputHandler` canvas 必须在胶囊内，中文输入法才能正常组字。
    fn render_search_capsule(&mut self, caption: Option<u64>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let is_command = matches!(self.session.query_mode(), rolan_core::search::QueryMode::Command(_));
        let entity = cx.entity();
        let model = entity.clone();
        let focus = self.focus_handle_ref().clone();
        let previous = self.search_line.clone();
        let painted = previous.clone();

        div().id("rolan-search-capsule").relative()
            .child(caption_area(caption, false)).children(self.measure(CheckControl::Search))
            .flex().items_center().gap(space(1.0)).px(px(8.0)).py(px(5.0))
            .w(px(190.0)).min_w(px(110.0)).max_w(px(240.0)).rounded(px(999.0))
            .bg(theme.search_bg()).border_1()
            .border_color(if is_command { theme.accent() } else { theme.separator() })
            .text_size(px(12.5)).cursor(gpui::CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, win, cx| {
                this.focus_panel(win, cx);
                if !this.session.input().is_composing() {
                    if let Some(index) = this.search_pointer_index(e.position) {
                        this.search_gesture.press(this.session.input_mut(), index, e.modifiers.shift, e.click_count);
                        win.notify_text_selection_changed(this.focus_handle_ref());
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.search_gesture.release()))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.search_gesture.release()))
            .child(svg().path(icons::icon_path(if is_command { "terminal" } else { "search" }))
                .w(px(12.)).h(px(12.)).flex_none().text_color(theme.text_secondary()))
            .child(
                canvas(move |bounds, win, cx| {
                    let p = model.read(cx);
                    let input = p.session.input();
                    crate::textline::Line::shape(bounds, input, s::search_placeholder(),
                        theme.text_disabled(), p.search_gesture.cursor(input), &previous, px(16.), win)
                }, move |bounds, line, win, cx| {
                    let p = entity.read(cx);
                    let input = p.session.input();
                    let selecting = p.search_gesture.pressed() && focus.is_focused(win);
                    let cursor = (!input.is_empty() && input.selection().is_empty() && focus.is_focused(win))
                        .then(|| p.search_gesture.cursor(input));
                    line.draw(input.selection(), input.marked(), cursor, theme.cell_hover(), theme.accent(), win, cx);
                    win.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                    *painted.borrow_mut() = Some(line);
                    if selecting {
                        let weak = entity.downgrade();
                        win.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, win, app| {
                            if phase != gpui::DispatchPhase::Capture { return; }
                            let _ = weak.update(app, |p, cx| {
                                if !p.focus_handle_ref().is_focused(win) || e.pressed_button != Some(MouseButton::Left) {
                                    p.search_gesture.release();
                                    return;
                                }
                                if let Some(index) = p.search_pointer_index(e.position) {
                                    if p.search_gesture.drag(p.session.input_mut(), index) {
                                        win.notify_text_selection_changed(p.focus_handle_ref());
                                        cx.notify();
                                    }
                                }
                            });
                        });
                    }
                }).flex_1().min_w_0().h(px(18.))
            )
    }

    /// 排序态底部居中浮动提示胶囊。
    fn render_reorder_hint_capsule(&self) -> impl IntoElement {
        let theme = self.theme;
        div()
            .absolute()
            .bottom(px(12.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .px(space(3.0))
                    .py(space(1.5))
                    .rounded(px(999.0))
                    .bg(theme.cell_hover())
                    .border_1()
                    .border_color(theme.separator())
                    .text_size(px(11.5))
                    .text_color(theme.text_secondary())
                    .shadow_md()
                    .child(s::reorder_hint(is_mac_host())),
            )
    }

    /// One stable, measured hitbox for both the empty and populated views.
    /// The grid and empty-state button may be replaced during an Explorer drag;
    /// the receiving surface is not keyed by item count or search mode.
    fn render_drop_zone(&mut self,cx:&mut Context<Self>)->impl IntoElement{
        let theme=self.theme;
        let slot=self.grid_bounds_slot();
        let entity=cx.entity();
        div().id("rolan-file-drop-zone").relative().w_full().flex_1().min_h_0().flex().flex_col().overflow_hidden()
            .on_drag_move::<ExternalPaths>(|drag,win,app|{
                // Fixed GPUI converts OLE FileDrop to a pointer move *after*
                // recording input modality. The on_drop hitbox consequently
                // stays suppressed after keyboard use. The typed Capture
                // listener runs regardless of hover: replay this same move
                // inside its own GPUI window only when a real file drag enters.
                // No Windows input injection or unrelated keyboard handling.
                if win.last_input_was_keyboard() && drag.bounds.contains(&drag.event.position) {
                    win.dispatch_event(gpui::PlatformInput::MouseMove(drag.event.clone()),app);
                }
            })
            .on_drop(cx.listener(|this,paths:&ExternalPaths,_,cx|{
                this.drop_paths(paths.paths());
                cx.notify();
            }))
            .drag_over::<ExternalPaths>(move|el,_,_,_|el.bg(theme.marquee_fill()))
            .child(self.render_content(cx))
            .child(canvas(
                move|bounds,_,cx|{
                    slot.set(Some(bounds));
                    let w=f32::from(bounds.size.width);
                    let h=f32::from(bounds.size.height);
                    entity.update(cx,|p,cx|{
                        p.set_grid_viewport_h(h);
                        if p.update_columns(w){cx.notify();}
                    });
                },
                |_,_,_,_|{},
            ).absolute().size_full())
    }

    /// 内容区：空态 / 网格 / 搜索结果（PRD §8.2）。
    fn render_content(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let count=self.cell_count();
        let metrics = self.grid_metrics();
        let step=metrics.cell_height+metrics.gap_y;
        let viewport=self.grid_viewport_h.max(1.);
        let start=((self.scroll_top/step) as usize).saturating_sub(1).saturating_mul(metrics.columns).min(count);
        let end=(((self.scroll_top+viewport)/step) as usize+2).saturating_mul(metrics.columns).min(count);
        let cells=self.cells_range(start..end);
        let mode = self.session.mode();
        let scroll_top = self.scroll_top;

        if count==0 {
            return div()
                .id("rolan-empty")
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(space(3.0))
                .text_color(theme.text_disabled())
                .child(
                    svg()
                        .path(icons::icon_path("plus"))
                        .w(px(32.0))
                        .h(px(32.0))
                        .text_color(theme.text_disabled()),
                )
                .child(if mode == PanelMode::Search {
                    "没有匹配的项目".to_string()
                } else {
                    "按住 Ctrl 保持面板，拖入应用、文件或快捷方式".to_string()
                })
                .child(
                    div()
                        .id("import-installed")
                        .px(space(3.0))
                        .py(space(1.5))
                        .rounded(radius_cell())
                        .bg(theme.accent())
                        .text_color(theme.tab_active_text())
                        .cursor_pointer()
                        .child(s::import_installed())
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.open_app_import();
                            cx.notify();
                        })),
                )
                .into_any_element();
        }

        // 拖拽排序时每格的视觉槽位（跟手 + 让位 + 占位符）
        let (slots, placeholder_slot, drag_offset, dragged) = match self.session.reorder.as_ref() {
            Some(session) if session.started => (
                rolan_core::reorder::GridMetrics::displaced_slots(
                    count,
                    session.from,
                    session.to,
                ),
                Some(rolan_core::reorder::GridMetrics::placeholder_slot(
                    count,
                    session.from,
                    session.to,
                )),
                session.drag_offset(),
                Some(session.from),
            ),
            _ => (Vec::new(), None, (0.0, 0.0), None),
        };

        let marquee = self.session.marquee_rect();
        div()
            .id("rolan-grid")
            .relative()
            .flex_1()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    this.on_grid_mouse_down(event, cx)
                }),
            )
            .on_mouse_move(cx.listener(|this, event, _window, cx| {
                this.on_grid_mouse_move(event, cx)
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event, _window, cx| this.on_grid_mouse_up(event, true, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event, _window, cx| this.on_grid_mouse_up(event, false, cx)),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _window, cx| {
                let delta = wheel_delta_y(event) * 40.0;
                let vh = this.grid_viewport_h;
                if this.scroll_grid(delta, vh) {
                    cx.notify();
                }
            }))
            .children(placeholder_slot.map(|slot| {
                let (x, y) = metrics.cell_origin(slot);
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y - scroll_top))
                    .w(px(metrics.cell_width))
                    .h(px(metrics.cell_height))
                    .rounded(radius_cell())
                    .bg(theme.reorder_placeholder_fill())
                    .border_1()
                    .border_dashed()
                    .border_color(theme.accent())
            }))
            .children(cells.iter().enumerate().map(|(local, cell)| {
                let index=start+local;
                let slot = slots.get(index).copied().unwrap_or(index);
                let (mut x, mut y) = metrics.cell_origin(slot);
                let is_dragged = dragged == Some(index);
                if is_dragged {
                    x += drag_offset.0;
                    y += drag_offset.1;
                }
                self.render_cell(index, cell, metrics, (x, y - scroll_top), is_dragged, cx)
            }))
            .children(marquee.map(|(x, y, w, h)| {
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y - scroll_top))
                    .w(px(w))
                    .h(px(h))
                    .bg(theme.marquee_fill())
                    .border_1()
                    .border_color(theme.marquee_border())
                    .rounded(px(4.0))
            }))
            .into_any_element()
    }

    /// 单个图标格（PRD §5.1.4：图标 3 档 + 名称位置 3 选）。
    fn render_cell(
        &self,
        index: usize,
        cell: &CellView,
        metrics: rolan_core::reorder::GridMetrics,
        (x, y): (f32,f32),
        is_dragged: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let selected = self.session.is_selected(index);
        let hovered = self.session.hovered() == Some(index);
        let focused = self.session.mode() == PanelMode::Search && self.session.cursor() == index;
        let reorder_mode = self.session.mode() == PanelMode::Reorder;
        let style = CellStyleFlags {
            hovered,
            selected,
            focused,
            broken: cell.broken,
            reorder_mode,
            dragging: is_dragged,
        };
        launcher_tile(cell, theme, metrics, style)
            .id(("cell", index))
            .absolute()
            .left(px(x))
            .top(px(y))
            // 搜索态的 Ctrl+N 键帽提示
            .when_some(
                (self.session.mode() == PanelMode::Search)
                    .then(|| keycap_for(index))
                    .flatten(),
                |el, keys| {
                    el.child(
                        div()
                            .absolute()
                            .left(px(4.0))
                            .top(px(4.0))
                            .px(px(4.0))
                            .rounded(radius_keycap())
                            .bg(theme.cell_hover())
                            .text_size(px(9.0))
                            .text_color(theme.text_secondary())
                            .child(keys),
                    )
                },
            )
            .when(cell.from_installed, |el| {
                el.child(
                    div()
                        .absolute()
                        .right(px(4.0))
                        .bottom(px(4.0))
                        .text_size(px(9.0))
                        .text_color(theme.text_secondary())
                        .child("未添加"),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    this.on_cell_mouse_down(index, event, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    this.on_cell_mouse_down(index, event, cx)
                }),
            )
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.on_cell_click(index, cx)
            }))
    }

    /// 锁定态：不渲染任何项目名称与图标（PRD §5.7.4）。
    fn render_locked(&self) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(space(3.0))
            .child(
                svg()
                    .path(icons::icon_path("lock"))
                    .w(px(36.0))
                    .h(px(36.0))
                    .text_color(theme.text_secondary()),
            )
            .child(div().text_color(theme.text_secondary()).child(s::locked_hint()))
    }

    fn measure(&self, control:CheckControl)->Option<gpui::AnyElement>{
        let probe=self.package_controls.clone()?;
        Some(canvas(move|bounds,_,_|{
            let mut all=probe.marks.get();
            all[control as usize]=Some(bounds);
            probe.marks.set(all);
        },|_,_,_,_|{}).absolute().size_full().into_any_element())
    }

    /// An isolated menu surface: a press IN the menu stays there through
    /// mouse-up, and a press OUT dismisses it without selecting/launching an
    /// underlying grid cell. Rows near a window edge remain reachable.
    fn render_context_menu(&self, window:&Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let menu = self.context_menu.as_ref()?;
        let theme = self.theme;
        let commands = self.context_menu_items();
        if commands.is_empty(){return None;}
        let bounds=menu_bounds(menu.position,window.viewport_size(),commands.len());
        Some(
            div().id("rolan-item-menu").absolute().left(bounds.origin.x).top(bounds.origin.y)
                .w(bounds.size.width).h(bounds.size.height).flex().flex_col().overflow_y_scroll().occlude()
                .rounded(radius_cell()).bg(theme.search_bg()).border_1().border_color(theme.separator()).shadow_lg()
                .on_mouse_down_out(cx.listener(|this,_,_,cx|{
                    this.close_context_menu();
                    cx.stop_propagation();
                    cx.notify();
                }))
                .children(commands.into_iter().enumerate().map(|(index, command)| {
                    div().id(("menu",index)).relative().h(px(MENU_ROW)).flex_none().flex().items_center()
                        .px(space(3.0)).cursor_pointer()
                        .text_color(if command.is_destructive(){theme.danger()}else{theme.text_primary()})
                        .hover(|el|el.bg(theme.cell_hover()))
                        .child(command.label())
                        .children(if command==MenuCommand::Delete{self.measure(CheckControl::RemoveRow)}else{None})
                        .on_click(cx.listener(move|this,_,_,cx|{
                            this.run_menu_command(command);
                            cx.notify();
                        }))
                }))
        )
    }

    fn render_toast(&self,cx:&mut Context<Self>) -> Option<impl IntoElement> {
        let toast = self.toast.as_ref()?;
        let theme = self.theme;
        Some(
            div()
                .absolute()
                .bottom(px(16.0))
                .left(space(3.0))
                .right(space(3.0))
                .px(space(3.0))
                .py(space(1.5))
                .rounded(radius_cell())
                .bg(if toast.is_error {
                    theme.danger()
                } else {
                    theme.accent()
                })
                .text_color(theme.tab_active_text())
                .flex().items_center().justify_between().gap_3()
                .child(toast.text.clone())
                .when(toast.is_error,|toast|toast.child(div().id("dismiss-rolan-warning")
                    .px_2().rounded(radius_cell()).cursor_pointer().child("关闭")
                    .on_click(cx.listener(|this,_,_,cx|{this.dismiss_toast();cx.notify();})))),
        )
    }

    // ---------------- 首次引导 ----------------

    /// 首次引导 3 页（PRD §5.11.1）。
    fn render_onboarding(
        &mut self,
        step: OnboardingStep,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let settings = self.store.settings().clone();
        let data_dir=self.store.paths().map(|p|p.root.to_string_lossy().into_owned()).unwrap_or_default();

        let detail: gpui::AnyElement = match step {
            OnboardingStep::Summon => div()
                .flex()
                .flex_col()
                .gap(space(2.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space(2.0))
                        .child(div().text_color(theme.text_secondary()).child("显示／隐藏热键"))
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(radius_keycap())
                                .bg(theme.cell_hover())
                                .child(self.jobs.bound_summon.clone().unwrap_or_else(||"未注册 · 可改用 Ctrl+Alt+Space".into())),
                        ),
                )
                .child(self.action_row("设置显示／隐藏热键",cx.listener(|this,_,_,cx|this.choose_launcher_hotkey(cx))))
                .child(self.toggle_row(
                    "同时启用贴边吸附（可稍后在设置里改）",
                    settings.summon.edge_dock.enabled,
                    true,
                    None,
                    cx.listener(|this, _e, _w, cx| {
                        this.update_settings(|s| {
                            s.summon.edge_dock.enabled = !s.summon.edge_dock.enabled;
                            if s.summon.edge_dock.enabled && s.summon.edge_dock.docked_edge.is_none()
                            {
                                s.summon.edge_dock.docked_edge = Some(ScreenEdge::Right);
                            }
                        });
                        cx.notify();
                    }),
                ))
                .into_any_element(),
            OnboardingStep::Import => div()
                .flex()
                .flex_col()
                .gap(space(2.0))
                .child(self.toggle_row(
                    "同时搜索已安装应用",
                    settings.search.search_installed_apps,
                    true,
                    None,
                    cx.listener(|this, _e, _w, cx| {
                        this.update_settings(|s| {
                            s.search.search_installed_apps = !s.search.search_installed_apps
                        });
                        cx.notify();
                    }),
                ))
                .child(self.action_row(
                    "勾选导入已安装应用…",
                    cx.listener(|this, _e, _w, cx| {
                        this.open_app_import();
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .px(space(2.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary())
                        .child(format!("已扫描 {} 个应用", self.installed_apps.len())),
                )
                .into_any_element(),
            OnboardingStep::Done => div()
                .flex()
                .flex_col()
                .gap(space(1.0))
                .child(self.info_row("数据目录", &data_dir))
                .child(self.info_row(
                    "托盘",
                    "左键呼出 / 隐藏，右键可打开设置、数据目录与退出",
                ))
                .child(self.info_row("提示", "面板前台直接键入搜索。命令模式需单独开启并逐次确认"))
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .p(space(5.0))
            .child(
                // 步骤指示
                div()
                    .flex()
                    .items_center()
                    .gap(space(1.5))
                    .children(OnboardingStep::ALL.iter().map(|s| {
                        let active = *s == step;
                        let passed = s.number() < step.number();
                        div()
                            .w(px(if active { 22.0 } else { 8.0 }))
                            .h(px(8.0))
                            .rounded(px(999.0))
                            .bg(if active || passed {
                                theme.accent()
                            } else {
                                theme.separator()
                            })
                    }))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_secondary())
                            .child(format!("第 {} / {} 步", step.number(), OnboardingStep::ALL.len())),
                    ),
            )
            .child(
                div()
                    .text_size(px(18.0))
                    .text_color(theme.text_primary())
                    .child(step.title()),
            )
            .child(
                div()
                    .text_color(theme.text_secondary())
                    .child(step.hint()),
            )
            .child(detail)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .child(
                        div()
                            .id("onboarding-skip")
                            .px(space(2.0))
                            .py(space(1.5))
                            .rounded(radius_keycap())
                            .cursor_pointer()
                            .text_color(theme.text_secondary())
                            .hover(|el| el.bg(theme.cell_hover()))
                            .child("跳过")
                            .on_click(cx.listener(|this, _e, _w, cx| {
                                this.skip_onboarding();
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .when(step.previous().is_some(), |el| {
                        el.child(
                            div()
                                .id("onboarding-back")
                                .px(space(3.0))
                                .py(space(1.5))
                                .rounded(radius_cell())
                                .cursor_pointer()
                                .bg(theme.cell_hover())
                                .child("上一步")
                                .on_click(cx.listener(|this, _e, _w, cx| {
                                    this.onboarding_back();
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div()
                            .id("onboarding-next")
                            .px(space(3.0))
                            .py(space(1.5))
                            .rounded(radius_cell())
                            .cursor_pointer()
                            .bg(theme.accent())
                            .text_color(theme.tab_active_text())
                            .child(if step.next().is_some() {
                                "下一步"
                            } else {
                                "开始使用"
                            })
                            .on_click(cx.listener(|this, _e, _w, cx| {
                                this.onboarding_next();
                                cx.notify();
                            })),
                    ),
            )
    }

    // ---------------- 设置 ----------------

    /// 设置页：6 分类标签 + 可滚动卡片。
    fn render_settings(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let tab = self.settings_tab;

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .px(space(3.0))
                    .h(px(HEADER_HEIGHT))
                    .border_b_1()
                    .border_color(theme.separator())
                    .child(
                        div()
                            .id("settings-back")
                            .px(space(2.0))
                            .py(space(1.0))
                            .rounded(radius_keycap())
                            .cursor_pointer()
                            .text_color(theme.text_secondary())
                            .hover(|el| el.bg(theme.cell_hover()))
                            .child("← 返回")
                            .on_click(cx.listener(|this, _event, _window, cx| {
                                this.screen = Screen::Panel;
                                cx.notify();
                            })),
                    )
                    .child(div().child(s::settings()))
                    .child(div().flex_1()),
            )
            .child(self.render_settings_tabs(cx))
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(space(2.5))
                    .p(space(3.0))
                    .overflow_y_scroll()
                    .children(self.render_settings_body(tab, cx)),
            )
    }

    fn render_settings_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let current = self.settings_tab;
        div()
            .flex()
            .items_center()
            .gap(space(1.0))
            .px(space(3.0))
            .py(space(1.5))
            .border_b_1()
            .border_color(theme.separator())
            .children(SettingsTab::ALL.into_iter().map(|tab| {
                let active = tab == current;
                div()
                    .id(SharedString::from(format!("settings-tab-{}", tab.icon_name())))
                    .flex()
                    .items_center()
                    .gap(space(1.0))
                    .px(space(2.0))
                    .py(space(1.0))
                    .rounded(px(999.0))
                    .cursor_pointer()
                    .when(active, |el| {
                        el.bg(theme.tab_active_bg()).text_color(theme.tab_active_text())
                    })
                    .when(!active, |el| el.text_color(theme.tab_inactive_text()))
                    .hover(|el| el.bg(theme.cell_hover()))
                    .child(
                        svg()
                            .path(icons::icon_path(tab.icon_name()))
                            .w(px(12.0))
                            .h(px(12.0)),
                    )
                    .child(div().text_size(px(12.0)).child(tab.title()))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.settings_tab = tab;
                        this.settings_dropdown = None;
                        cx.notify();
                    }))
            }))
    }

    fn render_settings_body(
        &mut self,
        tab: SettingsTab,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let settings = self.store.settings().clone();
        let caps = &self.services.capabilities;
        match tab {
            SettingsTab::General => vec![
                self.settings_card(
                    "启动与安全",
                    vec![
                        self.info_row("登录时启动","请在工作台 → 设置中按模块配置").into_any_element(),
                        self.toggle_row("锁定布局",settings.general.layout_locked,true,None,
                            cx.listener(|this,_,_,cx|{this.update_settings(|s|s.general.layout_locked=!s.general.layout_locked);cx.notify();})).into_any_element(),
                        self.toggle_row(
                            "隐藏时锁定（Windows Hello / PIN）",
                            settings.general.lock_when_hidden,
                            caps.supports_user_verification,
                            Some("当前平台不支持 Windows Hello / PIN"),
                            cx.listener(|this, _e, _w, cx| {
                                if !this.services.capabilities.supports_user_verification {
                                    return;
                                }
                                this.update_settings(|s| {
                                    s.general.lock_when_hidden = !s.general.lock_when_hidden
                                });
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.toggle_row(
                            "防截屏",
                            settings.general.exclude_from_capture,
                            true,
                            None,
                            cx.listener(|this, _e, _w, cx| {
                                this.update_settings(|s| {
                                    s.general.exclude_from_capture =
                                        !s.general.exclude_from_capture
                                });
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.toggle_row(
                            "允许抓取网址图标（唯一外网请求）",
                            settings.general.fetch_favicons,
                            true,
                            None,
                            cx.listener(|this, _e, _w, cx| {
                                this.update_settings(|s| {
                                    s.general.fetch_favicons = !s.general.fetch_favicons
                                });
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                    ],
                    None,
                )
                .into_any_element(),
            ],
            SettingsTab::Appearance => vec![
                self.settings_card(
                    "外观",
                    vec![
                        self.action_row(match settings.appearance.mode{
                            AppearanceMode::System=>"明暗 · 跟随系统（点切换）",AppearanceMode::Light=>"明暗 · 浅色（点切换）",AppearanceMode::Dark=>"明暗 · 深色（点切换）"
                        },cx.listener(|this,_,_,cx|{
                            this.update_settings(|s|s.appearance.mode=match s.appearance.mode{
                                AppearanceMode::System=>AppearanceMode::Light,AppearanceMode::Light=>AppearanceMode::Dark,AppearanceMode::Dark=>AppearanceMode::System
                            });
                            cx.notify();
                        })).into_any_element(),
                        self.theme_picker(cx).into_any_element(),
                        self.toggle_row("纵向单列排列",settings.appearance.layout==LayoutDirection::Vertical,true,None,
                            cx.listener(|this,_,_,cx|{
                                this.update_settings(|s|s.appearance.layout=if s.appearance.layout==LayoutDirection::Vertical{LayoutDirection::Horizontal}else{LayoutDirection::Vertical});
                                this.scroll_top=0.;cx.notify();
                            })).into_any_element(),
                        self.toggle_row("启用面板动画（需系统允许并开启玻璃）",settings.appearance.respect_system_animation,true,None,
                            cx.listener(|this,_,_,cx|{this.update_settings(|s|s.appearance.respect_system_animation=!s.appearance.respect_system_animation);cx.notify();})).into_any_element(),
                        div().flex().justify_between().items_center().child("面板背景")
                            .child(crate::slider::slider("panel-alpha",60,1,(settings.appearance.clamped_opacity()*100.).round() as u8,cx,
                            |this,n,_|this.update_settings(|s|s.appearance.opacity=n as f32/100.))).into_any_element(),
                        self.icon_size_picker(cx).into_any_element(),
                        self.name_position_picker(cx).into_any_element(),
                    ],
                    None,
                )
                .into_any_element(),
            ],
            SettingsTab::Activation => vec![
                self.settings_card(
                    "呼出与热键",
                    vec![
                        self.action_row(format!("显示／隐藏热键 · {}",self.jobs.bound_summon.as_deref().unwrap_or("未注册")),
                            cx.listener(|this,_,_,cx|this.choose_launcher_hotkey(cx))).into_any_element(),
                        self.shortcut_list().into_any_element(),
                        self.toggle_row(
                            "启动后自动隐藏",
                            settings.summon.hide_after_launch,
                            true,
                            None,
                            cx.listener(|this, _e, _w, cx| {
                                this.update_settings(|s| {
                                    s.summon.hide_after_launch = !s.summon.hide_after_launch
                                });
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.toggle_row(
                            "失焦即隐藏",
                            settings.summon.hide_on_blur,
                            true,
                            None,
                            cx.listener(|this, _e, _w, cx| {
                                this.update_settings(|s| {
                                    s.summon.hide_on_blur = !s.summon.hide_on_blur
                                });
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.toggle_row(
                            "启动台桌面浮标（单击打开）",settings.summon.desktop_entry,true,None,
                            cx.listener(|this,_,_,cx|{
                                this.update_settings(|s|s.summon.desktop_entry=!s.summon.desktop_entry);
                                cx.notify();
                            }),
                        ).into_any_element(),
                        self.toggle_row(
                            "贴边吸附自动隐藏",
                            settings.summon.edge_dock.enabled,
                            true,
                            None,
                            cx.listener(|this, _e, _w, cx| {
                                let enable = !this.store.settings().summon.edge_dock.enabled;
                                this.update_settings(|s| s.summon.edge_dock.enabled = enable);
                                if enable {
                                    this.dock_current_panel(ScreenEdge::Right);
                                } else {
                                    this.undock();
                                }
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.action_row(match settings.summon.edge_dock.docked_edge{
                            Some(ScreenEdge::Right)=>"停靠 · 右侧（点切换）",Some(ScreenEdge::Left)=>"停靠 · 左侧（点切换）",Some(ScreenEdge::Top)=>"停靠 · 顶部（点切换）",None=>"选择停靠边并启用"
                        },cx.listener(|this,_,_,cx|{
                            let edge=match this.dock.edge(){
                                Some(ScreenEdge::Right)=>ScreenEdge::Left,Some(ScreenEdge::Left)=>ScreenEdge::Top,_=>ScreenEdge::Right,
                            };
                            this.update_settings(|s|s.summon.edge_dock.enabled=true);
                            this.dock_current_panel(edge);cx.notify();
                        })).into_any_element(),
                        self.action_row("调整驻留：快速 / 标准 / 舒缓",cx.listener(|this,_,_,cx|{
                            this.update_settings(|s|{
                                let edge=&mut s.summon.edge_dock;
                                (edge.reveal_delay_ms,edge.conceal_delay_ms)=match edge.reveal_delay_ms{
                                    80=>(150,300),150=>(300,600),_=>(80,180)
                                };
                            });
                            cx.notify();
                        })).into_any_element(),
                        self.fullscreen_picker(cx).into_any_element(),
                        self.monitor_strategy_picker(cx).into_any_element(),
                        self.info_row(
                            "贴边参数",
                            &format!(
                                "感应条 {:.0}px · 触边 {}ms 滑出 · 离开 {}ms 收回",
                                settings.summon.edge_dock.sensor_thickness,
                                settings.summon.edge_dock.reveal_delay_ms,
                                settings.summon.edge_dock.conceal_delay_ms
                            ),
                        )
                        .into_any_element(),
                    ],
                    None,
                )
                .into_any_element(),
            ],
            SettingsTab::Search => vec![
                self.settings_card(
                    "搜索",
                    vec![
                        self.toggle_row(
                            "命令模式（> 输入并逐次确认）",settings.general.command_mode,true,None,
                            cx.listener(|this,_,_,cx|{this.update_settings(|s|s.general.command_mode=!s.general.command_mode);cx.notify();})).into_any_element(),
                        self.toggle_row(
                            "拼音搜索",
                            settings.search.pinyin_enabled,
                            true,
                            None,
                            cx.listener(|this, _e, _w, cx| {
                                this.update_settings(|s| {
                                    s.search.pinyin_enabled = !s.search.pinyin_enabled
                                });
                                this.refresh_search();
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.toggle_row(
                            "同时搜索已安装应用",
                            settings.search.search_installed_apps,
                            true,
                            None,
                            cx.listener(|this, _e, _w, cx| {
                                this.update_settings(|s| {
                                    s.search.search_installed_apps =
                                        !s.search.search_installed_apps
                                });
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.info_row("终端", terminal_label(settings.search.terminal))
                            .into_any_element(),
                        self.info_row("排序规则", crate::app::ranking_hint())
                            .into_any_element(),
                    ],
                    None,
                )
                .into_any_element(),
            ],
            SettingsTab::Data => vec![
                self.settings_card(
                    "数据",
                    vec![
                        self.outline_button(s::open_data_dir(), cx.listener(|this, _e, _w, cx| {
                            this.open_data_folder();
                            cx.notify();
                        }))
                        .into_any_element(),
                        self.outline_button(s::import_installed(), cx.listener(|this, _e, _w, cx| {
                            this.open_app_import();
                            cx.notify();
                        }))
                        .into_any_element(),
                        self.outline_button(s::export_data(), cx.listener(|this, _e, window, cx| {
                            this.prompt_export(window, cx);
                        }))
                        .into_any_element(),
                        self.outline_button(
                            s::import_data_merge(),
                            cx.listener(|this, _e, window, cx| {
                                this.prompt_import(true, window, cx);
                            }),
                        )
                        .into_any_element(),
                        self.outline_button(
                            s::import_data_overwrite(),
                            cx.listener(|this, _e, window, cx| {
                                this.prompt_import(false, window, cx);
                            }),
                        )
                        .into_any_element(),
                        self.outline_button(
                            s::restore_snapshot(),
                            cx.listener(|this, _e, _w, cx| {
                                this.read_history();this.overlay = Some(Overlay::SnapshotRestore);
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.outline_button(
                            s::manage_hotkeys(),
                            cx.listener(|this, _e, _w, cx| {
                                this.overlay = Some(Overlay::HotkeyManager);
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.outline_button(
                            s::clear_all_hotkeys(),
                            cx.listener(|this, _e, _w, cx| {
                                this.clear_all_hotkeys();
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                        self.outline_button("立即保存", cx.listener(|this, _e, _w, cx| {
                            this.queue_snapshot(false);
                            this.info("待保存更改已提交后台写入；失败将提示".to_string());
                            cx.notify();
                        }))
                        .into_any_element(),
                        self.info_row(
                            "系统能力",
                            &format!(
                                "{} · 材质 {} · 提权 {}",
                                self.services.capabilities.os,
                                self.services
                                    .capabilities
                                    .resolve_material(settings.appearance.material)
                                    .display_name(),
                                if self.services.capabilities.is_elevated {
                                    "已提权"
                                } else {
                                    "普通"
                                }
                            ),
                        )
                        .into_any_element(),
                    ],
                    None,
                )
                .into_any_element(),
            ],
            SettingsTab::About => vec![
                self.settings_card(
                    "关于",
                    vec![
                        self.info_row("版本", rolan_core::VERSION)
                            .into_any_element(),
                        self.info_row("应用", s::app_name()).into_any_element(),
                        self.info_row(
                            "说明",
                            "分组式快速启动面板 · GPUI + Rust",
                        )
                        .into_any_element(),
                    ],
                    None,
                )
                .into_any_element(),
            ],
        }
    }

    fn settings_card(
        &self,
        title: &'static str,
        rows: Vec<gpui::AnyElement>,
        footnote: Option<&'static str>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let mut children: Vec<gpui::AnyElement> = Vec::new();
        for (i, row) in rows.into_iter().enumerate() {
            if i > 0 {
                children.push(
                    div()
                        .h(px(1.0))
                        .ml(space(2.0))
                        .bg(theme.separator())
                        .into_any_element(),
                );
            }
            children.push(row);
        }
        div()
            .flex()
            .flex_col()
            .gap(space(1.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.text_secondary())
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(radius_cell())
                    .bg(theme.search_bg())
                    .border_1()
                    .border_color(theme.separator())
                    .children(children),
            )
            .when_some(footnote, |el, note| {
                el.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary())
                        .child(note),
                )
            })
    }

    /// 真开关：轨道 34×20 + 圆钮。
    fn toggle_row(
        &self,
        label: &'static str,
        value: bool,
        enabled: bool,
        disabled_hint: Option<&'static str>,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let theme = self.theme;
        let knob_x = if value { 16.0 } else { 2.0 };
        div()
            .id(SharedString::from(format!("toggle-{label}")))
            .flex()
            .flex_col()
            .px(space(2.5))
            .py(space(2.0))
            .when(enabled, |el| {
                el.cursor_pointer().hover(|s| s.bg(theme.cell_hover()))
            })
            .when(!enabled, |el| el.opacity(0.45))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().child(label))
                    .child(
                        div()
                            .relative()
                            .w(px(34.0))
                            .h(px(20.0))
                            .rounded(px(999.0))
                            .bg(if value {
                                theme.accent()
                            } else {
                                theme.separator()
                            })
                            .child(
                                div()
                                    .absolute()
                                    .top(px(2.0))
                                    .left(px(knob_x))
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded(px(999.0))
                                    .bg(theme.tab_active_text())
                                    .shadow_sm(),
                            ),
                    ),
            )
            .when_some((!enabled).then_some(disabled_hint).flatten(), |el, hint| {
                el.child(
                    div()
                        .mt(space(0.5))
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary())
                        .child(hint),
                )
            })
            .on_click(move |e, w, cx| {
                if enabled {
                    on_click(e, w, cx);
                }
            })
    }

    fn outline_button(
        &self,
        label: impl Into<SharedString>,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let theme = self.theme;
        let label = label.into();
        div()
            .id(SharedString::from(format!("outline-{label}")))
            .mx(space(2.0))
            .my(space(1.0))
            .px(space(2.5))
            .py(space(1.5))
            .rounded(radius_keycap())
            .border_1()
            .border_color(theme.separator())
            .cursor_pointer()
            .hover(|el| el.bg(theme.cell_hover()).border_color(theme.accent()))
            .child(label)
            .on_click(on_click)
    }

    fn action_row(
        &self,
        label: impl Into<SharedString>,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let theme = self.theme;
        let label: SharedString = label.into();
        let id = SharedString::from(format!("action-{label}"));
        div()
            .id(id)
            .flex()
            .items_center()
            .px(space(2.0))
            .py(space(1.5))
            .rounded(radius_keycap())
            .cursor_pointer()
            .text_color(theme.accent())
            .hover(|el| el.bg(theme.cell_hover()))
            .child(label)
            .on_click(on_click)
    }

    fn info_row(&self, label: &'static str, value: &str) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_col()
            .px(space(2.0))
            .py(space(1.0))
            .child(div().child(label))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme.text_secondary())
                    .child(value.to_string()),
            )
    }

    fn shortcut_list(&self) -> impl IntoElement {
        let theme = self.theme;
        div()
            .flex()
            .flex_col()
            .children(crate::actions::SHORTCUT_TABLE.iter().map(|(name, keys)| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(space(2.0))
                    .py(space(0.5))
                    .child(div().text_color(theme.text_secondary()).child(*name))
                    .child(
                        div()
                            .px(px(6.0))
                            .rounded(radius_keycap())
                            .bg(theme.cell_hover())
                            .text_size(px(11.0))
                            .child(*keys),
                    )
            }))
    }

    fn theme_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let current = self.store.settings().appearance.theme;
        div()
            .flex()
            .flex_wrap()
            .gap(space(1.0))
            .px(space(2.0))
            .children(ThemeId::ALL.iter().map(|id| {
                let id = *id;
                let active = id == current;
                div()
                    .id(SharedString::from(format!("theme-{}", id.slug())))
                    .px(space(2.0))
                    .py(space(1.0))
                    .rounded(radius_keycap())
                    .cursor_pointer()
                    .when(active, |el| {
                        el.bg(theme.accent()).text_color(theme.tab_active_text())
                    })
                    .when(!active, |el| el.bg(theme.cell_hover()))
                    .child(id.display_name())
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.update_settings(|s| {
                            s.appearance.theme = id;
                            s.appearance.material = id.preferred_material();
                        });
                        cx.notify();
                    }))
            }))
    }

    fn icon_size_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let current = self.store.settings().appearance.icon_size;
        div()
            .flex()
            .gap(space(1.0))
            .px(space(2.0))
            .children(
                [IconSize::Small, IconSize::Medium, IconSize::Large]
                    .into_iter()
                    .map(|size| {
                        let active = size == current;
                        div()
                            .id(SharedString::from(format!("icon-size-{}", size.display_name())))
                            .px(space(2.0))
                            .py(space(1.0))
                            .rounded(radius_keycap())
                            .cursor_pointer()
                            .when(active, |el| {
                                el.bg(theme.accent()).text_color(theme.tab_active_text())
                            })
                            .when(!active, |el| el.bg(theme.cell_hover()))
                            .child(size.display_name())
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                this.update_settings(|s| s.appearance.icon_size = size);
                                cx.notify();
                            }))
                    }),
            )
    }

    /// 全屏场景策略（PRD §5.3.5）。
    fn fullscreen_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use rolan_core::model::FullscreenStrategy;
        let theme = self.theme;
        let current = self.store.settings().summon.fullscreen_strategy;
        div()
            .flex()
            .gap(space(1.0))
            .px(space(2.0))
            .children(
                [
                    (FullscreenStrategy::Overlay, "全屏时浮层覆盖"),
                    (FullscreenStrategy::DoNotDisturb, "全屏时不打扰"),
                ]
                .into_iter()
                .map(|(strategy, label)| {
                    let active = strategy == current;
                    div()
                        .id(SharedString::from(format!("fullscreen-{label}")))
                        .px(space(2.0))
                        .py(space(1.0))
                        .rounded(radius_keycap())
                        .cursor_pointer()
                        .when(active, |el| {
                            el.bg(theme.accent()).text_color(theme.tab_active_text())
                        })
                        .when(!active, |el| el.bg(theme.cell_hover()))
                        .child(label)
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.update_settings(|s| s.summon.fullscreen_strategy = strategy);
                            cx.notify();
                        }))
                }),
            )
    }

    /// 多显示器策略（PRD §5.3.4）。
    fn monitor_strategy_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use rolan_core::model::MonitorStrategy;
        let theme = self.theme;
        let current = self.store.settings().summon.monitor_strategy;
        div()
            .flex()
            .gap(space(1.0))
            .px(space(2.0))
            .children(
                [
                    (MonitorStrategy::FollowMouse, "跟随鼠标所在屏幕"),
                    (MonitorStrategy::PrimaryOnly, "固定主屏"),
                ]
                .into_iter()
                .map(|(strategy, label)| {
                    let active = strategy == current;
                    div()
                        .id(SharedString::from(format!("monitor-{label}")))
                        .px(space(2.0))
                        .py(space(1.0))
                        .rounded(radius_keycap())
                        .cursor_pointer()
                        .when(active, |el| {
                            el.bg(theme.accent()).text_color(theme.tab_active_text())
                        })
                        .when(!active, |el| el.bg(theme.cell_hover()))
                        .child(label)
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.update_settings(|s| s.summon.monitor_strategy = strategy);
                            cx.notify();
                        }))
                }),
            )
    }

    fn name_position_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let current = self.store.settings().appearance.name_position;
        div()
            .flex()
            .gap(space(1.0))
            .px(space(2.0))
            .children(
                [
                    (NamePosition::Below, "名称在下"),
                    (NamePosition::Right, "名称在右"),
                    (NamePosition::Hidden, "隐藏名称"),
                ]
                .into_iter()
                .map(|(position, label)| {
                    let active = position == current;
                    div()
                        .id(SharedString::from(format!("name-position-{label}")))
                        .px(space(2.0))
                        .py(space(1.0))
                        .rounded(radius_keycap())
                        .cursor_pointer()
                        .when(active, |el| {
                            el.bg(theme.accent()).text_color(theme.tab_active_text())
                        })
                        .when(!active, |el| el.bg(theme.cell_hover()))
                        .child(label)
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            this.update_settings(|s| s.appearance.name_position = position);
                            cx.notify();
                        }))
                }),
            )
    }

    /// 扫描并导入已安装应用（PRD §5.2.2c：勾选后导入，这里先全部加入索引）。
    pub fn import_installed_apps(&mut self) {
        self.open_app_import();
    }

    // ---------------- 外部录入（PRD §5.2.2）----------------

    /// 打开文件选择器并把结果建成项目（PRD §5.2.2b）。
    ///
    /// GPUI 的对话框是异步的，因此结果通过 `cx.spawn` 回到视图里再落库。
    pub fn pick_paths(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.jobs.dialog=true;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("添加到 Rolan".into()),
        });
        cx.spawn(async move |this, cx| {
            let outcome=receiver.await;
            let _=this.update(cx,|this,cx|{this.jobs.dialog=false;cx.notify();});
            let picked = match outcome {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return,
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "文件选择器返回错误");
                    return;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "文件选择器被取消");
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.intake_paths(&picked, None);
                cx.notify();
            });
        })
        .detach();
    }

    /// 从外部拖入 / 文件选择器得到的路径批量建项（PRD §5.2.2a/b）。
    ///
    /// `.lnk` 交由平台层用 `IShellLink` 解析出真实目标，绝不把 lnk 本身当目标。
    fn drop_paths(&mut self, paths:&[std::path::PathBuf]){
        if self.screen!=Screen::Panel || !self.session.is_visible(){return;}
        self.intake_paths(paths,None);
    }

    pub fn intake_paths(&mut self, paths: &[std::path::PathBuf], index: Option<usize>) -> usize {
        if self.restricted() || self.store.settings().general.layout_locked{
            self.warn("请解锁布局和启动台后添加");
            return 0;
        }
        let Some(group)=self.store.selected_group_id() else{
            self.warn("找不到要添加到的分组");
            return 0;
        };
        if paths.is_empty(){self.warn("只支持资源管理器提供的文件或快捷方式");return 0;}
        if !self.jobs.intake(group,index,paths){self.warn("上一批文件仍在添加，请稍后再拖入");return 0;}
        paths.len().min(128)
    }

    /// 从一段文本录入（拖入的 URL、Ctrl+V 粘贴，PRD §5.2.2d）。
    pub fn intake_text(&mut self, text: &str) -> bool {
        if self.restricted() || self.store.settings().general.layout_locked{return false;}
        if std::path::Path::new(text.trim()).is_absolute(){
            return self.intake_paths(&[text.trim().into()],None)>0;
        }
        let Some(draft) = rolan_core::intake::draft_from_text(text) else {
            return false;
        };
        let Some(group_id) = self.store.selected_group_id() else {
            return false;
        };
        let name = draft.name.clone();
        let result = self.store.add_item(&group_id, draft.into_item());
        match result {
            Some((_, warning)) => {
                self.report_intake(1, (warning != CapacityWarning::None).then_some(warning));
                self.info(format!("已添加“{name}”"));
                true
            }
            None => false,
        }
    }

    /// Ctrl+V：读剪贴板并尝试识别为网址项目。
    pub fn paste_from_clipboard(&mut self) -> bool {
        let Some(text) = self.services.launcher.read_clipboard() else {
            return false;
        };
        if self.intake_text(&text) {
            return true;
        }
        // 不是可识别目标时当成搜索输入
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.contains('\n') {
            return false;
        }
        for c in trimmed.chars() {
            self.session.push_char(c);
        }
        self.refresh_search();
        true
    }

    fn report_intake(&mut self, added: usize, warning: Option<CapacityWarning>) {
        if added == 0 {
            self.info("没有可识别的项目".to_string());
            return;
        }
        match warning {
            // PRD §5.1.6：超出软上限仅提示不阻止
            Some(CapacityWarning::GroupSoftLimit) => self.info(format!(
                "已添加 {added} 项；当前分组已超过建议上限 {}",
                rolan_core::model::SOFT_LIMIT_PER_GROUP
            )),
            Some(CapacityWarning::TotalSoftLimit) => self.info(format!(
                "已添加 {added} 项；项目总数已超过建议上限 {}",
                rolan_core::model::SOFT_LIMIT_TOTAL
            )),
            _ => self.info(format!("已添加 {added} 项")),
        }
    }

    // ---------------- favicon 候选链（PRD §5.2.3）----------------

    fn favicon_chain_element(
        urls: &[String],
        icon_px: f32,
        glyph_color: impl Into<gpui::Hsla> + Copy + 'static,
        fallback_icon: &'static str,
    ) -> gpui::AnyElement {
        let glyph_color = glyph_color.into();
        let globe = move || {
            svg()
                .path(icons::icon_path(fallback_icon))
                .w(px(icon_px * 0.55))
                .h(px(icon_px * 0.55))
                .text_color(glyph_color)
                .into_any_element()
        };
        match urls {
            [] => globe(),
            [only] => img(SharedString::from(only.clone()))
                .w(px(icon_px * 0.62))
                .h(px(icon_px * 0.62))
                .with_fallback(globe)
                .into_any_element(),
            [first, rest @ ..] => {
                let rest = rest.to_vec();
                img(SharedString::from(first.clone()))
                    .w(px(icon_px * 0.62))
                    .h(px(icon_px * 0.62))
                    .with_fallback(move || {
                        Self::favicon_chain_element(&rest, icon_px, glyph_color, fallback_icon)
                    })
                    .into_any_element()
            }
        }
    }

    // ---------------- 项目编辑器（PRD §5.1.3d / §5.2.4）----------------

    fn render_item_editor(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let Some(ed) = self.item_editor.clone() else {
            return div()
                .size_full()
                .child("无编辑中的项目")
                .into_any_element();
        };

        let mut rows:Vec<gpui::AnyElement>=Vec::new();
        rows.push(self.editor_input(EditorField::Name,"名称",&ed.name,cx));
        if matches!(ed.kind,rolan_core::model::ItemKind::SystemAction|rolan_core::model::ItemKind::UwpApp){
            rows.push(self.info_row("目标",&ed.target).into_any_element());
        }else{
            rows.push(self.editor_input(EditorField::Target,"目标 · 支持 %环境变量%",&ed.target,cx));
        }
        if ed.is_broken && ed.kind.is_filesystem(){
            rows.push(self.action_row("重新定位…",cx.listener(|this,_e,w,cx|this.prompt_relocate(w,cx))).into_any_element());
        }
        if !matches!(ed.kind,rolan_core::model::ItemKind::SystemAction|rolan_core::model::ItemKind::UwpApp){
            rows.push(self.editor_input(EditorField::Arguments,"启动参数",&ed.arguments,cx));
            rows.push(self.editor_input(EditorField::WorkingDirectory,"工作目录",&ed.working_directory,cx));
            if ed.kind.is_filesystem() && !ed.supports_folder_mode(){
                rows.push(self.editor_input(EditorField::OpenWith,"指定打开程序",&ed.open_with_path,cx));
            }
        }
        if ed.supports_admin() {
            rows.push(
                self.toggle_row(
                    "以管理员身份运行",
                    ed.run_as_admin,
                    true,
                    None,
                    cx.listener(|this, _e, _w, cx| {
                        if let Some(ed) = this.item_editor.as_mut() {
                            ed.run_as_admin = !ed.run_as_admin;
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
            );
        }
        let window_label = match ed.window_state {
            rolan_core::model::WindowState::Normal => "窗口状态：普通（点切换）",
            rolan_core::model::WindowState::Minimized => "窗口状态：最小化（点切换）",
            rolan_core::model::WindowState::Maximized => "窗口状态：最大化（点切换）",
        };
        rows.push(
            self.action_row(
                window_label,
                cx.listener(|this, _e, _w, cx| {
                    if let Some(ed) = this.item_editor.as_mut() {
                        ed.window_state = match ed.window_state {
                            rolan_core::model::WindowState::Normal => {
                                rolan_core::model::WindowState::Minimized
                            }
                            rolan_core::model::WindowState::Minimized => {
                                rolan_core::model::WindowState::Maximized
                            }
                            rolan_core::model::WindowState::Maximized => {
                                rolan_core::model::WindowState::Normal
                            }
                        };
                    }
                    cx.notify();
                }),
            )
            .into_any_element(),
        );
        if ed.supports_folder_mode() {
            let folder_label = match ed.folder_mode {
                rolan_core::model::FolderMode::ExplorerWindow => {
                    "文件夹：资源管理器窗口（点切换）"
                }
                rolan_core::model::FolderMode::SelectInExplorer => {
                    "文件夹：打开并选中（点切换）"
                }
                rolan_core::model::FolderMode::OpenTerminalHere => {
                    "文件夹：在此处打开终端（点切换）"
                }
            };
            rows.push(
                self.action_row(
                    folder_label,
                    cx.listener(|this, _e, _w, cx| {
                        if let Some(ed) = this.item_editor.as_mut() {
                            ed.folder_mode = match ed.folder_mode {
                                rolan_core::model::FolderMode::ExplorerWindow => {
                                    rolan_core::model::FolderMode::SelectInExplorer
                                }
                                rolan_core::model::FolderMode::SelectInExplorer => {
                                    rolan_core::model::FolderMode::OpenTerminalHere
                                }
                                rolan_core::model::FolderMode::OpenTerminalHere => {
                                    rolan_core::model::FolderMode::ExplorerWindow
                                }
                            };
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
            );
        }
        if ed.supports_browser() {
            rows.push(self.editor_input(EditorField::Browser,"指定浏览器",&ed.browser_path,cx));
        }
        let hotkey_label = if ed.capturing_hotkey {
            "请按 Ctrl / Alt 组合键；Esc 结束录制".to_string()
        } else {
            format!("热键：{}",ed.hotkey.map(|h|h.display()).unwrap_or_else(||"未设置".into()))
        };
        rows.push(div().track_focus(&self.hotkey_focus).child(self.action_row(hotkey_label,
            cx.listener(|this, _e, win, cx|this.begin_item_capture(win,cx)))).into_any_element());
        if self.recording_item {
            rows.push(div().text_sm().child("此时只暂停本应用的全局键。若按键被系统或其他应用保留，请换一组。").into_any_element());
        }
        rows.push(
            self.action_row("清除热键", cx.listener(|this, _e, w, cx| {
                this.end_item_capture();this.focus_panel(w,cx);
                if let Some(ed) = this.item_editor.as_mut() {
                    ed.clear_hotkey();
                }
                cx.notify();
            }))
            .into_any_element(),
        );
        rows.push(
            self.action_row("更换图标…", cx.listener(|this, _e, window, cx| {
                this.prompt_custom_icon(window, cx);
            }))
            .into_any_element(),
        );
        if ed.custom_icon.is_some() {
            rows.push(
                self.action_row("还原默认图标", cx.listener(|this, _e, _w, cx| {
                    if let Some(ed) = this.item_editor.as_mut() {
                        this.jobs.icon_pending=None;
                        ed.custom_icon = None;
                    }
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        if !ed.is_broken && ed.kind.is_filesystem(){
            rows.push(
                self.action_row("重新定位…", cx.listener(|this, _e, window, cx| {
                    this.prompt_relocate(window, cx);
                }))
                .into_any_element(),
            );
        }
        if let Some(err) = &ed.error {
            rows.push(
                div()
                    .px(space(2.0))
                    .text_color(theme.accent())
                    .child(err.clone())
                    .into_any_element(),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(space(3.0))
                    .h(px(HEADER_HEIGHT))
                    .border_b_1()
                    .border_color(theme.separator())
                    .child(div().child("编辑项目"))
                    .child(
                        div()
                            .flex()
                            .gap(space(2.0))
                            .child(self.action_row(s::cancel(), cx.listener(|this, _e, _w, cx| {
                                this.close_item_editor();
                                cx.notify();
                            })))
                            .child(self.action_row(s::save(), cx.listener(|this, _e, _w, cx| {
                                this.save_item_editor();
                                cx.notify();
                            }))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .id("editor-scroll").min_h_0().overflow_y_scroll()
                    .p(space(3.0))
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .children(rows.into_iter().map(|row|div().flex_none().child(row))),
            )
            .into_any_element()
    }

    fn editor_input(&mut self,kind:EditorField,label:&'static str,text:&str,cx:&mut Context<Self>)->gpui::AnyElement{
        let field=if let Some((_,f))=self.edit_fields.iter().find(|(k,_)|*k==kind){f.clone()}else{
            let f=cx.new(|cx|crate::field::Field::new(label,text,cx));
            cx.observe(&f,move|this,field,cx|{
                if this.screen!=Screen::ItemEditor || this.restricted(){return;}
                this.end_item_capture();
                let Some(ed)=this.item_editor.as_mut()else{return;};
                let text=field.read(cx).text();
                ed.focus=kind;
                match kind{
                    EditorField::Name=>ed.name=text,
                    EditorField::Target=>ed.target=text,
                    EditorField::Arguments=>ed.arguments=text,
                    EditorField::OpenWith=>ed.open_with_path=text,
                    EditorField::WorkingDirectory=>ed.working_directory=text,
                    EditorField::Browser=>ed.browser_path=text,
                    EditorField::Hotkey=>{}
                }
            }).detach();
            self.edit_fields.push((kind,f.clone()));f
        };
        div().flex_none().flex().flex_col().gap_1()
            .child(div().text_xs().text_color(self.theme.text_secondary()).child(label))
            .child(field).into_any_element()
    }

    // ---------------- 勾选导入（PRD §5.2.2c）----------------

    fn render_app_import(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let Some(state) = self.app_import.as_ref() else {
            return div().child("无导入会话").into_any_element();
        };
        let filtered:Vec<_> = state.filtered().into_iter().map(|(i,_)|i).collect();
        let selected_count = state.selected_count();
        let filter=state.filter.clone();
        let filter=if let Some(field)=&self.filter_field{field.clone()}else{
            let f=cx.new(|cx|crate::field::Field::new("筛选应用…",filter,cx));
            cx.observe(&f,|this,field,cx|{
                if this.screen!=Screen::AppImport || this.restricted(){return;}
                if let Some(state)=this.app_import.as_mut(){state.filter=field.read(cx).text();cx.notify();}
            }).detach();
            self.filter_field=Some(f.clone());f
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(space(3.0))
                    .h(px(HEADER_HEIGHT))
                    .border_b_1()
                    .border_color(theme.separator())
                    .child(div().child(format!(
                        "导入已安装应用（已选 {selected_count}）"
                    )))
                    .child(
                        div()
                            .flex()
                            .gap(space(2.0))
                            .child(self.action_row("全选筛选", cx.listener(|this, _e, _w, cx| {
                                if let Some(s) = this.app_import.as_mut() {
                                    s.select_all_filtered();
                                }
                                cx.notify();
                            })))
                            .child(self.action_row(s::cancel(), cx.listener(|this, _e, _w, cx| {
                                this.cancel_app_import();
                                cx.notify();
                            })))
                            .child(self.action_row("导入选中", cx.listener(|this, _e, _w, cx| {
                                this.commit_app_import();
                                cx.notify();
                            }))),
                    ),
            )
            .child(
                div()
                    .mx(space(3.0))
                    .my(space(2.0))
                    .px(space(2.0))
                    .py(space(1.5))
                    .rounded(radius_cell())
                    .bg(theme.search_bg())
                    .child(filter),
            )
            .child(gpui::uniform_list("import-rows",filtered.len(),cx.processor(move|this,range,_,cx|{
                let mut rows=Vec::new();
                let Some(state)=this.app_import.as_ref()else{return rows;};
                for row in range {
                    let Some(&index)=filtered.get(row)else{continue;};
                    let Some(app)=state.apps.get(index)else{continue;};
                    let checked=state.selected.contains(&index);
                    rows.push(div().id(("import-app",index)).flex().h(px(44.)).w_full().px_3()
                        .items_center().gap_2().cursor_pointer().hover(|e|e.bg(theme.cell_hover()))
                        .child(if checked{"✓"}else{"○"})
                        .child(div().flex_1().min_w_0().truncate().child(app.name.clone()))
                        .child(div().text_xs().text_color(theme.text_secondary()).child(app.kind.display_name()))
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if let Some(s)=this.app_import.as_mut(){s.toggle(index);}
                            cx.notify();
                        })));
                }
                rows
            })).flex_1().min_h_0())
            .into_any_element()
    }

    // ---------------- 浮层：分组 / emoji / 快照 / 热键 ----------------

    fn render_overlay(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let overlay = self.overlay.clone()?;
        let theme = self.theme;
        let panel = match overlay {
            Overlay::MoveToGroup { item_id } => {
                let groups: Vec<_> = self
                    .store
                    .groups()
                    .iter()
                    .map(|g| (g.id.clone(), g.tab_label()))
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .w(px(280.0))
                    .p(space(3.0))
                    .rounded(radius_panel())
                    .bg(theme.panel_bg())
                    .border_1()
                    .border_color(theme.panel_border())
                    .child(div().child("移动到分组"))
                    .children(groups.into_iter().map(|(gid, label)| {
                        let item_id = item_id.clone();
                        let gid2 = gid.clone();
                        self.action_row(
                            label,
                            cx.listener(move |this, _e, _w, cx| {
                                this.move_item_to_group_id(&item_id, &gid2);
                                cx.notify();
                            }),
                        )
                        .into_any_element()
                    }))
                    .child(self.action_row(s::cancel(), cx.listener(|this, _e, _w, cx| {
                        this.overlay = None;
                        cx.notify();
                    })))
                    .into_any_element()
            }
            Overlay::EmojiPicker { group_id } => div()
                .flex()
                .flex_col()
                .gap(space(2.0))
                .w(px(320.0))
                .p(space(3.0))
                .rounded(radius_panel())
                .bg(theme.panel_bg())
                .border_1()
                .border_color(theme.panel_border())
                .child(div().child(s::pick_emoji()))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(space(1.0))
                        .children(GROUP_EMOJIS.iter().enumerate().map(|(i, emoji)| {
                            let group_id = group_id.clone();
                            let emoji_owned = (*emoji).to_string();
                            div()
                                .id(("emoji", i))
                                .w(px(36.0))
                                .h(px(36.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(radius_keycap())
                                .cursor_pointer()
                                .hover(|el| el.bg(theme.cell_hover()))
                                .child((*emoji).to_string())
                                .on_click(cx.listener(move |this, _e, _w, cx| {
                                    this.set_group_emoji_pick(
                                        &group_id,
                                        Some(emoji_owned.clone()),
                                    );
                                    cx.notify();
                                }))
                        })),
                )
                .child(self.action_row("清除图标", cx.listener({
                    let group_id = group_id.clone();
                    move |this, _e, _w, cx| {
                        this.set_group_emoji_pick(&group_id, None);
                        cx.notify();
                    }
                })))
                .child(self.action_row(s::cancel(), cx.listener(|this, _e, _w, cx| {
                    this.overlay = None;
                    cx.notify();
                })))
                .into_any_element(),
            Overlay::SnapshotRestore => {
                let snaps=self.jobs.snapshots.clone().unwrap_or_default();
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .w(px(360.0))
                    .max_h(px(400.0))
                    .p(space(3.0))
                    .rounded(radius_panel())
                    .bg(theme.panel_bg())
                    .border_1()
                    .border_color(theme.panel_border())
                    .child(div().child("从快照恢复（恢复前会先备份当前）"))
                    .children(if snaps.is_empty() {
                        vec![div()
                            .text_color(theme.text_secondary())
                            .child(if self.jobs.snapshots.is_some(){"暂无快照"}else{"读取快照中…"})
                            .into_any_element()]
                    } else {
                        snaps
                            .into_iter()
                            .map(|snap| {
                                let path = snap.path.clone();
                                let label = format!(
                                    "{}（{} KB）",
                                    snap.date,
                                    snap.size_bytes / 1024
                                );
                                self.action_row(
                                    label,
                                    cx.listener(move |this, _e, _w, cx| {
                                        this.restore_snapshot_at(&path);
                                        cx.notify();
                                    }),
                                )
                                .into_any_element()
                            })
                            .collect()
                    })
                    .child(self.action_row(s::cancel(), cx.listener(|this, _e, _w, cx| {
                        this.overlay = None;
                        cx.notify();
                    })))
                    .into_any_element()
            }
            Overlay::HotkeyManager => {
                let bindings = self.store.item_hotkeys();
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .w(px(360.0))
                    .max_h(px(400.0))
                    .p(space(3.0))
                    .rounded(radius_panel())
                    .bg(theme.panel_bg())
                    .border_1()
                    .border_color(theme.panel_border())
                    .child(div().child("已绑定单项热键"))
                    .children(if bindings.is_empty() {
                        vec![div()
                            .text_color(theme.text_secondary())
                            .child("暂无单项热键")
                            .into_any_element()]
                    } else {
                        bindings
                            .into_iter()
                            .map(|(id, hk)| {
                                let name = self
                                    .store
                                    .find_item(&id)
                                    .map(|i| i.name.clone())
                                    .unwrap_or_else(|| id.as_str().to_string());
                                let label = format!("{}  —  {}", name, hk.display());
                                let id2 = id.clone();
                                self.action_row(
                                    label,
                                    cx.listener(move |this, _e, _w, cx| {
                                        this.store.set_item_hotkey(&id2, None);
                                        this.register_hotkeys();
                                        this.info("已清除该热键".to_string());
                                        cx.notify();
                                    }),
                                )
                                .into_any_element()
                            })
                            .collect()
                    })
                    .child(self.action_row(s::clear_all_hotkeys(), cx.listener(|this, _e, _w, cx| {
                        this.clear_all_hotkeys();
                        cx.notify();
                    })))
                    .child(self.action_row(s::cancel(), cx.listener(|this, _e, _w, cx| {
                        this.overlay = None;
                        cx.notify();
                    })))
                    .into_any_element()
            }
        };

        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::hsla(0.0, 0.0, 0.0, 0.35))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _e, _w, cx| {
                    this.overlay = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, _, _| {
                            // 阻止点击面板内容时关闭（冒泡被吃掉）
                        })
                        .child(panel),
                ),
        )
    }

    /// 导出文件对话框。
    pub fn prompt_export(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let suggested = format!(
            "rolan-export-{}.json",
            rolan_core::persist::snapshot::today_stamp()
        );
        let dir = self
            .store
            .paths()
            .map(|p| p.root.clone())
            .unwrap_or_else(|| std::env::temp_dir());
        self.jobs.dialog=true;
        let receiver = cx.prompt_for_new_path(dir.as_path(), Some(suggested.as_str()));
        cx.spawn(async move |this, cx| {
            let outcome=receiver.await;
            let _=this.update(cx,|this,cx|{this.jobs.dialog=false;cx.notify();});
            let path = match outcome {
                Ok(Ok(Some(path))) => path,
                _ => return,
            };
            let _ = this.update(cx, |this, cx| {
                this.export_data_to(&path);
                cx.notify();
            });
        })
        .detach();
    }

    /// 导入文件对话框。
    pub fn prompt_import(&mut self, merge: bool, _window: &mut Window, cx: &mut Context<Self>) {
        self.jobs.dialog=true;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(if merge {
                "选择要合并导入的 JSON".into()
            } else {
                "选择要覆盖导入的 JSON".into()
            }),
        });
        cx.spawn(async move |this, cx| {
            let outcome=receiver.await;
            let _=this.update(cx,|this,cx|{this.jobs.dialog=false;cx.notify();});
            let picked = match outcome {
                Ok(Ok(Some(paths))) => paths,
                _ => return,
            };
            let Some(path) = picked.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.import_data_from(&path, merge);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn prompt_relocate(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.jobs.dialog=true;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some("选择新的目标位置".into()),
        });
        cx.spawn(async move |this, cx| {
            let outcome=receiver.await;
            let _=this.update(cx,|this,cx|{this.jobs.dialog=false;cx.notify();});
            let picked = match outcome {
                Ok(Ok(Some(paths))) => paths,
                _ => return,
            };
            let Some(path) = picked.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.apply_relocate(path.to_string_lossy().into_owned());
                cx.notify();
            });
        })
        .detach();
    }

    pub fn prompt_custom_icon(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.jobs.dialog=true;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择图标文件（PNG/JPG/ICO/EXE）".into()),
        });
        cx.spawn(async move |this, cx| {
            let outcome=receiver.await;
            let _=this.update(cx,|this,cx|{this.jobs.dialog=false;cx.notify();});
            let picked = match outcome {
                Ok(Ok(Some(paths))) => paths,
                _ => return,
            };
            let Some(path) = picked.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.apply_custom_icon(&path);
                cx.notify();
            });
        })
        .detach();
    }
}

/// 归一化滚轮的纵向增量。
fn wheel_delta_y(event: &ScrollEvent) -> f32 {
    match event.delta {
        ScrollDelta::Pixels(point) => f32::from(point.y),
        ScrollDelta::Lines(point) => point.y,
    }
}

/// 面板的最小/默认尺寸（PRD §8.3）。
pub fn panel_default_size() -> (f32, f32) {
    tokens::PANEL_DEFAULT
}

/// 面板最小尺寸。
pub fn panel_min_size() -> (f32, f32) {
    tokens::PANEL_MIN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_sizes_come_from_design_tokens() {
        assert_eq!(panel_default_size(), (720.0, 460.0));
        assert_eq!(panel_min_size(), (420.0, 300.0));
    }

    #[test]
    fn layout_heights_are_positive_and_fit_min_panel() {
        // 顶栏单行；搜索已并入 header，底栏改为浮动胶囊不占 chrome
        let chrome = HEADER_HEIGHT;
        assert!(chrome > 0.0);
        assert!(
            chrome < panel_min_size().1,
            "最小面板高度必须还能放下内容区：chrome={chrome}"
        );
    }

    #[test]
    fn cell_style_flags_cover_broken_selected_focus() {
        let broken = CellStyleFlags {
            hovered: false,
            selected: false,
            focused: false,
            broken: true,
            reorder_mode: false,
            dragging: false,
        };
        assert!((broken.opacity() - 0.4).abs() < f32::EPSILON);

        let selected = CellStyleFlags {
            hovered: true,
            selected: true,
            focused: true,
            broken: false,
            reorder_mode: true,
            dragging: false,
        };
        assert!(selected.show_selection_ring());
        assert!(!selected.show_focus_ring());
        assert!(!selected.show_hover_fill());
        assert!(selected.show_dashed_reorder());

        let focused = CellStyleFlags {
            hovered: false,
            selected: false,
            focused: true,
            broken: false,
            reorder_mode: false,
            dragging: false,
        };
        assert!(focused.show_focus_ring());
    }

    #[test]
    fn context_menu_moves_away_from_clipped_bottom_and_right_edges() {
        use super::*;
        for (w,h,count) in [(420.,300.,10),(720.,460.,7),(250.,120.,10)] {
            let viewport=size(px(w),px(h));
            let b=menu_bounds(point(px(w-3.),px(h-3.)),viewport,count);
            assert!(b.origin.x>=px(MENU_MARGIN) && b.origin.y>=px(MENU_MARGIN));
            assert!(b.origin.x+b.size.width<=viewport.width-px(MENU_MARGIN));
            assert!(b.origin.y+b.size.height<=viewport.height-px(MENU_MARGIN));
            assert_eq!(b.size.height,px((count as f32*MENU_ROW+2.).min(h-MENU_MARGIN*2.)));
        }
    }
}

impl RolanApp {
    fn gate_button(&self, label:&'static str, accepted:bool, cx:&mut Context<Self>)->impl IntoElement {
        let theme=self.theme;
        let control=if accepted{CheckControl::Confirm}else{CheckControl::Cancel};
        let id=SharedString::from(format!("rolan-gate-{accepted}-{label}"));
        let kind=self.jobs.pending.as_ref().map(std::mem::discriminant);
        let locked=self.restricted();
        div().id(id)
            .relative().h(px(34.)).min_w(px(86.)).px_2().rounded(radius_keycap())
            .flex().items_center().justify_center().cursor_pointer()
            .border_1().border_color(theme.separator())
            .text_color(theme.accent()).hover(|e|e.bg(theme.cell_hover()))
            .child(label)
            .children(self.measure(control))
            .when(self.package_controls.is_some(),|e|e.on_mouse_down(MouseButton::Left,
                cx.listener(move|this,_,_,_|{
                    if let Some(probe)=&this.package_controls{probe.gate_press.set(Some(accepted));}
                })))
            .on_click(cx.listener(move|this,_,_,cx|{
                cx.stop_propagation();
                // A writer error/lock change may replace the decision between
                // press and release. Do not apply this click to a different gate.
                if this.restricted()!=locked || this.jobs.pending.as_ref().map(std::mem::discriminant)!=kind{
                    cx.notify();
                    return;
                }
                if let Some(probe)=&this.package_controls{probe.gate_click.set(Some(accepted));}
                if locked{
                    if accepted{this.authenticate();}else{this.hide_panel();}
                }else{this.decide(accepted);}
                cx.notify();
            }))
    }

    /// Render an isolated root, not a translucent overlay: no underlying list,
    /// search events, keyboard actions, or hidden accessibility nodes survive.
    fn gate(&self,cx:&mut Context<Self>)->impl IntoElement {
        use crate::jobs::Pending;
        let t=self.theme;
        let locked=self.restricted();
        let (title,body,yes,no)=if locked {
            if !self.jobs.enabled {("启动台已停用","请在主窗的设置中启用".to_owned(),"","关闭")}
            else {("启动台已锁定",if self.jobs.verifying{"正在等待 Windows 验证…"}else{"隐藏界面，不会加密磁盘数据"}.to_string(),"Windows Hello / PIN","关闭")}
        } else {
            match self.jobs.pending.as_ref().expect("nonempty pending") {
                Pending::Open(item)=>("确认启动",format!("{} · {} · {}",item.name,if item.launch.run_as_admin{"单次授权"}else{item.kind.display_name()},item.target),"继续","取消"),
                Pending::Command(line)=>("确认运行命令",line.clone(),"运行","取消"),
                Pending::Import(data,merge,s)=>{
                    let effect=if *merge{"跳过重复项"}else{"替换现有内容"};
                    (if *merge{"合并备份"}else{"替换所有分组和项目"},format!("{} 组 / {} 项。重复 ID {} 项，同目标及参数 {} 项；{}。待定位 {} 项，未检查路径 {} 项。不会导入快捷键、提权或自启。",data.groups.len(),s.total,s.duplicate_ids,s.duplicate_targets,effect,s.missing,s.unverified),"确认导入","取消")
                },
                Pending::Remove(ids)=>("从启动台移除",format!("移除 {} 个项目，不会删除源文件。",ids.len()),"移除","取消"),
                Pending::DeleteGroup(_)=>("删除分组","移除组内所有项目，不会删除源文件。".into(),"删除","取消"),
                Pending::External=>("保存遇到冲突","磁盘已更新或写入失败。保留本机将重试覆盖；重新加载将放弃未保存的更改。".into(),"保留本机","重新加载"),
            }
        };
        div().track_focus(self.focus_handle_ref()).size_full().flex().flex_col().items_center()
          .justify_center().gap_3().p_5().bg(t.panel_bg()).text_color(t.text_primary())
          .on_key_down(cx.listener(|this,e:&gpui::KeyDownEvent,_,cx|{
              if e.keystroke.key=="escape" {if this.restricted(){this.hide_panel();}else if !matches!(this.jobs.pending,Some(Pending::External)){this.decide(false);}cx.notify();}
          }))
          .child(div().text_lg().child(title)).child(div().text_sm().child(body))
          .child(div().flex().gap_3()
           .child(self.gate_button(no,false,cx))
           .when(!yes.is_empty(),|d|d.child(self.gate_button(yes,true,cx))))
    }
}
