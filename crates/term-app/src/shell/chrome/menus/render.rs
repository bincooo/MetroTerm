//! 菜单行与顶部下拉菜单的 GPUI 渲染。

use super::*;

impl Workbench {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_menu_row_element(
        &self,
        id_prefix: &'static str,
        code: u16,
        icon: Option<IconName>,
        checked: bool,
        label: String,
        shortcut: &'static str,
        submenu: Option<SubMenuId>,
        row_top_y: f32,
        content_top: f32,
        disabled: bool,
        native_parent: Option<WindowHandle<Workbench>>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let ui = &self.theme.ui;
        let is_hovered = !disabled
            && (self.menu_state.hovered_menu_code == Some(code)
                || (submenu.is_some() && self.menu_state.open_submenu.map(|s| s.0) == submenu));
        let hover_bg = to_hsla(Self::top_menu_hover_color(self.layout.theme_mode));
        let row_bg = if is_hovered {
            hover_bg
        } else {
            gpui::transparent_black()
        };
        let label_col = if disabled {
            to_hsla(ui.muted).opacity(0.55)
        } else if is_hovered {
            to_hsla(ui.ink_active)
        } else {
            to_hsla(ui.control_text)
        };
        let icon_col = if disabled {
            to_hsla(ui.muted).opacity(0.45)
        } else if is_hovered {
            to_hsla(ui.ink)
        } else {
            to_hsla(ui.muted)
        };
        let hint_col = if disabled {
            to_hsla(ui.muted).opacity(0.45)
        } else {
            to_hsla(ui.muted)
        };
        // Measure the actual row rather than accumulating layout guesses: borders,
        // scale factors and separators can otherwise shift the child menu.
        let row_bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
        let bounds_probe = row_bounds.clone();
        let hover_bounds = row_bounds.clone();

        create_menu_row((id_prefix, usize::from(code)), row_bg)
            .child(
                canvas(
                    move |bounds, _, _| bounds_probe.set(Some(bounds)),
                    |_, (), _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when(!disabled, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            let prev_code = this.menu_state.hovered_menu_code;
                            this.menu_state.hovered_menu_code = Some(code);
                            let mut changed = prev_code != Some(code);
                            if matches!(id_prefix, "top-menu-item" | "session-menu-item") {
                                let actual_top = hover_bounds.get().map_or(row_top_y, |bounds| {
                                    bounds.origin.y / px(1.0) - content_top
                                });
                                let target_sub =
                                    submenu.map(|s| (s, actual_top - MENU_SUBMENU_RAISE));
                                if this.menu_state.open_submenu != target_sub {
                                    this.menu_state.open_submenu = target_sub;
                                    this.menu_state.native_submenu_generation =
                                        this.menu_state.native_submenu_generation.wrapping_add(1);
                                    if let (Some(parent), Some(sub_id), Some(bounds)) =
                                        (native_parent, submenu, hover_bounds.get())
                                    {
                                        this.show_native_submenu(
                                            sub_id, bounds, window, parent, cx,
                                        );
                                    }
                                    changed = true;
                                }
                            }
                            if changed {
                                cx.notify();
                            }
                        } else if this.menu_state.hovered_menu_code == Some(code) {
                            this.menu_state.hovered_menu_code = None;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(sub_id) = submenu {
                            if this.menu_state.open_submenu.map(|s| s.0) == Some(sub_id) {
                                this.menu_state.open_submenu = None;
                            } else {
                                let actual_top = row_bounds.get().map_or(row_top_y, |bounds| {
                                    bounds.origin.y / px(1.0) - content_top
                                });
                                this.menu_state.open_submenu =
                                    Some((sub_id, actual_top - MENU_SUBMENU_RAISE));
                            }
                            this.menu_state.native_submenu_generation =
                                this.menu_state.native_submenu_generation.wrapping_add(1);
                            if let (Some(parent), Some(bounds)) = (native_parent, row_bounds.get())
                            {
                                if this.menu_state.open_submenu.is_some() {
                                    this.show_native_submenu(sub_id, bounds, window, parent, cx);
                                }
                            }
                            cx.notify();
                        } else if let Some(parent) = native_parent {
                            let generation = this.menu_state.menu_anim_seq;
                            cx.defer(move |app| {
                                let _ = parent.update(app, |wb, parent_window, cx| {
                                    if wb.menu_state.open_menu.is_some()
                                        && wb.menu_state.menu_anim_seq == generation
                                    {
                                        wb.execute_top_menu_code(code, parent_window, cx);
                                    }
                                });
                            });
                        } else {
                            this.execute_top_menu_code(code, window, cx);
                        }
                    }))
            })
            .when(disabled, |el| el.cursor_default())
            .child(
                // Fixed 14×14 left icon / check column so all labels share one exact X axis (`image-5.png`)
                div()
                    .w(px(14.0))
                    .h(px(14.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(icon, |slot, ic| slot.child(create_icon(ic, 14.0, icon_col)))
                    .when(icon.is_none() && checked, |slot| {
                        if (1000..=1031).contains(&code) {
                            slot.child(div().w(px(5.0)).h(px(5.0)).bg(to_hsla(ui.control_focus)))
                        } else {
                            slot.child(create_icon(IconName::Check, 13.0, to_hsla(ui.ink)))
                        }
                    }),
            )
            .child(
                div()
                    .ml(px(8.0))
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(term_ui::ui_text_size(12.0))
                    .text_color(label_col)
                    .child(
                        if (200..206).contains(&code) || (1000..=1031).contains(&code) {
                            label
                        } else {
                            i18n(&label).to_owned()
                        },
                    ),
            )
            .when(!shortcut.is_empty(), |el| {
                el.child(
                    div()
                        .ml(px(12.0))
                        .font_family(self.mono_font_family.clone())
                        .text_size(term_ui::ui_text_size(11.0))
                        .text_color(hint_col)
                        .child(shortcut),
                )
            })
            .when(submenu.is_some(), |el| {
                el.child(
                    div()
                        .ml(px(8.0))
                        .w(px(12.0))
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(create_icon(IconName::ChevronRight, 12.0, icon_col)),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_top_menu_dropdown(
        &self,
        menu: TopMenu,
        win_w: f32,
        win_h: f32,
        content_top: f32,
        widths: [f32; 6],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = &self.theme.ui;
        let base_top = self.theme.metrics.menu_bar_height
            + if self.native_decorations_active {
                0.0
            } else {
                self.theme.metrics.window_chrome_height
            }
            + 4.0;
        let rows = self.build_top_menu_rows(menu, &*cx);
        let menu_w = self.menu_popup_width(&rows, window, win_w);
        let menu_index = TopMenu::ALL
            .iter()
            .position(|item| *item == menu)
            .unwrap_or(0);
        let left_offset =
            top_menu_left(&widths, menu_index).clamp(4.0, (win_w - menu_w - 4.0).max(4.0));

        let mut y_cursor = base_top + MENU_PANEL_PADDING + 1.0;
        let mut row_elements: Vec<AnyElement> = Vec::with_capacity(rows.len());

        for row in rows {
            match row {
                TopMenuRow::Separator => {
                    y_cursor += MENU_SEPARATOR_HEIGHT;
                    row_elements.push(create_menu_separator(ui).into_any_element());
                }
                TopMenuRow::Item {
                    code,
                    icon,
                    checked,
                    label,
                    shortcut,
                    submenu,
                    disabled,
                } => {
                    let row_top = y_cursor;
                    y_cursor += MENU_ROW_HEIGHT;
                    row_elements.push(
                        self.render_menu_row_element(
                            if menu == TopMenu::Session {
                                "session-menu-item"
                            } else {
                                "top-menu-item"
                            },
                            code,
                            icon,
                            checked,
                            label,
                            shortcut,
                            submenu,
                            row_top,
                            content_top,
                            disabled,
                            None,
                            cx,
                        )
                        .into_any_element(),
                    );
                }
            }
        }

        let anim_seq = self.menu_state.menu_anim_seq;
        let main_panel = term_ui::create_menu_panel("top-menu-dropdown", ui)
            .occlude()
            .absolute()
            .top(px(base_top))
            .left(px(left_offset))
            .w(px(menu_w))
            .shadow(Self::floating_menu_shadows(ui))
            .h(px(top_menu_height_at_scale(
                &self.build_top_menu_rows(menu, &*cx),
                window.scale_factor(),
            )
            .min((win_h - base_top - 4.0).max(80.0))))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(term_ui::create_menu_scroll_content("top-menu-scroll").children(row_elements))
            .with_animation(
                ("top-menu-anim", anim_seq),
                Animation::new(Duration::from_millis(120)).with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                move |el, delta| el.opacity(0.25 + 0.75 * delta),
            );

        let sub_panel_opt = self.menu_state.open_submenu.map(|(sub_id, sub_top)| {
            let sub_rows = self.build_submenu_rows(sub_id, &*cx);
            let sub_width = self.menu_popup_width(&sub_rows, window, win_w);
            let right = left_offset + menu_w;
            let sub_left = if right + sub_width + 4.0 <= win_w {
                right
            } else {
                (left_offset - sub_width).max(4.0)
            };
            let sub_height = top_menu_height_at_scale(&sub_rows, window.scale_factor());
            let sub_top = sub_top
                .max(base_top)
                .min((win_h - sub_height - 4.0).max(base_top));
            let mut sub_elements: Vec<AnyElement> = Vec::with_capacity(sub_rows.len());
            for srow in sub_rows {
                match srow {
                    TopMenuRow::Separator => {
                        sub_elements.push(create_menu_separator(ui).into_any_element());
                    }
                    TopMenuRow::Item {
                        code,
                        icon,
                        checked,
                        label,
                        shortcut,
                        submenu: _,
                        disabled,
                    } => {
                        sub_elements.push(
                            self.render_menu_row_element(
                                "top-submenu-item",
                                code,
                                icon,
                                checked,
                                label,
                                shortcut,
                                None,
                                sub_top,
                                content_top,
                                disabled,
                                None,
                                cx,
                            )
                            .into_any_element(),
                        );
                    }
                }
            }
            term_ui::create_menu_panel("top-submenu-dropdown", ui)
                .occlude()
                .absolute()
                .top(px(sub_top))
                .left(px(sub_left))
                .w(px(sub_width))
                .shadow(Self::floating_menu_shadows(ui))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .children(sub_elements)
        });

        div()
            .id("top-menu-layer-wrap")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(main_panel)
            .when_some(sub_panel_opt, |el, sub_panel| el.child(sub_panel))
            .into_any_element()
    }
}
