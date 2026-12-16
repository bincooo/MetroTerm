use super::*;

impl Workbench {
    pub(in crate::shell) fn open_explorer_context(
        &mut self,
        target: ExplorerTarget,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        dismiss_metro_tooltips(cx);
        self.close_popovers();
        self.explorer_context_target = Some(target);
        self.explorer_context_pos = (ev.position.x / px(1.0), ev.position.y / px(1.0));
        self.active_popover = Some(FloatingPopover::ExplorerContext);
        self.bump_menu_anim();
        self.show_workbench_popup(FloatingPopover::ExplorerContext, window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::shell) fn begin_explorer_dialog(
        &mut self,
        dialog: ExplorerDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popovers();
        self.status_message.clear();
        self.explorer_name_draft = match &dialog {
            ExplorerDialog::NewFolder(_) => String::new(),
            ExplorerDialog::Rename(ExplorerTarget::Folder(id)) => self
                .explorer
                .folders
                .iter()
                .find(|f| &f.id == id)
                .map(|f| f.name.clone())
                .unwrap_or_default(),
            ExplorerDialog::Rename(ExplorerTarget::Profile(id)) => self
                .explorer
                .profiles
                .iter()
                .find(|p| &p.id == id)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
            ExplorerDialog::Delete(_) => String::new(),
        };
        self.active_input = if matches!(dialog, ExplorerDialog::Delete(_)) {
            ActiveTextInput::None
        } else {
            ActiveTextInput::ExplorerName
        };
        self.explorer_dialog = Some(dialog);
        self.edit_field = ActiveTextInput::None;
        if self.active_input == ActiveTextInput::ExplorerName {
            self.init_edit_selection();
            self.edit_anchor = 0;
        }
        self.input_caret_on = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn submit_explorer_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.explorer_dialog.clone() else {
            return;
        };
        let name = self.explorer_name_draft.trim().to_owned();
        if !matches!(dialog, ExplorerDialog::Delete(_)) && name.is_empty() {
            self.status_message = "名称不能为空".into();
            cx.notify();
            return;
        }
        if name.eq_ignore_ascii_case("Favorites")
            && matches!(
                &dialog,
                ExplorerDialog::NewFolder(_) | ExplorerDialog::Rename(ExplorerTarget::Folder(_))
            )
        {
            self.status_message = "Favorites 是系统收藏目录，不能创建或重命名为该名称".into();
            cx.notify();
            return;
        }
        match dialog {
            ExplorerDialog::NewFolder(parent) => {
                if self.explorer.folders.iter().any(|f| f.id == parent) {
                    let id = self.explorer.fresh_id("folder-custom");
                    self.explorer
                        .folders
                        .push(metroterm_session::SessionFolder {
                            id,
                            name,
                            parent_id: Some(parent.clone()),
                            collapsed: true,
                        });
                    if let Some(p) = self.explorer.folders.iter_mut().find(|f| f.id == parent) {
                        p.collapsed = false;
                    }
                    self.status_message = "已新建文件夹".into();
                }
            }
            ExplorerDialog::Rename(ExplorerTarget::Folder(id)) => {
                if let Some(folder) = self.explorer.folders.iter_mut().find(|f| f.id == id) {
                    folder.name = name;
                    self.status_message = "已重命名文件夹".into();
                }
            }
            ExplorerDialog::Rename(ExplorerTarget::Profile(id)) => {
                if let Some(profile) = self.explorer.profiles.iter_mut().find(|p| p.id == id) {
                    let old = profile.name.clone();
                    profile.name = name;
                    let profile = profile.clone();
                    self.set_profile_on_open_tabs(&profile, Some(&old), cx);
                    self.status_message = "已重命名会话配置".into();
                }
            }
            ExplorerDialog::Delete(ExplorerTarget::Folder(id)) => {
                self.explorer.delete_folder_subtree(&id);
                self.status_message = "已删除文件夹及其会话配置（运行中的终端不受影响）".into();
            }
            ExplorerDialog::Delete(ExplorerTarget::Profile(id)) => {
                self.explorer.profiles.retain(|p| p.id != id);
                self.status_message = "已删除会话配置（运行中的终端不受影响）".into();
            }
        }
        self.explorer_dialog = None;
        self.active_input = ActiveTextInput::None;
        if let Some(tab) = self.tabs.get(self.active_tab_idx) {
            let fh = tab.primary_view.read(cx).focus_handle.clone();
            window.focus(&fh, cx);
        }
        cx.notify();
    }

    pub(in crate::shell) fn populate_session_draft(&mut self, profile: &ConnectionProfile) {
        self.draft_parent_folder = profile.folder_id.clone();
        self.draft_session_name = profile.name.clone();
        self.draft_transport = profile.transport;
        self.draft_session_host = if profile.transport == TransportKind::Local {
            profile.shell.clone().unwrap_or_default()
        } else {
            profile.host.clone()
        };
        self.draft_session_user = profile.username.clone();
        self.draft_ssh_jumps = profile.ssh_jumps.clone();
        self.draft_jump_passwords.clear();
        self.draft_identity_file = profile.ssh_identity_file.clone().unwrap_or_default();
        self.draft_ssh_password.zeroize();
        self.draft_ssh_remember_password = profile.ssh_remember_password;
        self.draft_session_port = if profile.port == 0 { 22 } else { profile.port };
        self.draft_local_echo = profile.local_echo;
        self.draft_sftp_enabled = profile.sftp_enabled;
        self.draft_serial = profile.serial.clone();
        (
            self.draft_proxy_kind,
            self.draft_proxy_host,
            self.draft_proxy_port,
        ) = if profile.use_global_proxy {
            (ProxyKind::Global, String::new(), 1080)
        } else if !profile.ssh_jumps.is_empty() && profile.proxy == ProxySpec::None {
            // Jumps are presented as the "JUMP HOST" proxy kind.
            (ProxyKind::JumpHost, String::new(), 1080)
        } else {
            match &profile.proxy {
                ProxySpec::None => (ProxyKind::None, String::new(), 1080),
                ProxySpec::Socks5 { host, port } => (ProxyKind::Socks5, host.clone(), *port),
                ProxySpec::HttpConnect { host, port } => {
                    (ProxyKind::HttpConnect, host.clone(), *port)
                }
            }
        };
        self.draft_proxy_username = profile.proxy_username.clone().unwrap_or_default();
        self.draft_session_proxy_remember = profile.proxy_credential_id.is_some();
        self.draft_session_proxy_credential_id = profile.proxy_credential_id.clone();
        self.draft_ssh_auth = profile.ssh_auth;
    }

    pub(in crate::shell) fn show_profile_properties(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(profile) = self.explorer.profiles.iter().find(|p| p.id == id).cloned() else {
            return;
        };
        self.editing_defaults = false;
        self.editing_profile_id = Some(profile.id.clone());
        self.populate_session_draft(&profile);
        self.status_message.clear();
        self.open_modal_window(ActiveModal::NewSession, cx);
    }

    pub(in crate::shell) fn handle_explorer_menu_action(
        &mut self,
        target: ExplorerTarget,
        action: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popovers();
        match (target, action) {
            (ExplorerTarget::Folder(id), 0) => {
                self.editing_profile_id = None;
                let local = self
                    .explorer
                    .folder_chain(Some(&id))
                    .iter()
                    .any(|name| name == "Local");
                self.editing_defaults = false;
                self.reset_session_draft();
                self.draft_parent_folder = Some(id);
                if local {
                    self.draft_transport = TransportKind::Local;
                    self.draft_session_host =
                        ConnectionProfile::local_default().shell.unwrap_or_default();
                }
                self.status_message.clear();
                self.open_modal_window(ActiveModal::NewSession, cx);
            }
            (ExplorerTarget::Folder(id), 1) => {
                self.begin_explorer_dialog(ExplorerDialog::NewFolder(id), window, cx)
            }
            (ExplorerTarget::Folder(id), 2) => {
                if self.explorer.duplicate_folder(&id).is_some() {
                    self.status_message = "已复制文件夹及其内容".into();
                }
            }
            (target @ ExplorerTarget::Folder(_), 3) | (target @ ExplorerTarget::Profile(_), 3) => {
                self.begin_explorer_dialog(ExplorerDialog::Rename(target), window, cx)
            }
            (target @ ExplorerTarget::Folder(_), 4) | (target @ ExplorerTarget::Profile(_), 4) => {
                self.begin_explorer_dialog(ExplorerDialog::Delete(target), window, cx)
            }
            (ExplorerTarget::Profile(id), 0) => {
                if let Some(profile) = self.explorer.profiles.iter().find(|p| p.id == id).cloned() {
                    let missing = profile.transport == TransportKind::Local
                        && profile.shell.as_ref().is_some_and(|s| {
                            s.starts_with('/') && !std::path::Path::new(s).exists()
                        });
                    if missing {
                        self.status_message = "Shell 路径不存在".into();
                    } else {
                        self.spawn_tab_from_profile(profile, cx);
                        if let Some(t) = self.tabs.get(self.active_tab_idx) {
                            let fh = t.primary_view.read(cx).focus_handle.clone();
                            window.focus(&fh, cx);
                        }
                    }
                }
            }
            (ExplorerTarget::Profile(id), 1) => self.toggle_profile_favorite(&id, cx),
            (ExplorerTarget::Profile(id), 2) => {
                if self.explorer.duplicate_profile(&id).is_some() {
                    self.status_message = "已复制会话配置".into();
                }
            }
            (ExplorerTarget::Profile(id), 5) => self.show_profile_properties(&id, cx),
            _ => {}
        }
        cx.notify();
    }
}

impl Workbench {
    pub(in crate::shell) fn render_explorer_folder(
        &self,
        folder: &metroterm_session::SessionFolder,
        depth: usize,
        filtered: &[&ConnectionProfile],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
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
                        .and_then(|id| self.explorer.folders.iter().find(|f| f.id == id))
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
        let drop_tree = self.explorer.clone();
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
            self.explorer
                .folders
                .iter()
                .filter(|f| f.parent_id.as_deref() == Some(folder.id.as_str()))
                .filter(|f| {
                    self.explorer_filter.trim().is_empty()
                        || filtered.iter().any(|p| {
                            self.explorer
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
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("folder-{fid}")))
                    // Inset the drop outline from the scroll viewport's clipping edge.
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
                    .on_drop(cx.listener(move |this, drag: &ExplorerDrag, _, cx| {
                        let changed = match &drag.target {
                            ExplorerTarget::Folder(id) => {
                                this.explorer.move_folder_into(id, &folder_drop_id)
                            }
                            ExplorerTarget::Profile(id) => {
                                this.explorer.move_profile_into(id, &folder_drop_id)
                            }
                        };
                        if changed {
                            if let ExplorerTarget::Profile(id) = &drag.target {
                                if let Some(profile) =
                                    this.explorer.profiles.iter().find(|p| p.id == *id).cloned()
                                {
                                    this.set_profile_on_open_tabs(&profile, None, cx);
                                }
                            }
                            this.status_message = "已移动到目录".into();
                            this.persist_workspaces();
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            this.selected_folder = Some(folder_context_id.clone());
                            this.selected_profile = None;
                            this.open_explorer_context(
                                ExplorerTarget::Folder(folder_context_id.clone()),
                                ev,
                                window,
                                cx,
                            );
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_folder = None;
                        this.selected_profile = None;
                        this.explorer.toggle_folder(&fid);
                        this.persist_workspaces();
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
                            .text_size(metroterm_ui::ui_text_size(11.0))
                            .text_color(to_hsla(ui.muted))
                            .child(count.to_string()),
                    ),
            )
            .when(!collapsed, |el| {
                el.children(
                    children
                        .into_iter()
                        .map(|child| self.render_explorer_folder(child, depth + 1, filtered, cx)),
                )
                .children(
                    items
                        .into_iter()
                        .map(|profile| self.render_explorer_profile(profile, depth, false, cx)),
                )
            })
            .into_any_element()
    }

    pub(in crate::shell) fn render_explorer_profile(
        &self,
        profile: &ConnectionProfile,
        depth: usize,
        in_favorites: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;

        let pid = profile.id.clone();
        let row_id = format!("{}-{pid}", if in_favorites { "favorite" } else { "folder" });
        let selected = self.selected_profile.as_deref() == Some(pid.as_str());
        let active = self.tabs.iter().any(|tab| {
            tab.profile.id == profile.id && tab.primary_view.read(cx).session.is_alive()
        });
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
        let show_favorite = self.hovered_profile.as_deref() == Some(row_id.as_str());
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
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered_profile = Some(hover_id.clone());
                } else if this.hovered_profile.as_deref() == Some(hover_id.as_str()) {
                    this.hovered_profile = None;
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.selected_profile = Some(context_id.clone());
                    this.selected_folder = None;
                    this.open_explorer_context(
                        ExplorerTarget::Profile(context_id.clone()),
                        ev,
                        window,
                        cx,
                    );
                }),
            )
            .cursor_pointer()
            .when(is_missing_shell, |el| el.opacity(0.45))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                this.selected_profile = Some(selected_id.clone());
                this.selected_folder = None;
                if matches!(ev, gpui::ClickEvent::Mouse(click) if click.down.click_count == 2)
                    && !is_missing_shell
                {
                    this.spawn_tab_from_profile(profile.clone(), cx);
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
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_profile_favorite(&favorite_id, cx);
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
                    tr(if favorite {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    }),
                    ui,
                ))
            })
            .into_any_element()
    }

    pub(in crate::shell) fn render_explorer_view_body(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filtered = self.explorer.filter_profiles(&self.explorer_filter);
        div()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(self.render_panel_filter_bar("筛选会话", true, cx))
            .child(
                div()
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
                            .track_scroll(&self.scroll_explorer)
                            .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                            .pb(px(6.0))
                            .flex()
                            .flex_col()
                            .when(self.explorer.profiles.iter().any(|p| p.favorite), |el| {
                                let favorites: Vec<_> =
                                    filtered.iter().copied().filter(|p| p.favorite).collect();
                                let collapsed = self.explorer.favorites_collapsed;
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
                                        .text_size(px(self.theme.metrics.ui_font_size))
                                        .text_color(to_hsla(self.theme.ui.group_row_ink))
                                        .hover(|s| s.bg(to_hsla(self.theme.ui.group_row_hover_bg)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.explorer.favorites_collapsed =
                                                !this.explorer.favorites_collapsed;
                                            cx.notify();
                                        }))
                                        .child(create_icon(
                                            if collapsed {
                                                IconName::ChevronRight
                                            } else {
                                                IconName::ChevronDown
                                            },
                                            13.0,
                                            to_hsla(self.theme.ui.muted),
                                        ))
                                        .child(div().flex_1().child("Favorites"))
                                        .child(
                                            div()
                                                .text_size(metroterm_ui::ui_text_size(11.0))
                                                .text_color(to_hsla(self.theme.ui.muted))
                                                .child(favorites.len().to_string()),
                                        ),
                                )
                                .when(!collapsed, |el| {
                                    el.children(favorites.into_iter().map(|profile| {
                                        self.render_explorer_profile(profile, 0, true, cx)
                                    }))
                                })
                            })
                            .children(
                                self.explorer
                                    .folders
                                    .iter()
                                    .filter(|f| f.parent_id.is_none())
                                    .filter(|f| {
                                        self.explorer_filter.trim().is_empty()
                                            || filtered.iter().any(|p| {
                                                self.explorer
                                                    .folder_chain(p.folder_id.as_deref())
                                                    .contains(&f.name)
                                            })
                                    })
                                    .map(|f| self.render_explorer_folder(f, 0, &filtered, cx)),
                            )
                            .children(
                                filtered
                                    .iter()
                                    .copied()
                                    .filter(|p| p.folder_id.is_none())
                                    .map(|profile| {
                                        self.render_explorer_profile(profile, 0, false, cx)
                                    }),
                            ),
                    )
                    .child(self.render_metro_v_scrollbar(ScrollbarId::Explorer, 0.0, 0.0, cx)),
            )
    }
}

impl Workbench {
    pub(in crate::shell) fn render_explorer_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let dialog = self.explorer_dialog.as_ref().expect("explorer dialog");
        let (title, hint, input) = match dialog {
            ExplorerDialog::NewFolder(_) => {
                ("New folder", tr("Enter a folder name:").to_owned(), true)
            }
            ExplorerDialog::Rename(_) => ("Rename", tr("Enter a new name:").to_owned(), true),
            ExplorerDialog::Delete(ExplorerTarget::Folder(id)) => {
                let name = self
                    .explorer
                    .folders
                    .iter()
                    .find(|f| &f.id == id)
                    .map(|f| f.name.as_str())
                    .unwrap_or("");
                let ids = self.explorer.descendant_folder_ids(id);
                let count = self
                    .explorer
                    .profiles
                    .iter()
                    .filter(|p| p.folder_id.as_ref().is_some_and(|id| ids.contains(id)))
                    .count();
                (
                    "Delete folder",
                    if self.language == Language::English {
                        format!(
                            "Delete ‘{name}’, its subfolders and {count} session profile(s)? Running terminals will remain open."
                        )
                    } else {
                        format!(
                            "删除“{name}”及其所有子文件夹和 {count} 个会话配置？运行中的终端不会关闭。"
                        )
                    },
                    false,
                )
            }
            ExplorerDialog::Delete(ExplorerTarget::Profile(id)) => {
                let name = self
                    .explorer
                    .profiles
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| p.name.as_str())
                    .unwrap_or("");
                (
                    "Delete session profile",
                    if self.language == Language::English {
                        format!("Delete ‘{name}’? Running terminals will remain open.")
                    } else {
                        format!("删除“{name}”？运行中的终端不会关闭。")
                    },
                    false,
                )
            }
        };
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
                    .shadow(Self::floating_menu_shadows(ui))
                    .flex()
                    .flex_col()
                    .child(create_dialog_embedded_titlebar(
                        ui,
                        tr("Explorer"),
                        tr(title),
                        div(),
                    ))
                    .child(
                        create_dialog_padded_content()
                            .child(
                                div()
                                    .text_size(metroterm_ui::ui_text_size(12.0))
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
                                        ui,
                                        self.active_input == ActiveTextInput::ExplorerName,
                                    )
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .text_size(metroterm_ui::ui_text_size(12.0))
                                    .text_color(to_hsla(ui.ink))
                                    .cursor_text()
                                    .child(ime::anchor(cx.entity(), self.focus_handle.clone()))
                                    .child(
                                        self.interactive_edit_value(
                                            ActiveTextInput::ExplorerName,
                                            self.explorer_name_draft.clone(),
                                            0,
                                            self.edit_value_view(
                                                ActiveTextInput::ExplorerName,
                                                &self.explorer_name_draft,
                                                &self.explorer_name_draft,
                                            ),
                                            cx.entity(),
                                            self.focus_handle.clone(),
                                        ),
                                    ),
                                )
                            })
                            .when(input && self.status_message == "名称不能为空", |el| {
                                el.child(
                                    div()
                                        .text_size(metroterm_ui::ui_text_size(12.0))
                                        .text_color(to_hsla(ui.ink))
                                        .child(tr("Name cannot be empty")),
                                )
                            }),
                    )
                    .child(
                        create_dialog_footer(ui)
                            .child(
                                create_dialog_secondary_button("explorer-dialog-cancel", ui)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.explorer_dialog = None;
                                        this.active_input = ActiveTextInput::None;
                                        if let Some(t) = this.tabs.get(this.active_tab_idx) {
                                            let fh = t.primary_view.read(cx).focus_handle.clone();
                                            window.focus(&fh, cx);
                                        }
                                        cx.notify();
                                    }))
                                    .child(tr("Cancel")),
                            )
                            .child(
                                (if input {
                                    create_dialog_primary_button("explorer-dialog-confirm", ui)
                                } else {
                                    create_dialog_danger_button("explorer-dialog-confirm", ui)
                                })
                                .child(tr(if input { "Save" } else { "Delete" }))
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.submit_explorer_dialog(window, cx),
                                )),
                            ),
                    ),
            )
    }
}
