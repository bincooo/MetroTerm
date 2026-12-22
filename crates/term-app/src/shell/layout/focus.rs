//! Focus-mode settings and reversible application of window and workbench state.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::shell) enum FocusChoice {
    Show,
    Hide,
    Preserve,
}

impl FocusChoice {
    fn apply(self, previous: bool) -> bool {
        match self {
            Self::Show => true,
            Self::Hide => false,
            Self::Preserve => previous,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::shell) struct FocusOptions {
    pub choices: [FocusChoice; 10],
    pub show_dialog: bool,
}
impl Default for FocusOptions {
    fn default() -> Self {
        let mut choices = [FocusChoice::Preserve; 10];
        choices[0] = FocusChoice::Show;
        Self {
            choices,
            show_dialog: true,
        }
    }
}

pub(in crate::shell) struct FocusRuntime {
    pub layout: WorkbenchLayoutState,
    pub dock: DockWorkspacePanes,
    fullscreen: bool,
    always_on_top: Option<bool>,
}

impl FocusRuntime {
    pub fn restored_layout(&self, current: &WorkbenchLayoutState) -> WorkbenchLayoutState {
        let mut result = current.clone();
        result.focus_mode = false;
        result.menu_bar_visible = self.layout.menu_bar_visible;
        result.terminal_toolbar_visible = self.layout.terminal_toolbar_visible;
        result.status_bar_visible = self.layout.status_bar_visible;
        result.left_panel_visible = self.layout.left_panel_visible;
        result.right_panel_visible = self.layout.right_panel_visible;
        result.footer_sender_visible = self.layout.footer_sender_visible;
        result.footer_upper_collapsed = self.layout.footer_upper_collapsed;
        result.terminal_fullscreen = self.layout.terminal_fullscreen;
        result
    }
}

/// Read and request EWMH's above state on X11. None means unsupported.
#[cfg(target_os = "linux")]
fn x11_above(window: &Window, set: Option<bool>) -> Option<bool> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt, EventMask},
    };
    let raw = HasWindowHandle::window_handle(window).ok()?.as_raw();
    let id = match raw {
        RawWindowHandle::Xcb(h) => h.window.get(),
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok()?,
        _ => return None,
    };
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let atom = |name: &[u8]| {
        conn.intern_atom(false, name)
            .ok()?
            .reply()
            .ok()
            .map(|r| r.atom)
    };
    let state = atom(b"_NET_WM_STATE")?;
    let above = atom(b"_NET_WM_STATE_ABOVE")?;
    let supported = atom(b"_NET_SUPPORTED")?;
    let reply = conn
        .get_property(false, root, supported, AtomEnum::ATOM, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    if !reply.value32()?.any(|v| v == above) {
        return None;
    }
    let reply = conn
        .get_property(false, id, state, AtomEnum::ATOM, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    let old = reply.value32()?.any(|v| v == above);
    if let Some(enable) = set {
        let event = ClientMessageEvent::new(32, id, state, [u32::from(enable), above, 0, 1, 0]);
        conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        )
        .ok()?
        .check()
        .ok()?;
        conn.flush().ok()?;
    }
    Some(old)
}
#[cfg(not(target_os = "linux"))]
fn x11_above(_window: &Window, _set: Option<bool>) -> Option<bool> {
    None
}

impl Workbench {
    pub(in crate::shell) fn toggle_focus_mode(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.layout.focus_mode {
            self.exit_focus_mode(window, cx);
        } else if self.focus_options.show_dialog
            || (self.focus_options.choices[1] != FocusChoice::Preserve
                && x11_above(window, None).is_none())
        {
            // A saved X11 preference must not be silently ignored on another backend.
            self.open_focus_settings(window, cx);
        } else {
            self.enter_focus_mode(window, cx);
        }
    }

    pub(in crate::shell) fn open_focus_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.layout.focus_mode {
            self.exit_focus_mode(window, cx);
        }
        self.focus_top_supported = x11_above(window, None).is_some();
        self.open_modal_window(ActiveModal::FocusMode, cx);
    }

    pub(in crate::shell) fn enter_focus_mode(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.layout.focus_mode {
            return;
        }
        let original_top = x11_above(window, None);
        self.focus_runtime = Some(FocusRuntime {
            layout: self.layout.clone(),
            dock: self.dock_panes.clone(),
            fullscreen: window.is_fullscreen(),
            always_on_top: original_top,
        });
        let c = self.focus_options.choices;
        let fullscreen = c[0].apply(window.is_fullscreen());
        if fullscreen != window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        if let Some(top) = original_top {
            let requested = c[1].apply(top);
            if requested != top {
                let _ = x11_above(window, Some(requested));
            }
        }
        self.layout.menu_bar_visible = c[2].apply(self.layout.menu_bar_visible);
        self.layout.terminal_toolbar_visible = c[3].apply(self.layout.terminal_toolbar_visible);
        self.layout.status_bar_visible = c[4].apply(self.layout.status_bar_visible);
        for (choice, view, default_zone) in [
            (c[5], DockPanelView::Explorer, DockZone::Left),
            (c[6], DockPanelView::Filer, DockZone::Left),
            (c[7], DockPanelView::Sender, DockZone::Footer),
            (c[8], DockPanelView::Sessions, DockZone::Left),
            (c[9], DockPanelView::Monitor, DockZone::Right),
        ] {
            match choice {
                FocusChoice::Preserve => {}
                FocusChoice::Hide => {
                    if let Some((zone, idx)) = self.dock_panes.find_view(view) {
                        self.dock_panes.close_tab_in_pane(zone, idx, view);
                        if self.dock_panes.panes(zone)[idx].open_tabs.is_empty() {
                            if self.dock_panes.panes(zone).len() > 1 {
                                self.dock_panes.close_pane(zone, idx);
                            } else {
                                self.set_zone_visible(zone, false);
                            }
                        }
                    }
                }
                FocusChoice::Show => {
                    self.layout.terminal_fullscreen = false;
                    let current = self.dock_panes.find_view(view);
                    if let Some((zone, idx)) = current {
                        if self.is_zone_visible(zone)
                            && self.dock_panes.panes(zone)[idx].resolved_active() == Some(view)
                        {
                            continue;
                        }
                        self.dock_panes.close_tab_in_pane(zone, idx, view);
                    }
                    let zone = current.map_or(default_zone, |(zone, _)| zone);
                    let idx = self
                        .dock_panes
                        .panes(zone)
                        .iter()
                        .position(|p| p.open_tabs.is_empty())
                        .unwrap_or_else(|| {
                            let panes = self.dock_panes.panes_mut(zone);
                            panes.push(DockPaneState::empty(1.0));
                            panes.len() - 1
                        });
                    self.select_dock_view(zone, idx, view, cx);
                }
            }
        }
        self.layout.focus_mode = true;
        self.menu_state.focus_menu_revealed = false;
        self.close_popovers();
        cx.notify();
    }

    pub(in crate::shell) fn exit_focus_mode(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(runtime) = self.focus_runtime.take() {
            self.layout = runtime.restored_layout(&self.layout);
            self.dock_panes = runtime.dock;
            if runtime.fullscreen != window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            if let Some(top) = runtime.always_on_top {
                let _ = x11_above(window, Some(top));
            }
        } else {
            self.layout.focus_mode = false;
        }
        self.menu_state.focus_menu_revealed = false;
        self.close_popovers();
        if self.is_dock_view_visible(DockPanelView::Monitor) {
            self.monitor_activated(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
pub(in crate::shell) type FocusProbes = Rc<RefCell<HashMap<(usize, usize), Bounds<Pixels>>>>;
#[cfg(test)]
fn focus_probe(map: FocusProbes, key: (usize, usize)) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            map.borrow_mut().insert(key, bounds);
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl MetroDialogWindow {
    pub(in crate::shell) fn render_focus_settings(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let can_top = wb.focus_top_supported;
        let options = self.focus_draft.clone();
        let rows: [(&str, &str); 10] = [
            ("focus-fullscreen", "Full screen"),
            ("focus-top", "Always on top"),
            ("focus-menu", "Menu Bar"),
            ("focus-toolbar", "Tool Bar"),
            ("focus-status", "Status Bar"),
            ("focus-explorer", "Explorer"),
            ("focus-filer", "Filer"),
            ("focus-sender", "Sender"),
            ("focus-session", "Session"),
            ("focus-monitor", "Monitor"),
        ];
        let section = |text: &'static str| {
            div()
                .pt(px(12.0))
                .pb(px(5.0))
                .text_size(term_ui::ui_text_size(11.0))
                .text_color(to_hsla(ui.muted))
                .child(i18n(text))
        };
        let controls = rows
            .into_iter()
            .enumerate()
            .map(|(index, (id, label))| {
                let enabled = index != 1 || can_top;
                let choices = if index < 2 {
                    ["Yes", "No", "Preserve"]
                } else {
                    ["Show", "Hide", "Preserve"]
                };
                let choice_values = [FocusChoice::Show, FocusChoice::Hide, FocusChoice::Preserve];
                div()
                    .h(px(40.0))
                    .flex_shrink_0()
                    .w_full()
                    .px(px(10.0))
                    .border_1()
                    .border_color(to_hsla(ui.line_soft))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(index >= 5, |el| {
                                let view = [
                                    DockPanelView::Explorer,
                                    DockPanelView::Filer,
                                    DockPanelView::Sender,
                                    DockPanelView::Sessions,
                                    DockPanelView::Monitor,
                                ][index - 5];
                                el.child(
                                    div()
                                        .w(px(9.0))
                                        .h(px(9.0))
                                        .flex_shrink_0()
                                        .bg(to_hsla(view.swatch_color())),
                                )
                            })
                            .text_size(term_ui::ui_text_size(12.0))
                            .text_color(to_hsla(if enabled { ui.ink } else { ui.muted }))
                            .child(i18n(label)),
                    )
                    .child(create_segmented_group(&ui).w(px(210.0)).children(
                        choice_values.into_iter().zip(choices).enumerate().map(
                            |(i, (choice, name))| {
                                let option_enabled =
                                    enabled || (index == 1 && choice == FocusChoice::Preserve);
                                let option = create_segmented_option(
                                    (id, i),
                                    options.choices[index] == choice,
                                    option_enabled,
                                    &ui,
                                )
                                .relative();
                                #[cfg(test)]
                                let option = option
                                    .child(focus_probe(self.focus_probes.clone(), (index, i)));
                                option
                                    .on_click(cx.listener(move |this, _, _, dcx| {
                                        if option_enabled {
                                            this.focus_draft.choices[index] = choice;
                                            dcx.notify();
                                        }
                                    }))
                                    .child(i18n(name))
                            },
                        ),
                    ))
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let mut rows = controls.into_iter();
        div().relative().flex_1().min_h_0().flex().flex_col()
            .child(create_dialog_content().child(create_dialog_scroll_content("focus-settings-scroll")
                .track_scroll(&self.scroll_handle)
                .child(section("Modes"))
                .child(div().flex().flex_col().children(rows.by_ref().take(2)))
                .when(!can_top, |el| el.child(create_form_hint(i18n("Always on top is not supported by this window manager."), &ui)))
                .child(section("Bars"))
                .child(div().flex().flex_col().children(rows.by_ref().take(3)))
                .child(section("Panes"))
                .child(div().flex().flex_col().children(rows))
                .child(div().mt(px(12.0)).p(px(10.0)).border_1().border_color(to_hsla(ui.line_soft)).text_size(term_ui::ui_text_size(11.0)).text_color(to_hsla(ui.muted)).child(i18n("Leave Focus Mode with Ctrl+Shift+F. When the menu bar is hidden, move the mouse to the top edge to reveal it.")))
                .child({ let checkbox = create_checkbox("focus-show-dialog", options.show_dialog, i18n("Show this dialog when focus mode starts"), &ui).relative();
                    #[cfg(test)] let checkbox = checkbox.child(focus_probe(self.focus_probes.clone(), (12, 0)));
                    checkbox.on_click(cx.listener(|this, _, _, dcx| { this.focus_draft.show_dialog = !this.focus_draft.show_dialog; dcx.notify(); })) })
            ).child(self.render_dialog_scrollbar(&ui, cx)))
            .child(create_dialog_footer(&ui)
                .child({ let button = create_dialog_secondary_button("focus-cancel", &ui).relative();
                    #[cfg(test)] let button = button.child(focus_probe(self.focus_probes.clone(), (11, 0)));
                    button.on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx))).child(i18n("Cancel")) })
                .child({ let button = create_dialog_primary_button("focus-enter", &ui).relative();
                    #[cfg(test)] let button = button.child(focus_probe(self.focus_probes.clone(), (10, 0)));
                    button.on_click(cx.listener(|this, _, window, dcx| {
                    let options = this.focus_draft.clone();
                    let main = this.workbench.read(dcx).main_window_handle;
                    this.close_self(window, dcx);
                    if let Some(main) = main {
                        dcx.defer(move |app| { let _ = main.update(app, |wb, window, cx| { wb.focus_options = options; wb.enter_focus_mode(window, cx); wb.persist_workspaces(cx); }); });
                    }
                })).child(i18n("Enter focus mode")) }) )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_preserve_or_override_and_defaults_round_trip() {
        for old in [false, true] {
            assert_eq!(FocusChoice::Preserve.apply(old), old);
            assert!(FocusChoice::Show.apply(old));
            assert!(!FocusChoice::Hide.apply(old));
        }
        let settings = FocusOptions::default();
        assert_eq!(settings.choices[0], FocusChoice::Show);
        assert!(
            settings.choices[1..]
                .iter()
                .all(|x| *x == FocusChoice::Preserve)
        );
        assert!(settings.show_dialog);
        let decoded: FocusOptions =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(decoded.choices, settings.choices);
        assert!(decoded.show_dialog);
        let legacy: FocusOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.choices, settings.choices);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X11 with Openbox, real PTY and writable HOME"]
    fn focus_dialog_controls_fullscreen_above_layout_and_recovery() {
        use gpui::InputEvent;
        use std::sync::{Arc, Mutex};
        let result = Arc::new(Mutex::new(None::<Result<(), String>>));
        let output = result.clone();
        crate::desktop_application().run(move |app| {
            let main = app
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(40.0), px(40.0)),
                            size(px(1100.0), px(720.0)),
                        ))),
                        show: true,
                        ..Default::default()
                    },
                    |window, cx| {
                        let entity = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                        entity.update(cx, |wb, cx| wb.observe_popup_parent(window, cx));
                        entity
                    },
                )
                .unwrap();
            app.spawn(async move |app| {
                let mut phase = 0usize;
                let mut clicks = 0usize;
                let mut checkbox_scroll_ticks = 0usize;
                let selection = [
                    (1, 0),
                    (2, 1),
                    (3, 1),
                    (4, 1),
                    (5, 0),
                    (6, 1),
                    (9, 0),
                    (12, 0),
                    (10, 0),
                ];
                let mut before: Option<(WorkbenchLayoutState, DockWorkspacePanes)> = None;
                let mut outcome = Err("timed out".to_owned());
                for _ in 0..300 {
                    app.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    if phase == 1 || phase == 6 {
                        let cancel_selection = [(2, 0), (11, 0)];
                        let current = if phase == 1 {
                            &selection[..]
                        } else {
                            &cancel_selection[..]
                        };
                        let dialog = main.update(app, |wb, _, _| wb.dialog_state.dialog_window).ok().flatten();
                        let Some((ActiveModal::FocusMode, dialog)) = dialog else {
                            continue;
                        };
                        // On a shorter (non-maximized) window the trailing
                        // "show this dialog" checkbox hides below the fold, under
                        // the footer. Scroll the content to the bottom, then aim
                        // the click at the checkbox's scrolled (visual) position.
                        if current[clicks] == (12, 0) {
                            let (offset_y, max_y) = dialog
                                .update(app, |dlg, _, _| {
                                    (
                                        dlg.scroll_handle.offset().y,
                                        dlg.scroll_handle.max_offset().y,
                                    )
                                })
                                .unwrap_or((px(0.0), px(0.0)));
                            if max_y > px(0.0)
                                && offset_y > -max_y + px(1.0)
                                && checkbox_scroll_ticks < 40
                            {
                                checkbox_scroll_ticks += 1;
                                let _ = app.update_window(dialog.into(), |_, window, cx| {
                                    window.dispatch_event(
                                        gpui::ScrollEvent {
                                            position: point(px(288.0), px(400.0)),
                                            delta: gpui::ScrollDelta::Lines(point(0.0, -3.0)),
                                            ..Default::default()
                                        }
                                        .to_platform_input(),
                                        cx,
                                    );
                                });
                                continue;
                            }
                        }
                        let target = dialog
                            .update(app, |dlg, window, _| {
                                let bounds =
                                    dlg.focus_probes.borrow().get(&current[clicks]).copied();
                                bounds.map(|b| (b.center(), window.viewport_size(), b))
                            })
                            .ok()
                            .flatten();
                        let Some((pos, viewport, bounds)) = target else {
                            continue;
                        };
                        // Probe bounds already track the scroll offset; click them as-is.

                        if bounds.origin.x < px(0.0)
                            || bounds.origin.y < px(0.0)
                            || bounds.right() > viewport.width
                            || bounds.bottom() > viewport.height
                        {
                            outcome = Err(format!(
                                "focus control {:?} is clipped: {bounds:?} / {viewport:?}",
                                selection[clicks]
                            ));
                            break;
                        }
                        let r = app.update_window(dialog.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: pos,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseDownEvent {
                                    button: MouseButton::Left,
                                    position: pos,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                            window.dispatch_event(
                                MouseUpEvent {
                                    button: MouseButton::Left,
                                    position: pos,
                                    click_count: 1,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        clicks += 1;
                        if clicks == current.len() {
                            phase = if phase == 1 { 2 } else { 7 };
                        }
                        continue;
                    }
                    if phase == 20 || phase == 22 {
                        let pos = if phase == 20 {
                            point(px(100.0), px(1.0))
                        } else {
                            point(px(100.0), px(160.0))
                        };
                        let r = app.update_window(main.into(), |_, window, cx| {
                            window.dispatch_event(
                                MouseMoveEvent {
                                    position: pos,
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                        if let Err(e) = r {
                            outcome = Err(e.to_string());
                            break;
                        }
                        phase += 1;
                        continue;
                    }
                    let result = main.update(app, |wb, window, cx| -> Result<bool, String> {
                        match phase {
                            0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                                if x11_above(window, None).is_none() {
                                    return Err(
                                        "test window manager lacks _NET_WM_STATE_ABOVE".into()
                                    );
                                }
                                before = Some((wb.layout.clone(), wb.dock_panes.clone()));
                                wb.toggle_focus_mode(window, cx);
                                phase = 1;
                            }
                            2 if wb.layout.focus_mode
                                && window.is_fullscreen()
                                && x11_above(window, None) == Some(true) =>
                            {
                                if wb.layout.menu_bar_visible
                                    || wb.layout.terminal_toolbar_visible
                                    || wb.layout.status_bar_visible
                                    || wb.dock_panes.find_view(DockPanelView::Filer).is_some()
                                    || !wb.is_dock_view_visible(DockPanelView::Explorer)
                                    || !wb.is_dock_view_visible(DockPanelView::Monitor)
                                    || wb.dock_panes.left.iter().any(|p| p.open_tabs.is_empty())
                                    || wb.focus_options.show_dialog
                                {
                                    return Err(format!(
                                        "focus choices did not apply: menu={} toolbar={} status={} filer={} explorer={} monitor={} empty_left={} show_dialog={} choices={:?}",
                                        wb.layout.menu_bar_visible,
                                        wb.layout.terminal_toolbar_visible,
                                        wb.layout.status_bar_visible,
                                        wb.dock_panes.find_view(DockPanelView::Filer).is_some(),
                                        wb.is_dock_view_visible(DockPanelView::Explorer),
                                        wb.is_dock_view_visible(DockPanelView::Monitor),
                                        wb.dock_panes.left.iter().any(|p| p.open_tabs.is_empty()),
                                        wb.focus_options.show_dialog,
                                        wb.focus_options.choices,
                                    ));
                                }
                                wb.persist_workspaces(cx);
                                let raw = std::fs::read(Workbench::persistence_path().unwrap())
                                    .map_err(|e| e.to_string())?;
                                let saved: SavedWorkspaces =
                                    serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
                                let settings_raw = std::fs::read(
                                    Workbench::settings_path().ok_or("missing settings path")?,
                                )
                                .map_err(|e| e.to_string())?;
                                let settings: SavedSettings = serde_json::from_slice(&settings_raw)
                                    .map_err(|e| e.to_string())?;
                                let saved_ws = &saved.windows[saved.current_window];
                                let (old, dock) = before.as_ref().unwrap();
                                if saved_ws.layout.focus_mode
                                    || saved_ws.layout.menu_bar_visible != old.menu_bar_visible
                                    || &saved_ws.dock_panes != dock
                                    || settings.focus_options.show_dialog
                                    || saved.main_window_size.is_none_or(|size| {
                                        size.width > 1200.0 || size.height > 800.0
                                    })
                                {
                                    return Err(
                                        "active focus mode corrupted persisted normal layout"
                                            .into(),
                                    );
                                }
                                phase = 20;
                            }
                            21 => {
                                if !wb.menu_state.focus_menu_revealed {
                                    return Err("hidden menu did not reveal at top edge".into());
                                }
                                phase = 22;
                            }
                            23 => {
                                if wb.menu_state.focus_menu_revealed {
                                    return Err(
                                        "hidden menu did not disappear after leaving edge".into()
                                    );
                                }
                                wb.toggle_focus_mode(window, cx);
                                phase = 3;
                            }
                            3 if !window.is_fullscreen()
                                && x11_above(window, None) == Some(false) =>
                            {
                                let (old, dock) = before.as_ref().unwrap();
                                if wb.layout.focus_mode
                                    || wb.layout.menu_bar_visible != old.menu_bar_visible
                                    || wb.layout.status_bar_visible != old.status_bar_visible
                                    || &wb.dock_panes != dock
                                {
                                    return Err("exit did not restore normal layout".into());
                                }
                                wb.toggle_focus_mode(window, cx);
                                if wb.dialog_state.dialog_window.is_some() {
                                    return Err(
                                        "unchecked show-dialog still opened a dialog".into()
                                    );
                                }
                                phase = 4;
                            }
                            4 if wb.layout.focus_mode && window.is_fullscreen() => {
                                wb.toggle_focus_mode(window, cx);
                                phase = 5;
                            }
                            5 if !window.is_fullscreen()
                                && x11_above(window, None) == Some(false) =>
                            {
                                wb.open_focus_settings(window, cx);
                                clicks = 0;
                                phase = 6;
                            }
                            7 if wb.dialog_state.dialog_window.is_none() => {
                                if wb.layout.focus_mode
                                    || wb.focus_options.choices[2] != FocusChoice::Hide
                                {
                                    return Err(
                                        "cancel applied a draft or entered focus mode".into()
                                    );
                                }
                                window.toggle_fullscreen();
                                let _ = x11_above(window, Some(true));
                                phase = 8;
                            }
                            8 if window.is_fullscreen()
                                && x11_above(window, None) == Some(true) =>
                            {
                                wb.focus_options.choices = [FocusChoice::Preserve; 10];
                                wb.focus_options.choices[0] = FocusChoice::Hide;
                                wb.focus_options.choices[1] = FocusChoice::Hide;
                                wb.enter_focus_mode(window, cx);
                                phase = 9;
                            }
                            9 if !window.is_fullscreen()
                                && x11_above(window, None) == Some(false) =>
                            {
                                wb.exit_focus_mode(window, cx);
                                phase = 10;
                            }
                            10 if window.is_fullscreen()
                                && x11_above(window, None) == Some(true) =>
                            {
                                window.toggle_fullscreen();
                                let _ = x11_above(window, Some(false));
                                phase = 11;
                            }
                            11 if !window.is_fullscreen()
                                && x11_above(window, None) == Some(false) =>
                            {
                                return Ok(true);
                            }
                            _ => {}
                        }
                        Ok(false)
                    });
                    match result {
                        Ok(Ok(true)) => {
                            outcome = Ok(());
                            break;
                        }
                        Ok(Ok(false)) => {}
                        Ok(Err(e)) => {
                            outcome = Err(e);
                            break;
                        }
                        Err(e) => {
                            outcome = Err(e.to_string());
                            break;
                        }
                    }
                }
                if let Err(e) = &outcome {
                    eprintln!("focus GUI phase {phase}, clicks {clicks}: {e}");
                }
                *output.lock().unwrap() = Some(outcome);
                app.update(|app| app.quit());
            })
            .detach();
        });
        result
            .lock()
            .unwrap()
            .take()
            .expect("GUI result")
            .expect("focus mode GUI test");
    }
}
