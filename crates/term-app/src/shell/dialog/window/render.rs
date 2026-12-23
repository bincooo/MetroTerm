//! 对话框窗口的渲染辅助：数字输入、命令面板、滚动条与弹层。

use super::*;

impl MetroDialogWindow {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_dialog_number_input(
        &self,
        focus: CaretFocus,
        id_base: &'static str,
        width_px: f32,
        height_px: f32,
        value_text: String,
        unit_suffix: Option<&'static str>,
        at_min: bool,
        at_max: bool,
        is_focused: bool,
        ui: &UiTokens,
        on_step: impl Fn(&mut Workbench, i32, &mut Context<Workbench>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let on_step = Rc::new(on_step);
        let step_up = on_step.clone();
        let step_dn = on_step.clone();
        let step_wheel = on_step;
        #[cfg(test)]
        let scrollback_probe = self.scrollback_number_bounds.clone();

        let wb = self.workbench.read(cx);
        let (value_before, value_after, value_selected) =
            wb.number_display_parts(id_base, value_text, is_focused);
        let field_focused = wb.field_focused(focus, ActiveTextInput::NumberField(id_base));
        let caret_visible =
            wb.caret_paintable(focus, ActiveTextInput::NumberField(id_base), value_selected);
        let hover_part = self
            .hovered_stepper
            .and_then(|(id, part)| (id == id_base).then_some(part));
        let box_hovered = hover_part.is_some();
        let up_hovered = hover_part == Some(StepperHoverPart::Up) && !at_max;
        let dn_hovered = hover_part == Some(StepperHoverPart::Down) && !at_min;

        let dark = self.workbench.read(cx).layout.theme_mode == MetroThemeMode::Dark;
        let colors = term_ui::number_stepper_colors(ui, dark, is_focused, box_hovered);
        let line_col = colors.line;
        let focus_col = colors.focus;
        let bg_col = colors.background;
        let hover_bg = colors.hover_background;
        let btn_hover_bg = colors.button_hover_background;
        let text_col = colors.text;
        let up_col = to_hsla(term_ui::number_stepper_arrow_color(
            ui,
            dark,
            at_max,
            is_focused,
            box_hovered,
            up_hovered,
        ));
        let dn_col = to_hsla(term_ui::number_stepper_arrow_color(
            ui,
            dark,
            at_min,
            is_focused,
            box_hovered,
            dn_hovered,
        ));

        create_number_field(
            SharedString::from(format!("dlg-{id_base}-box")),
            width_px,
            height_px,
            bg_col,
            if is_focused || box_hovered {
                focus_col
            } else {
                line_col
            },
            focus_col,
            hover_bg,
        )
        .relative()
        .when(cfg!(test) && id_base == "pref-scrollback", |el| {
            #[cfg(test)]
            {
                el.child(settings_button_probe(scrollback_probe))
            }
            #[cfg(not(test))]
            {
                el
            }
        })
        .on_hover(cx.listener(move |this, hovered: &bool, _, dcx| {
            if *hovered {
                if this.hovered_stepper.map(|(i, _)| i) != Some(id_base) {
                    this.hovered_stepper = Some((id_base, StepperHoverPart::Box));
                    dcx.notify();
                }
            } else if this.hovered_stepper.map(|(i, _)| i) == Some(id_base) {
                this.hovered_stepper = None;
                dcx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, window, dcx| {
            window.focus(&this.focus_handle, dcx);
            this.workbench.update(dcx, |wb, wcx| {
                wb.start_number_edit(id_base, wcx);
                wcx.notify();
            });
        }))
        .on_scroll(cx.listener(move |this, ev: &ScrollEvent, window, dcx| {
            // A wheel over an unfocused field belongs to its scrollable parent.
            if this.workbench.read(dcx).active_input != ActiveTextInput::NumberField(id_base)
                || !this.focus_handle.is_focused(window)
                || !window.is_window_active()
            {
                return;
            }
            let raw_y = match ev.delta {
                ScrollDelta::Lines(pt) => pt.y,
                ScrollDelta::Pixels(pt) => pt.y / px(18.0),
            };
            if raw_y.abs() >= 0.05 {
                let mult = if ev.modifiers.shift { 10 } else { 1 };
                let delta = if raw_y > 0.0 { mult } else { -mult };
                let cb = step_wheel.clone();
                this.workbench.update(dcx, |wb, wcx| {
                    wb.commit_number_edit(wcx);
                    cb(wb, delta, wcx);
                    wb.start_number_edit(id_base, wcx);
                });
            }
            dcx.stop_propagation();
        }))
        .child(
            create_number_value_area()
                .child(
                    div()
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(self.workbench.read(cx).interactive_edit_value(
                            ActiveTextInput::NumberField(id_base),
                            format!("{}{}", value_before, value_after),
                            0,
                            term_ui::render_number_value(
                                value_before,
                                value_after,
                                term_ui::visible_selection(
                                    field_focused,
                                    focus.window_active,
                                    value_selected,
                                ),
                                caret_visible,
                                text_col,
                                to_hsla(ui.caret),
                                to_hsla(ui.control_focus),
                            ),
                            self.workbench.clone(),
                            self.focus_handle.clone(),
                        )),
                )
                .when_some(unit_suffix, |el, u| {
                    el.child(
                        div()
                            .text_size(term_ui::ui_text_size(11.0))
                            .text_color(to_hsla(ui.muted))
                            .child(u),
                    )
                }),
        )
        .child(
            create_number_stepper(
                if dark { 16.0 } else { 17.0 },
                line_col,
                if dark {
                    gpui::transparent_black()
                } else {
                    to_hsla(ui.control_hover)
                },
            )
            .child(
                create_number_step(SharedString::from(format!("dlg-{id_base}-up")))
                    .when(!at_max, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(btn_hover_bg))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, dcx| {
                                this.hovered_stepper = Some((
                                    id_base,
                                    if *hovered {
                                        StepperHoverPart::Up
                                    } else {
                                        StepperHoverPart::Box
                                    },
                                ));
                                dcx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, dcx| {
                                    window.focus(&this.focus_handle, dcx);
                                    let mult = if ev.modifiers.shift { 10 } else { 1 };
                                    let cb = step_up.clone();
                                    this.workbench.update(dcx, |wb, wcx| {
                                        wb.commit_number_edit(wcx);
                                        cb(wb, mult, wcx);
                                        wb.start_number_edit(id_base, wcx);
                                    });
                                    dcx.stop_propagation();
                                }),
                            )
                    })
                    .child(create_icon(IconName::StepperUp, 9.0, up_col)),
            )
            .child(div().w_full().h(px(1.0)).bg(line_col))
            .child(
                create_number_step(SharedString::from(format!("dlg-{id_base}-dn")))
                    .when(!at_min, |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(btn_hover_bg))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, dcx| {
                                this.hovered_stepper = Some((
                                    id_base,
                                    if *hovered {
                                        StepperHoverPart::Down
                                    } else {
                                        StepperHoverPart::Box
                                    },
                                ));
                                dcx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, dcx| {
                                    window.focus(&this.focus_handle, dcx);
                                    let mult = if ev.modifiers.shift { -10 } else { -1 };
                                    let cb = step_dn.clone();
                                    this.workbench.update(dcx, |wb, wcx| {
                                        wb.commit_number_edit(wcx);
                                        cb(wb, mult, wcx);
                                        wb.start_number_edit(id_base, wcx);
                                    });
                                    dcx.stop_propagation();
                                }),
                            )
                    })
                    .child(create_icon(IconName::StepperDown, 9.0, dn_col)),
            ),
        )
    }

    pub(in crate::shell) fn render_command_palette_body(
        &self,
        focus: CaretFocus,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let wb = self.workbench.read(cx);
        let ui = wb.theme.ui;
        let query_raw = wb.palette_query.clone();
        let q = query_raw.to_lowercase();
        let is_search_focused = wb.active_input == ActiveTextInput::PaletteSearch;
        let commands = Self::palette_commands(wb, &*cx);

        create_dialog_body()
            .child(
                create_dialog_content()
                    .child(
                        create_dialog_scroll_content("dlg-palette-scroll")
                            .track_scroll(&self.scroll_handle)
                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                            .gap(px(4.0))
                            .child(
                                create_form_field(
                                    div()
                                        .id("palette-search-input")
                                        .relative()
                                        .when(is_search_focused, |el| {
                                            el.child(ime::anchor(
                                                cx.entity(),
                                                self.focus_handle.clone(),
                                            ))
                                        })
                                        .h(px(METRO_COMPACT_FORM_HEIGHT))
                                        .flex_shrink_0()
                                        .px(px(8.0)),
                                    &ui,
                                    is_search_focused,
                                )
                                .cursor_text()
                                .flex()
                                .items_center()
                                .text_size(term_ui::ui_text_size(12.0))
                                .text_color(to_hsla(ui.ink))
                                .on_click(cx.listener(|this, _, window, dcx| {
                                    window.focus(&this.focus_handle, dcx);
                                    this.workbench.update(dcx, |wb, wcx| {
                                        wb.commit_number_edit(wcx);
                                        wb.active_input = ActiveTextInput::PaletteSearch;
                                        wb.edit_field = ActiveTextInput::None;
                                        wb.reset_caret();
                                        wcx.notify();
                                    });
                                }))
                                .child(div().mr(px(METRO_INPUT_ICON_GAP)).child(create_icon(
                                    IconName::Search,
                                    14.0,
                                    to_hsla(ui.muted),
                                )))
                                .child(wb.interactive_edit_value(
                                    ActiveTextInput::PaletteSearch,
                                    query_raw.clone(),
                                    0,
                                    wb.edit_value_view(
                                        focus,
                                        ActiveTextInput::PaletteSearch,
                                        &query_raw,
                                        if query_raw.is_empty() && !is_search_focused {
                                            "输入命令名称检索…"
                                        } else {
                                            &query_raw
                                        },
                                    ),
                                    self.workbench.clone(),
                                    self.focus_handle.clone(),
                                )),
                            )
                            .children(
                                commands
                                    .into_iter()
                                    .filter(|command| {
                                        q.is_empty() || command.keywords.to_lowercase().contains(&q)
                                    })
                                    .map(|command| {
                                        let title = command.title;
                                        let shortcut = command.shortcut;
                                        let code = command.code;
                                        let disabled = command.disabled;
                                        div()
                                            .id(("pal-item", usize::from(code)))
                                            .h(px(25.0))
                                            .flex_shrink_0()
                                            .px(px(8.0))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .hover(move |s| s.bg(to_hsla(ui.menu_hover)))
                                            .when(disabled, |el| el.opacity(0.5))
                                            .when(!disabled, |el| el.cursor_pointer())
                                            .on_click(cx.listener(move |this, _, window, dcx| {
                                                if !disabled {
                                                    this.run_palette_command(code, window, dcx);
                                                }
                                            }))
                                            .child(
                                                div()
                                                    .text_size(term_ui::ui_text_size(12.0))
                                                    .text_color(to_hsla(ui.ink))
                                                    .child(title),
                                            )
                                            .child(
                                                div()
                                                    .text_size(term_ui::ui_text_size(11.0))
                                                    .text_color(to_hsla(ui.muted))
                                                    .child(shortcut),
                                            )
                                    }),
                            ),
                    )
                    .child(self.render_dialog_scrollbar(&ui, cx)),
            )
            .child(
                create_dialog_footer(&ui).child(
                    create_dialog_secondary_button("palette-close", &ui)
                        .on_click(cx.listener(|this, _, window, dcx| this.close_self(window, dcx)))
                        .child(i18n("Close")),
                ),
            )
    }

    /// Close every dropdown owned by this dialog, including the session shell /
    /// folder popup. Returns whether any was open so callers can skip a redraw.
    pub(super) fn close_dialog_select_popups(&mut self) -> bool {
        let mut changed = self.session_popup.take().is_some();
        for open in [
            &mut self.agent_sound_select_open,
            &mut self.terminal_colors_select_open,
            &mut self.tunnel_session_select_open,
            &mut self.auth_method_select_open,
            &mut self.proxy_kind_select_open,
            &mut self.jump_profile_select_open,
            &mut self.jump_auth_select_open,
        ] {
            changed |= std::mem::replace(open, false);
        }
        changed
    }

    /// Dismiss every select / dropdown popup owned by this dialog. Called when the
    /// outer scroll container moves so a dropdown never stays anchored to a
    /// trigger that has scrolled away. Mirrors the basic select components.
    pub(crate) fn dismiss_dialog_select_popups(&mut self, cx: &mut Context<Self>) {
        let changed = self.close_dialog_select_popups();
        let workbench_changed = self.workbench.update(cx, |wb, wcx| {
            let changed = wb.font_select_open || wb.ui_font_select_open || wb.log_level_open;
            if changed {
                wb.font_select_open = false;
                wb.ui_font_select_open = false;
                wb.log_level_open = false;
                wcx.notify();
            }
            changed
        });
        if changed || workbench_changed {
            cx.notify();
        }
    }

    pub(in crate::shell) fn render_dialog_scrollbar(
        &self,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let handle = self.scroll_handle.clone();
        let paint_handle = handle.clone();
        let click_handle = handle.clone();
        let wheel_handle = handle.clone();
        let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let paint_bounds = bounds.clone();
        let thumb_color = to_hsla(if self.settings_scroll_drag.is_some() {
            ui.sb_thumb_active
        } else {
            ui.sb_thumb
        });
        div()
            .absolute()
            .top_0()
            .right(px(2.0))
            .bottom_0()
            .w(px(10.0))
            .child(
                canvas(
                    move |b, _, _| {
                        paint_bounds.set(Some(b));
                        (
                            paint_handle.offset().y / px(1.0),
                            paint_handle.max_offset().y / px(1.0),
                        )
                    },
                    move |bounds: Bounds<Pixels>,
                          (offset, maximum): (f32, f32),
                          window: &mut Window,
                          _| {
                        if maximum <= 1.0 {
                            return;
                        }
                        let geometry = create_scrollbar_geometry(
                            bounds.size.height / px(1.0),
                            maximum,
                            offset,
                        );
                        let thumb = geometry.thumb_size;
                        let y = geometry.thumb_start;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.origin.x + px(2.0), bounds.origin.y + px(y)),
                                size(px(6.0), px(thumb)),
                            ),
                            thumb_color,
                        ));
                    },
                )
                .size_full(),
            )
            .child(
                div()
                    .id("settings-scrollbar")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                        Workbench::apply_vertical_wheel_to_handle(&wheel_handle, ev);
                        this.dismiss_dialog_select_popups(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let maximum = click_handle.max_offset().y / px(1.0);
                            let Some(b) = bounds.get() else {
                                return;
                            };
                            if maximum <= 1.0 {
                                return;
                            }
                            let offset = click_handle.offset().y / px(1.0);
                            let geometry =
                                create_scrollbar_geometry(b.size.height / px(1.0), maximum, offset);
                            let thumb = geometry.thumb_size;
                            let travel = geometry.travel.max(1.0);
                            let top = geometry.thumb_start;
                            let relative_y = (ev.position.y - b.origin.y) / px(1.0);
                            let start = if relative_y >= top && relative_y <= top + thumb {
                                offset
                            } else {
                                let next = -((relative_y - thumb * 0.5 - geometry.inset) / travel)
                                    .clamp(0.0, 1.0)
                                    * maximum;
                                click_handle.set_offset(point(click_handle.offset().x, px(next)));
                                next
                            };
                            this.settings_scroll_drag =
                                Some((ev.position.y / px(1.0), start, travel));
                            this.dismiss_dialog_select_popups(cx);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            )
    }
}
