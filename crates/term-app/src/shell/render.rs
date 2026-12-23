use super::*;

/// Window measurements captured at render time for pointer dragging.
#[derive(Clone, Copy)]
struct DragFrame {
    metrics: term_theme::MetroMetrics,
    chrome_height: f32,
    left: f32,
    top: f32,
    top_h: f32,
    win_w: f32,
    win_h: f32,
    status_h: f32,
}

impl Focusable for Workbench {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = CaretFocus::new(&self.focus_handle, window);
        self.update_agent_viewed(window.is_window_active(), window.is_visible(), cx);
        if cfg!(target_os = "linux") && self.requested_decorations != Some(self.native_titlebar) {
            self.requested_decorations = Some(self.native_titlebar);
            window.request_decorations(if self.native_titlebar {
                WindowDecorations::Server
            } else {
                WindowDecorations::Client
            });
        }
        self.native_decorations_active =
            cfg!(target_os = "linux") && matches!(window.window_decorations(), Decorations::Server);
        if self.native_decorations_active {
            let title = self
                .tabs
                .get(self.active_tab_idx)
                .map(|tab| format!("{} — {}", tab.title, tab.profile.host))
                .unwrap_or_else(|| "MetroTerm".to_owned());
            if self.native_window_title != title {
                window.set_window_title(&title);
                self.native_window_title = title;
            }
        }
        if let Some(view) = self.lock_state.lock_view {
            return self
                .render_lock_window(view, window, focus, cx)
                .into_any_element();
        }
        let (mono_family, _) = resolve_monospace_font(window);
        self.mono_font_family = mono_family;
        let explorer_dialog_open = self.explorer_panel.read(cx).dialog_open();
        let files_operation_open = self.files_operation_overlay_open(cx);
        // An asynchronously surfaced SSH password prompt must take keyboard
        // focus so its field paints a caret and receives typing; otherwise the
        // stale-input cleanup below would drop it on the next frame.
        if self.ssh_password_prompt.is_some()
            && self.lock_state.lock_view.is_none()
            && self.layout.active_modal.is_none()
            && self.dialog_state.dialog_window.is_none()
            && !self.focus_handle.is_focused(window)
        {
            window.focus(&self.focus_handle, cx);
        }
        let focus = CaretFocus::new(&self.focus_handle, window);
        // Ensure clicking into any terminal or panel releases workbench input capture
        if !self.focus_handle.is_focused(window) {
            self.clear_stale_input_when_unowned(cx);
        }
        // Keep active terminal cursor blinking smoothly whenever no modal/text input is capturing keyboard
        let blink_allowed = self.cursor_blink
            && self.active_input == ActiveTextInput::None
            && !self.sender_panel.read(cx).has_active_input()
            && self.layout.active_modal.is_none()
            && self.ssh_prompt.is_none()
            && self.ssh_password_prompt.is_none();
        let active_idx = self.active_tab_idx;
        for (idx, tab) in self.tabs.iter().enumerate() {
            let should_blink = idx == active_idx && blink_allowed;
            if tab.primary_view.read(cx).active_for_blink != should_blink {
                tab.primary_view.update(cx, |v, _| {
                    v.active_for_blink = should_blink;
                });
            }
        }

        let desired_opacity = if self.layout.active_modal == Some(ActiveModal::Settings) {
            self.preferences_draft.window_opacity
        } else {
            self.window_opacity
        }
        .clamp(opacity::MIN_WINDOW_OPACITY, opacity::MAX_WINDOW_OPACITY);
        if self.window_opacity_supported && self.applied_window_opacity != Some(desired_opacity) {
            match opacity::apply(window, desired_opacity) {
                Ok(()) => self.applied_window_opacity = Some(desired_opacity),
                Err(error) => {
                    log::warn!("Failed to apply window opacity: {error}");
                    self.applied_window_opacity = Some(desired_opacity);
                }
            }
        }
        let ui = self.theme.ui;
        let m = self.theme.metrics;
        self.last_window_bounds = Some(window.window_bounds().get_bounds());
        let win_bounds = window.bounds();
        // Shadows occupy transparent client-side margins. Keep all workbench geometry
        // in content-local coordinates, while GPUI events and anchors are window-local.
        let (left, right, top, bottom) = apply_shadow_margins(window, WINDOW_SHADOW_INSET);
        let win_w: f32 = (win_bounds.size.width / px(1.0) - left - right).max(1.0);
        let win_h: f32 = (win_bounds.size.height / px(1.0) - top - bottom).max(1.0);
        let chrome_height = if self.native_decorations_active
            || (self.layout.focus_mode && window.is_fullscreen())
        {
            0.0
        } else {
            m.window_chrome_height
        };
        let menu_visible = self.layout.menu_bar_visible || self.menu_state.focus_menu_revealed;
        let top_h = chrome_height + if menu_visible { m.menu_bar_height } else { 0.0 };
        let status_h = if self.layout.status_bar_visible {
            m.status_bar_height
        } else {
            0.0
        };
        let body_h = (win_h - top_h - status_h).max(240.0);
        let show_panels = !self.layout.terminal_fullscreen;
        let mut effective_layout = self.layout.clone();
        effective_layout.menu_bar_visible = menu_visible;
        let actual_geom = effective_layout.solve_geometry_with_chrome(win_w, win_h, chrome_height);

        let top_menu_widths = Self::top_menu_widths(window);
        let content = div()
            .id("metro-workbench-root")
            .key_context("Workbench")
            .track_focus(&self.focus_handle)
            .font_family(Self::ui_font_family(window))
            .text_color(to_hsla(ui.ink))
            .text_size(px(m.ui_font_size))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.clear_stale_input(cx) {
                        cx.notify();
                    }
                }),
            )
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if this.dialog_state.dialog_window.is_some()
                    || this.dialog_state.native_confirmation_open
                {
                    this.activate_top_dialog(cx);
                    cx.stop_propagation();
                    return;
                }
                // Clicking Workbench chrome takes focus so a focused terminal
                // or dock panel blurs; a clicked panel/terminal overrides this
                // with its own focus during the capture phase.
                window.focus(&this.focus_handle, cx);
                if ev.button == MouseButton::Left {
                    // Blur any focused input on pointer-down: a clicked input
                    // reactivates itself from its own handler, while clicks on
                    // chrome or panel backgrounds leave it unfocused.
                    let cleared_input = this.clear_stale_input(cx);
                    let cleared_panels = this.clear_dock_panel_fields(cx);
                    if cleared_input || cleared_panels {
                        cx.notify();
                    }
                }
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.dialog_state.native_confirmation_open
                    || this.dialog_state.dialog_window.is_some()
                {
                    cx.stop_propagation();
                } else if matches!(this.dialog_state.window_dialog, Some(WindowDialog::Exit)) {
                    match ev.keystroke.key.as_str() {
                        "escape" => this.cancel_window_dialog(window, cx),
                        "enter" | "return" => this.submit_window_dialog(window, cx),
                        _ => {}
                    }
                    cx.stop_propagation();
                } else if this.ssh_password_prompt.is_some() && this.lock_state.lock_view.is_none()
                {
                    match ev.keystroke.key.as_str() {
                        "escape" => this.respond_ssh_password(false, window, cx),
                        "enter" | "return" => this.respond_ssh_password(true, window, cx),
                        _ => {
                            this.active_input = ActiveTextInput::SshPassword;
                            this.edit_field_key(&ev.keystroke, cx);
                        }
                    }
                    cx.stop_propagation();
                } else if this.ssh_prompt.is_some() && this.lock_state.lock_view.is_none() {
                    if ev.keystroke.key == "escape" {
                        this.respond_ssh_prompt(false, window, cx);
                    }
                    cx.stop_propagation();
                } else if this.active_popover == Some(FloatingPopover::MonitorProcessContext)
                    && ev.keystroke.key == "delete"
                    && !ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.alt
                    && !ev.keystroke.modifiers.platform
                {
                    let action = if ev.keystroke.modifiers.shift {
                        MonitorProcessAction::Kill
                    } else {
                        MonitorProcessAction::Terminate
                    };
                    this.monitor_process_action(action, window, cx);
                    cx.stop_propagation();
                } else if this.handle_workspace_key(&ev.keystroke, window, cx, false) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(Self::handle_text_input_key))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, _, _| {
                    if this
                        .tmux_resize_repeat
                        .as_ref()
                        .is_some_and(|repeat| !repeat.held(&event.modifiers))
                    {
                        this.tmux_resize_repeat = None;
                    }
                },
            ));
        let content = Self::with_workbench_actions(content, cx);
        let drag_frame = DragFrame {
            metrics: m,
            chrome_height,
            left,
            top,
            top_h,
            win_w,
            win_h,
            status_h,
        };
        let content = self
            .with_splitter_drag(content, drag_frame, cx)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(to_hsla(ui.bg))
            .flex()
            .flex_col()
            .when(chrome_height > 0.0, |el| {
                el.child(self.render_window_chrome(window, cx))
            })
            .when(menu_visible, |el| {
                el.child(self.render_menu_bar(top_menu_widths, cx))
            })
            .child(self.render_body_row(&actual_geom, show_panels, body_h, cx))
            // Full-Width Bottom Status Bar (26px)
            .when(self.layout.status_bar_visible, |el| {
                el.child(self.render_status_bar(win_w, cx))
            })
            .when_some(
                self.dialog_state.window_dialog.filter(|d| {
                    !matches!(d, WindowDialog::Exit)
                        && !(self.dialog_state.native_confirmation_open
                            && matches!(d, WindowDialog::Close(_) | WindowDialog::CloseTabs))
                }),
                |el, dialog| el.child(self.render_window_dialog(dialog, focus, cx)),
            )
            .when(
                self.dialog_state.native_confirmation_open
                    && self.dialog_state.window_dialog.is_some(),
                |el| {
                    el.child(
                        div()
                            .id("native-confirmation-shield")
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .bg(gpui::black().opacity(0.25))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()),
                    )
                },
            )
            // Unified Floating Menu Overlay + Click-Outside Dismissal Layer
            .when(self.has_open_popover(), |el| {
                el.child(self.render_floating_popover_layer(
                    &actual_geom,
                    win_w,
                    win_h,
                    left,
                    top,
                    top_menu_widths,
                    window,
                    cx,
                ))
            })
            .when(files_operation_open, |el| {
                let theme = self.theme.clone();
                let status = self.status_message.clone();
                let focus = CaretFocus::new(&self.files_panel.read(cx).focus_handle(), window);
                let overlay = self.files_panel.update(&mut *cx, |panel, pcx| {
                    panel.render_operation_overlay(&theme, &status, focus, pcx)
                });
                el.child(overlay)
            })
            .when(explorer_dialog_open, |el| {
                let theme = self.theme.clone();
                let focus = CaretFocus::new(&self.explorer_panel.read(cx).focus_handle(), window);
                let overlay = self.explorer_panel.update(&mut *cx, |panel, pcx| {
                    panel.render_dialog_overlay(&theme, focus, pcx)
                });
                el.child(overlay)
            })
            .when(self.ssh_prompt.is_some(), |el| {
                el.child(self.render_ssh_prompt(cx))
            })
            .when(self.ssh_password_prompt.is_some(), |el| {
                el.child(self.render_ssh_password_prompt(focus, cx))
            })
            .children(self.exit_dialog_overlay(focus, cx))
            // macOS-style crisp `1px` outer window perimeter border (adapts to Dark / Light / Gold)
            .children(self.window_border_overlay(window))
            .when(
                self.dialog_state.dialog_window.is_some()
                    || self.dialog_state.native_confirmation_open,
                |el| {
                    el.child(
                        div()
                            .id("main-modal-shield")
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .on_scroll(cx.listener(|this, _, _, cx| {
                                this.activate_top_dialog(cx);
                                cx.stop_propagation();
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()),
                    )
                },
            );

        // Unpadded window root: the inset panel sits inside, while the resize
        // handle layer is a sibling measured from the real window edge so its
        // corners cover the transparent shadow margin too.
        Workbench::window_root_with_inset(content, left, right, top, bottom, &ui)
            .children(self.render_client_window_resize_handles(window, show_panels))
            .into_any_element()
    }
}

impl Workbench {
    /// Registers the handlers of the global GPUI actions on the workbench root.
    fn with_workbench_actions(
        root: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        root.on_action(cx.listener(|this, _: &NewLocalShellTab, window, cx| {
            this.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
            if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                let fh = tab.primary_view.read(cx).focus_handle.clone();
                window.focus(&fh, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &OpenNewConnectionModal, _, cx| {
            this.open_modal_window(ActiveModal::NewSession, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleFilerSearch, window, cx| {
            let panel = this.files_panel.clone();
            window.defer(cx, move |window, cx| {
                panel.update(cx, |panel, pcx| {
                    panel.apply_filer_action_with_window(
                        term_files::FilerAction::OpenSearch,
                        window,
                        pcx,
                    );
                });
            });
        }))
        .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
            if let Some(id) = this.tabs.get(this.active_tab_idx).map(|tab| tab.id.clone()) {
                this.request_close_tabs(vec![id], window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ActivateNextTab, window, cx| {
            this.step_pane_tab(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ActivatePrevTab, window, cx| {
            this.step_pane_tab(-1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleLeftPanel, _, cx| {
            this.layout.left_panel_visible = !this.layout.left_panel_visible;
            if this.layout.left_panel_visible && this.dock_panes.left.is_empty() {
                this.dock_panes = DockWorkspacePanes::default();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleRightPanel, _, cx| {
            if this.layout.right_panel_visible {
                this.layout.right_panel_visible = false;
            } else {
                this.open_dock_view_in_zone(DockZone::Right, DockPanelView::Monitor, cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleFooterSender, _, cx| {
            this.layout.footer_sender_visible = !this.layout.footer_sender_visible;
            this.layout.footer_upper_collapsed = false;
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleTerminalFullscreen, _, cx| {
            this.layout.terminal_fullscreen = !this.layout.terminal_fullscreen;
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleFocusMode, window, cx| {
            this.toggle_focus_mode(window, cx);
        }))
        .on_action(cx.listener(|this, _: &CycleTheme, _, cx| {
            let next = this.layout.theme_mode.next();
            this.set_theme_mode(next, cx);
        }))
        .on_action(cx.listener(|this, _: &CycleGutterMode, _, cx| {
            this.cycle_gutter_mode(cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleCommandPalette, _, cx| {
            this.toggle_modal_window(ActiveModal::CommandPalette, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleFindInTerminal, window, cx| {
            if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                tab.primary_view.update(cx, |v, vcx| {
                    v.toggle_find(vcx);
                    if v.find_open {
                        window.focus(&v.focus_handle, vcx);
                    }
                });
            }
        }))
        .on_action(cx.listener(|this, _: &PreviousWindow, window, cx| {
            let idx = (this.current_window + this.windows.len() - 1) % this.windows.len();
            this.switch_window(idx, window, cx);
        }))
        .on_action(cx.listener(|this, _: &NextWindow, window, cx| {
            let idx = (this.current_window + 1) % this.windows.len();
            this.switch_window(idx, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow1, window, cx| {
            this.switch_window(0, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow2, window, cx| {
            this.switch_window(1, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow3, window, cx| {
            this.switch_window(2, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow4, window, cx| {
            this.switch_window(3, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow5, window, cx| {
            this.switch_window(4, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow6, window, cx| {
            this.switch_window(5, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow7, window, cx| {
            this.switch_window(6, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow8, window, cx| {
            this.switch_window(7, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SelectWindow9, window, cx| {
            this.switch_window(8, window, cx);
        }))
        .on_action(cx.listener(|this, _: &IncreaseFontSize, _, cx| {
            this.update_terminal_font_size(1.0, cx);
        }))
        .on_action(cx.listener(|this, _: &DecreaseFontSize, _, cx| {
            this.update_terminal_font_size(-1.0, cx);
        }))
        .on_action(cx.listener(|this, _: &ResetFontSize, _, cx| {
            let delta = this.theme.metrics.terminal_font_size - this.layout.font_size_px;
            this.update_terminal_font_size(delta, cx);
        }))
        .on_action(cx.listener(|this, _: &SendSelectionToSender, _, cx| {
            if let Some(view) = this
                .tabs
                .get(this.active_tab_idx)
                .map(|tab| tab.primary_view.clone())
            {
                this.append_terminal_selection_to_sender(&view, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &SaveSessionAs, _, cx| {
            this.open_save_session_as(cx);
        }))
        .on_action(cx.listener(|this, _: &SaveTerminalSelection, window, cx| {
            this.save_terminal_text(ExportKind::Selection, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SaveTerminalOutput, window, cx| {
            this.save_terminal_text(ExportKind::Retained, window, cx);
        }))
        .on_action(cx.listener(|this, _: &TriggerSenderDispatch, _, cx| {
            this.dispatch_sender(cx);
        }))
        .on_action(cx.listener(|this, _: &QuitApp, window, cx| {
            this.request_exit(window, cx);
        }))
    }

    /// Root mouse handlers for splitter and scrollbar dragging, and the matching cursor.
    fn with_splitter_drag(
        &self,
        root: gpui::Stateful<gpui::Div>,
        frame: DragFrame,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        root.on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
            this.drag_to(ev, frame, cx);
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if this.drag_target.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if this.drag_target.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .when_some(self.drag_target, |el, target| match target {
            DragTarget::LeftWidth | DragTarget::RightWidth => el.cursor_ew_resize(),
            DragTarget::FooterHeight => el.cursor_ns_resize(),
            DragTarget::TerminalSplitResize { vertical, .. } => {
                if vertical {
                    el.cursor_ns_resize()
                } else {
                    el.cursor_ew_resize()
                }
            }
            DragTarget::DockInternalSplit { zone, .. } => {
                if zone == DockZone::Footer {
                    el.cursor_ew_resize()
                } else {
                    el.cursor_ns_resize()
                }
            }
            DragTarget::ScrollbarThumb { .. } => el.cursor_default(),
        })
    }

    /// Applies a pointer move to the focus-mode menu reveal and the active drag,
    /// hiding panels dragged below their minimum size and restoring them at the edge.
    fn drag_to(&mut self, ev: &MouseMoveEvent, frame: DragFrame, cx: &mut Context<Self>) {
        let DragFrame {
            metrics: m,
            chrome_height,
            left,
            top,
            top_h,
            win_w,
            win_h,
            status_h,
        } = frame;

        if self.layout.focus_mode && !self.layout.menu_bar_visible {
            let reveal = ev.position.y < px(chrome_height + m.menu_bar_height + 4.0)
                || self.has_open_popover();
            if reveal != self.menu_state.focus_menu_revealed {
                self.menu_state.focus_menu_revealed = reveal;
                cx.notify();
            }
        }
        if let Some(target) = self.drag_target {
            let raw_x: f32 = ev.position.x / px(1.0);
            let raw_y: f32 = ev.position.y / px(1.0);
            let x = raw_x - left;
            let y = raw_y - top;
            let splitter_half = m.splitter_hairline * 0.5;
            match target {
                DragTarget::TerminalSplitResize {
                    path,
                    vertical,
                    start_pos,
                    span,
                    ratio,
                } => {
                    let current = if vertical { raw_y } else { raw_x };
                    if let Some(tree) = &mut self.terminal_split {
                        tree.set_ratio(path, ratio + (current - start_pos) / span);
                    }
                }
                DragTarget::LeftWidth => {
                    let proposed_w = x - splitter_half;
                    if proposed_w < m.panel_min_width {
                        self.layout.left_panel_visible = false;
                    } else {
                        self.layout.left_panel_visible = true;
                        self.layout.left_width = proposed_w;
                        self.layout.clamp_sizes();
                    }
                }
                DragTarget::RightWidth => {
                    let right_col_x = if self.layout.left_panel_visible {
                        self.layout.left_width + m.splitter_hairline
                    } else {
                        m.splitter_hairline
                    };
                    let right_col_w = (win_w - right_col_x).max(m.panel_min_width);
                    let proposed_w = (win_w - x) - splitter_half;
                    if proposed_w < m.panel_min_width {
                        self.layout.right_panel_visible = false;
                    } else if right_col_w - proposed_w - m.splitter_hairline >= 200.0 {
                        let was_hidden = !self.layout.right_panel_visible;
                        self.layout.right_panel_visible = true;
                        self.layout.right_width = proposed_w;
                        self.layout.clamp_sizes();
                        if was_hidden {
                            self.monitor_activated(cx);
                        }
                    }
                }
                DragTarget::FooterHeight => {
                    let proposed_sender_h = (win_h - status_h - y) - splitter_half;
                    let proposed_upper_h = (y - top_h) - splitter_half;
                    if proposed_sender_h < m.sender_min_height {
                        self.layout.footer_sender_visible = false;
                        self.layout.footer_upper_collapsed = false;
                    } else if proposed_upper_h < m.panel_min_width {
                        self.layout.footer_sender_visible = true;
                        self.layout.footer_upper_collapsed = true;
                    } else {
                        self.layout.footer_sender_visible = true;
                        self.layout.footer_upper_collapsed = false;
                        self.layout.footer_height = proposed_sender_h;
                        self.layout.clamp_sizes();
                    }
                }
                DragTarget::DockInternalSplit {
                    zone,
                    split_idx,
                    start_pos,
                    first_span,
                    second_span,
                } => {
                    let cur = if zone == DockZone::Footer {
                        raw_x
                    } else {
                        raw_y
                    };
                    let delta = cur - start_pos;
                    let pair_total = (first_span + second_span).max(1.0);
                    let next_first = first_span + delta;
                    let next_second = second_span - delta;
                    if next_first < 85.0 {
                        self.dock_panes.close_pane(zone, split_idx);
                        self.drag_target = None;
                    } else if next_second < 85.0 {
                        self.dock_panes.close_pane(zone, split_idx + 1);
                        self.drag_target = None;
                    } else {
                        self.dock_panes.resize_adjacent_pair(
                            zone,
                            split_idx,
                            next_first / pair_total,
                        );
                    }
                }
                DragTarget::ScrollbarThumb { .. } => {
                    self.update_scrollbar_drag(raw_x, raw_y);
                }
            }
            cx.notify();
        }
    }

    /// The row between the menu and status bars: left panel, then the terminal,
    /// right panel and footer sender.
    fn render_body_row(
        &self,
        geom: &WorkbenchGeometry,
        show_panels: bool,
        body_h: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        // Main 4-Zone Body Row: [LeftPanel 340px] | [Right-2/3 Column: (CenterTerminal | RightPanel 280px) / FooterSender]
        div()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_row()
            .when(show_panels && self.layout.left_panel_visible, |el| {
                el.child(self.render_left_panel(body_h, cx))
            })
            .when(show_panels, |el| {
                // Permanent 4px left splitter (`ui.line`): stays docked at left edge when Left Panel is hidden
                el.child(self.render_vertical_splitter(
                    "splitter-left-col",
                    DragTarget::LeftWidth,
                    cx,
                ))
            })
            .child(
                // Middle + Right Column Container (Footer Sender spans across BOTH!)
                div()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .when(
                        !show_panels
                            || !self.layout.footer_sender_visible
                            || !self.layout.footer_upper_collapsed,
                        |el| {
                            el.child(
                                // Upper Row: Center Terminal + permanent 5px Right Handle + Right Panel (280px)
                                div()
                                    .flex_1()
                                    .w_full()
                                    .overflow_hidden()
                                    .flex()
                                    .flex_row()
                                    .child(self.render_center_terminal_panel(cx))
                                    .when(show_panels, |r_el| {
                                        // With the right panel collapsed, the splitter must
                                        // directly abut the window edge (no spacer). The
                                        // resize overlay still reserves the outermost strip.
                                        r_el.child(self.render_vertical_splitter(
                                            "splitter-right-col",
                                            DragTarget::RightWidth,
                                            cx,
                                        ))
                                    })
                                    .when(show_panels && self.layout.right_panel_visible, |r_el| {
                                        r_el.child(
                                            self.render_right_panel(geom.terminal_panel.height, cx),
                                        )
                                    }),
                            )
                        },
                    )
                    .when(show_panels, |el| {
                        // Permanent 4px footer splitter (`ui.line`): stays docked at bottom/top edge when collapsed
                        el.child(self.render_horizontal_splitter(
                            "splitter-footer-row",
                            DragTarget::FooterHeight,
                            cx,
                        ))
                    })
                    .when(show_panels && self.layout.footer_sender_visible, |el| {
                        el.child(self.render_footer_sender_panel(
                            geom.footer_sender_panel.width,
                            geom.footer_sender_panel.height,
                            cx,
                        ))
                    }),
            )
    }
}
