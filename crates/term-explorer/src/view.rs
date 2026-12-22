//! GPUI rendering for the Explorer panel entity and its context menu/dialog.
use crate::{ActiveField, ExplorerDialog, ExplorerTarget, Panel, SessionFolder};
use gpui::AppContext;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Render, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, canvas,
    div, point, px, size,
};
use std::cell::Cell;
use std::rc::Rc;
use term_core::{ConnectionProfile, TransportKind};
use term_i18n::{i18n, i18n_args};
use term_theme::{MetroMetrics, MetroTheme, UiTokens};
use term_ui::{
    EditableTextColors, IconName, create_dialog_danger_button, create_dialog_embedded_titlebar,
    create_dialog_footer, create_dialog_padded_content, create_dialog_primary_button,
    create_dialog_secondary_button, create_drag_preview, create_floating_menu_shadows,
    create_form_field, create_icon, create_ime_anchor, create_menu_row, create_menu_separator,
    create_panel_filter_bar, create_panel_filter_input, create_positioned_menu_panel,
    create_scrollbar_geometry, create_scrolling_text_hitbox, render_editable_text, to_hsla,
    ui_text_size, with_metro_tooltip,
};

/// Dragged Explorer folder/profile row preview.
#[derive(Clone)]
pub struct ExplorerDrag {
    pub target: ExplorerTarget,
    pub label: String,
    pub icon: IconName,
    pub ui: UiTokens,
    pub cursor_offset: gpui::Point<gpui::Pixels>,
}

impl Render for ExplorerDrag {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .pl(self.cursor_offset.x + px(12.0))
            .pt(self.cursor_offset.y + px(10.0))
            .child(create_drag_preview(self.label.clone(), self.icon, &self.ui))
    }
}

/// Explorer context menu rows. `None` labels are separators.
#[must_use]
pub fn context_menu_rows(
    target: &ExplorerTarget,
    favorite: bool,
) -> Vec<(Option<IconName>, &'static str, u8)> {
    match target {
        ExplorerTarget::Folder(_) => vec![
            (Some(IconName::Plus), "New session…", 0),
            (Some(IconName::FolderPlus), "New folder…", 1),
            (None, "", 99),
            (Some(IconName::Copy), "Duplicate", 2),
            (Some(IconName::Rename), "Rename…", 3),
            (Some(IconName::Trash), "Delete…", 4),
        ],
        ExplorerTarget::Profile(_) => vec![
            (Some(IconName::Terminal), "Open new terminal", 0),
            (
                Some(if favorite {
                    IconName::StarFilled
                } else {
                    IconName::Star
                }),
                if favorite {
                    "Remove from favorites"
                } else {
                    "Add to favorites"
                },
                1,
            ),
            (None, "", 99),
            (Some(IconName::Copy), "Duplicate", 2),
            (Some(IconName::Rename), "Rename…", 3),
            (Some(IconName::Trash), "Delete…", 4),
            (None, "", 98),
            (Some(IconName::Settings), "Properties…", 5),
        ],
    }
}

impl Panel {
    fn render_filter_bar(
        &self,
        ui: &UiTokens,
        m: &MetroMetrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = self.active_field == ActiveField::Filter;
        let text = self.state.filter.clone();
        let display = if text.is_empty() && !focused {
            i18n("Filter sessions").to_string()
        } else {
            text.clone()
        };
        let (anchor, cursor) = self.edit_selection(&text);
        let selection = (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)));
        let content = render_editable_text(
            &text,
            &display,
            focused,
            cursor,
            selection,
            focused && self.caret_on,
            EditableTextColors {
                text: to_hsla(ui.ink),
                caret: to_hsla(ui.caret),
                selection: to_hsla(ui.control_focus),
                placeholder: to_hsla(ui.placeholder),
            },
        );
        let viewport = self.text_viewport.borrow().clone();
        let focus = self.focus_handle.clone();
        let entity = cx.entity();
        let down_entity = entity.clone();
        let drag_entity = entity.clone();
        let up_entity = entity;
        let hitbox = create_scrolling_text_hitbox(
            SharedString::from("explorer-filter-hitbox"),
            text,
            content,
            false,
            viewport,
            focused.then_some(cursor),
            move |pos, ev, window, app| {
                window.focus(&focus, app);
                down_entity.update(app, |panel, cx| {
                    panel.activate_filter(cx);
                    let len = panel.state.filter.len();
                    let cursor = pos.min(len);
                    panel.edit_cursor = cursor;
                    if !ev.modifiers.shift {
                        panel.edit_anchor = cursor;
                    }
                    if ev.click_count >= 2 {
                        panel.edit_anchor = 0;
                        panel.edit_cursor = len;
                    }
                    panel.edit_dragging = ev.click_count < 2;
                    panel.ime_marked = None;
                    panel.caret_on = true;
                    cx.notify();
                });
            },
            move |pos, app| {
                drag_entity.update(app, |panel, cx| {
                    if panel.edit_dragging && panel.active_field == ActiveField::Filter {
                        panel.edit_cursor = pos.min(panel.state.filter.len());
                        cx.notify();
                    }
                });
            },
            move |app| {
                up_entity.update(app, |panel, _| panel.edit_dragging = false);
            },
        );
        create_panel_filter_bar(ui)
            .child(
                create_panel_filter_input("explorer-filter-input", ui, focused)
                    .when(focused, |el| {
                        el.child(create_ime_anchor(cx.entity(), self.focus_handle.clone()))
                    })
                    .on_click(cx.listener(|panel, _, window, cx| {
                        window.focus(&panel.focus_handle, cx);
                        panel.activate_filter(cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .text_size(px(m.ui_font_size))
                            .text_color(to_hsla(ui.ink))
                            .child(hitbox),
                    ),
            )
            .child(with_metro_tooltip(
                div()
                    .id("explorer-new-btn")
                    .h(px(26.0))
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .text_size(px(m.ui_font_size))
                    .text_color(to_hsla(ui.muted))
                    .hover(|s| s.bg(to_hsla(ui.hover)).text_color(to_hsla(ui.ink)))
                    .child(
                        div()
                            .size(px(14.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(create_icon(IconName::Plus, 14.0, to_hsla(ui.muted))),
                    )
                    .child(
                        div()
                            .h(px(26.0))
                            .flex()
                            .items_center()
                            .line_height(px(18.0))
                            .child(i18n("New")),
                    )
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.host.open_new_session_dialog(&mut *cx);
                    })),
                i18n("New session (Ctrl+N)"),
                ui,
            ))
            .into_any_element()
    }

    fn render_folder(
        &self,
        folder: &SessionFolder,
        depth: usize,
        filtered: &[&ConnectionProfile],
        ui: &UiTokens,
        m: &MetroMetrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fid = folder.id.clone();
        let count = filtered
            .iter()
            .filter(|p| {
                let mut current = p.folder_id.as_deref();
                for _ in 0..32 {
                    if current == Some(fid.as_str()) {
                        return true;
                    }
                    current = current
                        .and_then(|id| self.state.tree.folders.iter().find(|f| f.id == id))
                        .and_then(|f| f.parent_id.as_deref());
                    if current.is_none() {
                        break;
                    }
                }
                false
            })
            .count();
        let name = folder.name.clone();
        let folder_context_id = fid.clone();
        let folder_drop_id = fid.clone();
        let folder_drag_bg = to_hsla(ui.active);
        let folder_drag_line = to_hsla(ui.control_focus);
        let blocked_drag_line = to_hsla(ui.danger_button_bg);
        let drop_tree = self.state.tree.clone();
        let drop_id = fid.clone();
        let drag = ExplorerDrag {
            target: ExplorerTarget::Folder(fid.clone()),
            label: folder.name.clone(),
            icon: IconName::Folder,
            ui: *ui,
            cursor_offset: point(px(0.0), px(0.0)),
        };
        let collapsed = folder.collapsed;
        let children: Vec<_> = if depth < 16 {
            self.state
                .tree
                .folders
                .iter()
                .filter(|f| f.parent_id.as_deref() == Some(folder.id.as_str()))
                .filter(|f| {
                    self.state.filter.trim().is_empty()
                        || filtered.iter().any(|p| {
                            self.state
                                .tree
                                .folder_chain(p.folder_id.as_deref())
                                .contains(&f.name)
                        })
                })
                .collect()
        } else {
            Vec::new()
        };
        let items: Vec<_> = filtered
            .iter()
            .filter(|p| p.folder_id.as_deref() == Some(folder.id.as_str()))
            .copied()
            .collect();
        let active_ids = self.host.active_profile_ids(cx);
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("folder-{fid}")))
                    .mx(px(2.0))
                    .h(px(27.0))
                    .flex_shrink_0()
                    .pl(px(4.0 + depth as f32 * 26.0))
                    .pr(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .cursor_pointer()
                    .text_size(px(m.ui_font_size))
                    .text_color(to_hsla(ui.group_row_ink))
                    .hover(|s| s.bg(to_hsla(ui.group_row_hover_bg)))
                    .drag_over::<ExplorerDrag>(move |style, drag, _, _| {
                        let allowed = match &drag.target {
                            ExplorerTarget::Folder(id) => {
                                drop_tree.can_move_folder_into(id, &drop_id)
                            }
                            ExplorerTarget::Profile(id) => {
                                drop_tree.can_move_profile_into(id, &drop_id)
                            }
                        };
                        style
                            .bg(folder_drag_bg)
                            .border_1()
                            .border_color(if allowed {
                                folder_drag_line
                            } else {
                                blocked_drag_line
                            })
                    })
                    .on_drag(drag, |info: &ExplorerDrag, offset, _, cx| {
                        let mut preview = info.clone();
                        preview.cursor_offset = offset;
                        cx.new(|_| preview)
                    })
                    .on_drop(cx.listener(move |panel, drag: &ExplorerDrag, _, cx| {
                        let changed = match &drag.target {
                            ExplorerTarget::Folder(id) => {
                                panel.state.tree.move_folder_into(id, &folder_drop_id)
                            }
                            ExplorerTarget::Profile(id) => {
                                panel.state.tree.move_profile_into(id, &folder_drop_id)
                            }
                        };
                        if changed {
                            if let ExplorerTarget::Profile(id) = &drag.target {
                                if let Some(profile) = panel
                                    .state
                                    .tree
                                    .profiles
                                    .iter()
                                    .find(|p| p.id == *id)
                                    .cloned()
                                {
                                    panel
                                        .host
                                        .sync_profile_on_open_tabs(&profile, None, &mut *cx);
                                }
                            }
                            panel.host.set_status(cx, "Moved to directory".to_string());
                            panel.host.persist(&mut *cx);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |panel, ev: &MouseDownEvent, window, cx| {
                            panel.state.selected_folder = Some(folder_context_id.clone());
                            panel.state.selected_profile = None;
                            panel.open_context(
                                ExplorerTarget::Folder(folder_context_id.clone()),
                                ev,
                                window,
                                cx,
                            );
                        }),
                    )
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        panel.state.selected_folder = None;
                        panel.state.selected_profile = None;
                        panel.state.tree.toggle_folder(&fid);
                        panel.host.persist(&mut *cx);
                        cx.notify();
                    }))
                    .child(create_icon(
                        if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        },
                        13.0,
                        to_hsla(ui.muted),
                    ))
                    .child(div().flex_1().overflow_hidden().child(name))
                    .child(
                        div()
                            .text_size(ui_text_size(11.0))
                            .text_color(to_hsla(ui.muted))
                            .child(count.to_string()),
                    ),
            )
            .when(!collapsed, |el| {
                el.children(
                    children
                        .into_iter()
                        .map(|child| self.render_folder(child, depth + 1, filtered, ui, m, cx)),
                )
                .children(items.into_iter().map(|profile| {
                    self.render_profile(profile, depth, false, &active_ids, ui, m, cx)
                }))
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_profile(
        &self,
        profile: &ConnectionProfile,
        depth: usize,
        in_favorites: bool,
        active_ids: &[String],
        ui: &UiTokens,
        m: &MetroMetrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pid = profile.id.clone();
        let row_id = format!("{}-{pid}", if in_favorites { "favorite" } else { "folder" });
        let selected = self.state.selected_profile.as_deref() == Some(pid.as_str());
        let active = active_ids.contains(&pid);
        let icon = match profile.transport {
            TransportKind::Local => IconName::Terminal,
            TransportKind::Ssh | TransportKind::Telnet | TransportKind::RawTcp => IconName::Server,
            TransportKind::Serial => IconName::Serial,
        };
        let is_missing_shell = profile.transport == TransportKind::Local
            && profile
                .shell
                .as_ref()
                .is_some_and(|s| s.starts_with('/') && !std::path::Path::new(s).exists());
        let name = profile.name.clone();
        let favorite = profile.favorite;
        let show_favorite = self.state.hovered_profile.as_deref() == Some(row_id.as_str());
        let hover_id = row_id.clone();
        let context_id = pid.clone();
        let favorite_id = pid.clone();
        let selected_id = pid.clone();
        let profile = profile.clone();
        let drag = ExplorerDrag {
            target: ExplorerTarget::Profile(pid.clone()),
            label: name.clone(),
            icon,
            ui: *ui,
            cursor_offset: point(px(0.0), px(0.0)),
        };
        div()
            .id(SharedString::from(format!("prof-{row_id}")))
            .when(!in_favorites, |el| {
                el.on_drag(drag, |info: &ExplorerDrag, offset, _, cx| {
                    let mut preview = info.clone();
                    preview.cursor_offset = offset;
                    cx.new(|_| preview)
                })
            })
            .h(px(27.0))
            .flex_shrink_0()
            .pl(px(30.0 + depth as f32 * 26.0))
            .pr(px(8.0))
            .flex()
            .items_center()
            .gap(px(9.0))
            .overflow_hidden()
            .bg(if selected {
                to_hsla(ui.active)
            } else {
                gpui::transparent_black()
            })
            .hover(|s| s.bg(to_hsla(ui.hover)))
            .on_hover(cx.listener(move |panel, hovered: &bool, _, cx| {
                if *hovered {
                    panel.state.hovered_profile = Some(hover_id.clone());
                } else if panel.state.hovered_profile.as_deref() == Some(hover_id.as_str()) {
                    panel.state.hovered_profile = None;
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |panel, ev: &MouseDownEvent, window, cx| {
                    panel.state.selected_profile = Some(context_id.clone());
                    panel.state.selected_folder = None;
                    panel.open_context(ExplorerTarget::Profile(context_id.clone()), ev, window, cx);
                }),
            )
            .cursor_pointer()
            .when(is_missing_shell, |el| el.opacity(0.45))
            .on_click(cx.listener(move |panel, ev: &gpui::ClickEvent, _, cx| {
                panel.state.selected_profile = Some(selected_id.clone());
                panel.state.selected_folder = None;
                if matches!(ev, gpui::ClickEvent::Mouse(click) if click.down.click_count == 2)
                    && !is_missing_shell
                {
                    panel.host.spawn_profile(profile.clone(), &mut *cx);
                }
                cx.notify();
            }))
            .child(create_icon(
                icon,
                14.5,
                to_hsla(if active {
                    ui.accent_online
                } else {
                    ui.icon_session
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(m.ui_font_size))
                    .text_color(to_hsla(ui.row_ink))
                    .child(name),
            )
            .when(show_favorite, |el| {
                el.child(with_metro_tooltip(
                    div()
                        .id(SharedString::from(format!("profile-favorite-{row_id}")))
                        .size(px(22.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(to_hsla(ui.active)))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            cx.stop_propagation();
                            panel.toggle_profile_favorite(&favorite_id, cx);
                        }))
                        .child(create_icon(
                            if favorite {
                                IconName::StarFilled
                            } else {
                                IconName::Star
                            },
                            14.0,
                            to_hsla(if favorite { ui.accent_online } else { ui.muted }),
                        )),
                    i18n(if favorite {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    }),
                    ui,
                ))
            })
            .into_any_element()
    }

    fn render_scrollbar(&self, ui: &UiTokens, cx: &mut Context<Self>) -> AnyElement {
        let handle_paint = self.scroll_handle.clone();
        let handle_click = self.scroll_handle.clone();
        let has_overflow = self.scroll_handle.max_offset().y > px(1.0);
        let weak_self = cx.entity().downgrade();
        let track_bounds = Rc::new(Cell::new(None::<gpui::Bounds<gpui::Pixels>>));
        let track_prepaint = track_bounds.clone();
        let track_click = track_bounds.clone();
        let thumb_col = to_hsla(ui.sb_thumb);
        div()
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(10.0))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |ev, _, _| {
                if let Some(bounds) = track_click.get() {
                    let max = handle_click.max_offset().y / px(1.0);
                    if max > 1.0 {
                        let rel = ((ev.position.y - bounds.origin.y) / bounds.size.height)
                            .clamp(0.0, 1.0);
                        let cur = handle_click.offset();
                        handle_click.set_offset(point(cur.x, px(-rel * max)));
                    }
                }
            })
            .child(
                canvas(
                    move |bounds, window, _cx| {
                        track_prepaint.set(Some(bounds));
                        let now_overflow = handle_paint.max_offset().y > px(1.0);
                        if now_overflow != has_overflow {
                            let weak = weak_self.clone();
                            window.on_next_frame(move |_, app| {
                                let _ = weak.update(app, |_, cx| cx.notify());
                            });
                        }
                        (
                            handle_paint.offset().y / px(1.0),
                            handle_paint.max_offset().y / px(1.0),
                        )
                    },
                    move |bounds: gpui::Bounds<gpui::Pixels>,
                          (off_y, max_y): (f32, f32),
                          window: &mut gpui::Window,
                          _cx| {
                        if max_y <= 1.0 {
                            return;
                        }
                        let geometry =
                            create_scrollbar_geometry(bounds.size.height / px(1.0), max_y, off_y);
                        window.paint_quad(gpui::fill(
                            gpui::Bounds::new(
                                point(
                                    bounds.origin.x + px(2.0),
                                    bounds.origin.y + px(geometry.thumb_start),
                                ),
                                size(px(6.0), px(geometry.thumb_size)),
                            ),
                            thumb_col,
                        ));
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    /// Render the in-window Explorer context menu for the app's popover layer.
    pub fn render_context_menu(
        &self,
        ui: &UiTokens,
        x: f32,
        y: f32,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(target) = self.state.context_target.clone() else {
            return div().into_any_element();
        };
        let favorite = if let ExplorerTarget::Profile(id) = &target {
            self.state
                .tree
                .profiles
                .iter()
                .find(|p| &p.id == id)
                .is_some_and(|p| p.favorite)
        } else {
            false
        };
        let items = context_menu_rows(&target, favorite);
        create_positioned_menu_panel("popover-explorer-context", ui, x, y, width)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(items.into_iter().map(|(icon, label, action)| {
                if let Some(icon) = icon {
                    let target = target.clone();
                    create_menu_row(
                        ("explorer-menu-item", action as usize),
                        gpui::transparent_black(),
                    )
                    .pr(px(10.0))
                    .gap(px(8.0))
                    .text_size(ui_text_size(11.5))
                    .text_color(to_hsla(ui.ink))
                    .cursor_pointer()
                    .hover(|s| s.bg(to_hsla(ui.menu_hover)))
                    .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
                    .child(i18n(label))
                    .on_click(cx.listener(move |panel, _, window, cx| {
                        cx.stop_propagation();
                        panel.handle_menu_action(target.clone(), action, window, cx);
                    }))
                    .into_any_element()
                } else {
                    create_menu_separator(ui).into_any_element()
                }
            }))
            .into_any_element()
    }

    /// Render the full-window inline Explorer dialog overlay.
    pub fn render_dialog_overlay(&self, theme: &MetroTheme, cx: &mut Context<Self>) -> AnyElement {
        let ui = theme.ui;
        let Some(dialog) = self.state.dialog.as_ref() else {
            return div().into_any_element();
        };
        let (title, hint, input) = match dialog {
            ExplorerDialog::NewFolder(_) => {
                ("New folder", i18n("Enter a folder name:").to_string(), true)
            }
            ExplorerDialog::Rename(_) => ("Rename", i18n("Enter a new name:").to_string(), true),
            ExplorerDialog::Delete(ExplorerTarget::Folder(id)) => {
                let name = self
                    .state
                    .tree
                    .folders
                    .iter()
                    .find(|f| &f.id == id)
                    .map(|f| f.name.as_str())
                    .unwrap_or("");
                let ids = self.state.tree.descendant_folder_ids(id);
                let count = self
                    .state
                    .tree
                    .profiles
                    .iter()
                    .filter(|p| p.folder_id.as_ref().is_some_and(|id| ids.contains(id)))
                    .count();
                (
                    "Delete folder",
                    i18n_args(
                        "Delete \"{name}\" and all its subfolders and {count} session configurations? Running terminals will not close.",
                        &[("name", name), ("count", &count.to_string())],
                    ),
                    false,
                )
            }
            ExplorerDialog::Delete(ExplorerTarget::Profile(id)) => {
                let name = self
                    .state
                    .tree
                    .profiles
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| p.name.as_str())
                    .unwrap_or("");
                (
                    "Delete session profile",
                    i18n_args(
                        "Delete \"{name}\"? Running terminals will not close.",
                        &[("name", name)],
                    ),
                    false,
                )
            }
        };
        let focused = self.active_field == ActiveField::DialogName;
        let text = self.state.name_draft.clone();
        let (anchor, cursor) = self.edit_selection(&text);
        let selection = (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)));
        let content = render_editable_text(
            &text,
            &text,
            focused,
            cursor,
            selection,
            focused && self.caret_on,
            EditableTextColors {
                text: to_hsla(ui.ink),
                caret: to_hsla(ui.caret),
                selection: to_hsla(ui.control_focus),
                placeholder: to_hsla(ui.placeholder),
            },
        );
        let viewport = self.text_viewport.borrow().clone();
        let focus = self.focus_handle.clone();
        let entity: Entity<Panel> = cx.entity();
        let down_entity = entity.clone();
        let drag_entity = entity.clone();
        let up_entity = entity;
        let hitbox = create_scrolling_text_hitbox(
            SharedString::from("explorer-name-hitbox"),
            text.clone(),
            content,
            false,
            viewport,
            focused.then_some(cursor),
            move |pos, ev, window, app| {
                window.focus(&focus, app);
                down_entity.update(app, |panel, cx| {
                    panel.active_field = ActiveField::DialogName;
                    let len = panel.state.name_draft.len();
                    let cursor = pos.min(len);
                    panel.edit_cursor = cursor;
                    if !ev.modifiers.shift {
                        panel.edit_anchor = cursor;
                    }
                    if ev.click_count >= 2 {
                        panel.edit_anchor = 0;
                        panel.edit_cursor = len;
                    }
                    panel.edit_dragging = ev.click_count < 2;
                    panel.ime_marked = None;
                    panel.caret_on = true;
                    cx.notify();
                });
            },
            move |pos, app| {
                drag_entity.update(app, |panel, cx| {
                    if panel.edit_dragging && panel.active_field == ActiveField::DialogName {
                        panel.edit_cursor = pos.min(panel.state.name_draft.len());
                        cx.notify();
                    }
                });
            },
            move |app| {
                up_entity.update(app, |panel, _| panel.edit_dragging = false);
            },
        );
        div()
            .id("explorer-dialog-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(390.0))
                    .max_w_full()
                    .bg(to_hsla(ui.menu_bg))
                    .border_1()
                    .border_color(to_hsla(ui.window_border))
                    .shadow(create_floating_menu_shadows(&ui))
                    .flex()
                    .flex_col()
                    .child(create_dialog_embedded_titlebar(
                        &ui,
                        i18n("Explorer"),
                        i18n(title),
                        div(),
                    ))
                    .child(
                        create_dialog_padded_content()
                            .child(
                                div()
                                    .text_size(ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(hint),
                            )
                            .when(input, |el| {
                                el.child(
                                    create_form_field(
                                        div()
                                            .id("explorer-name-input")
                                            .relative()
                                            .h(px(26.0))
                                            .px(px(8.0)),
                                        &ui,
                                        focused,
                                    )
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .text_size(ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .cursor_text()
                                    .when(focused, |el| {
                                        el.child(create_ime_anchor(
                                            cx.entity(),
                                            self.focus_handle.clone(),
                                        ))
                                    })
                                    .on_click(cx.listener(|panel, _, window, cx| {
                                        window.focus(&panel.focus_handle, cx);
                                        panel.active_field = ActiveField::DialogName;
                                        panel.edit_cursor = panel.state.name_draft.len();
                                        panel.edit_anchor = panel.edit_cursor;
                                        panel.ime_marked = None;
                                        panel.caret_on = true;
                                        cx.notify();
                                    }))
                                    .child(hitbox),
                                )
                            })
                            .when(!self.state.dialog_error.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_size(ui_text_size(12.0))
                                        .text_color(to_hsla(ui.ink))
                                        .child(self.state.dialog_error.clone()),
                                )
                            }),
                    )
                    .child(
                        create_dialog_footer(&ui)
                            .child(
                                create_dialog_secondary_button("explorer-dialog-cancel", &ui)
                                    .on_click(cx.listener(|panel, _, window, cx| {
                                        panel.cancel_dialog(window, cx);
                                    }))
                                    .child(i18n("Cancel")),
                            )
                            .child(
                                (if input {
                                    create_dialog_primary_button("explorer-dialog-confirm", &ui)
                                } else {
                                    create_dialog_danger_button("explorer-dialog-confirm", &ui)
                                })
                                .child(i18n(if input { "Save" } else { "Delete" }))
                                .on_click(cx.listener(
                                    |panel, _, window, cx| {
                                        panel.submit_dialog(window, cx);
                                    },
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Panel {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.host.theme(&*cx);
        let ui = theme.ui;
        let m = theme.metrics;
        let filtered = self.state.tree.filter_profiles(&self.state.filter);
        let active_ids = self.host.active_profile_ids(&*cx);
        let filter_bar = self.render_filter_bar(&ui, &m, cx);
        let tree_body = div()
            .relative()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .id("explorer-tree-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.scroll_handle)
                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                    .pb(px(6.0))
                    .flex()
                    .flex_col()
                    .when(self.state.tree.profiles.iter().any(|p| p.favorite), |el| {
                        let favorites: Vec<_> =
                            filtered.iter().copied().filter(|p| p.favorite).collect();
                        let collapsed = self.state.tree.favorites_collapsed;
                        el.child(
                            div()
                                .id("favorites-folder")
                                .h(px(27.0))
                                .flex_shrink_0()
                                .pl(px(4.0))
                                .pr(px(10.0))
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .cursor_pointer()
                                .text_size(px(m.ui_font_size))
                                .text_color(to_hsla(ui.group_row_ink))
                                .hover(|s| s.bg(to_hsla(ui.group_row_hover_bg)))
                                .on_click(cx.listener(|panel, _, _, cx| {
                                    panel.state.tree.favorites_collapsed =
                                        !panel.state.tree.favorites_collapsed;
                                    cx.notify();
                                }))
                                .child(create_icon(
                                    if collapsed {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    },
                                    13.0,
                                    to_hsla(ui.muted),
                                ))
                                .child(div().flex_1().child("Favorites"))
                                .child(
                                    div()
                                        .text_size(ui_text_size(11.0))
                                        .text_color(to_hsla(ui.muted))
                                        .child(favorites.len().to_string()),
                                ),
                        )
                        .when(!collapsed, |el| {
                            el.children(favorites.into_iter().map(|profile| {
                                self.render_profile(profile, 0, true, &active_ids, &ui, &m, cx)
                            }))
                        })
                    })
                    .children(
                        self.state
                            .tree
                            .folders
                            .iter()
                            .filter(|f| f.parent_id.is_none())
                            .filter(|f| {
                                self.state.filter.trim().is_empty()
                                    || filtered.iter().any(|p| {
                                        self.state
                                            .tree
                                            .folder_chain(p.folder_id.as_deref())
                                            .contains(&f.name)
                                    })
                            })
                            .map(|f| self.render_folder(f, 0, &filtered, &ui, &m, cx)),
                    )
                    .children(
                        filtered
                            .iter()
                            .copied()
                            .filter(|p| p.folder_id.is_none())
                            .map(|profile| {
                                self.render_profile(profile, 0, false, &active_ids, &ui, &m, cx)
                            }),
                    ),
            )
            .child(self.render_scrollbar(&ui, cx));
        div()
            .id("explorer-panel")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|panel, ev, window, cx| {
                panel.on_key_down(ev, window, cx);
            }))
            .flex_1()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(filter_bar)
            .child(tree_body)
    }
}
