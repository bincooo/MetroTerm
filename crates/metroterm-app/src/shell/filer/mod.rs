use super::*;

pub(in crate::shell) mod local;
pub(in crate::shell) mod local_batch;
pub(in crate::shell) mod local_copy;
pub(in crate::shell) mod panel;
pub(in crate::shell) mod picker;
pub(in crate::shell) mod popover;
pub(in crate::shell) mod remote;
pub(in crate::shell) mod remote_batch;
pub(in crate::shell) mod remote_transfer;
pub(in crate::shell) mod remote_transfer_queue;
pub(in crate::shell) mod view;

impl Workbench {
    // Derive access from the active tab, not the last directory or a UI toggle.
    // Unknown/no session is fail-closed. The legacy remote flag is fail-closed too.
    pub(in crate::shell) fn local_filer_allowed(&self) -> bool {
        !self.filer.remote_mode
            && self
                .tabs
                .get(self.active_tab_idx)
                .is_some_and(|tab| tab.profile.transport.permits_local_filer())
    }

    pub(in crate::shell) fn current_filer_tab(&self) -> Option<&str> {
        self.tabs
            .get(self.active_tab_idx)
            .map(|tab| tab.id.as_str())
    }

    // Drop pending local actions and selections as soon as the active identity changes.
    pub(in crate::shell) fn reconcile_filer_context(&mut self) {
        if self.remote_monitor.tab_id.is_some()
            && (!self.remote_monitor_matches_active()
                || self
                    .remote_monitor
                    .lease
                    .as_ref()
                    .is_some_and(|lease| !lease.is_current()))
        {
            self.invalidate_remote_monitor();
        }
        let current = self.current_filer_tab().map(str::to_owned);
        if current != self.filer_context_tab {
            self.monitor_selected_process = None;
            self.monitor_process_target = None;
            self.filer_context_tab = current;
            self.remote_filer.invalidate();
            self.filer.clear_selection();
            self.filer_operation = None;
            self.filer_operation_owner = None;
            self.filer_operation_paths.clear();
            self.filer_operation_snapshots.clear();
            self.filer_operation_directory = None;
            self.filer_row_context = None;
            if matches!(
                self.active_popover,
                Some(FloatingPopover::FilerMore | FloatingPopover::FilerRowContext)
            ) {
                self.active_popover = None;
            }
            if matches!(
                self.active_input,
                ActiveTextInput::FilerPath
                    | ActiveTextInput::FilerSearch
                    | ActiveTextInput::FilerOperation
            ) {
                self.active_input = ActiveTextInput::None;
                self.edit_field = ActiveTextInput::None;
                self.ime_marked = None;
            }
            self.filer.search_open = false;
            self.filer.search_query.clear();
            self.filer_path_draft = self.filer.current_dir.display().to_string();
            // Forget this tab's last observed directory so the next poll syncs
            // the panel to where the terminal actually is now.
            if let Some(id) = self.filer_context_tab.clone() {
                self.terminal_cwds.remove(&id);
            }
        }
    }
}

impl Workbench {
    pub(in crate::shell) fn open_filer_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_popovers();
        if !self.local_filer_allowed() {
            self.status_message =
                tr("Switch to a local terminal to access local files.").to_owned();
            cx.notify();
            return;
        }
        if self.layout.focus_mode {
            self.exit_focus_mode(window, cx);
        }
        self.layout.terminal_fullscreen = false;
        if !self.is_dock_view_visible(DockPanelView::Filer) {
            self.open_dock_view_in_zone(DockZone::Left, DockPanelView::Filer);
        }
        self.filer.search_open = true;
        self.active_input = ActiveTextInput::FilerSearch;
        self.edit_field = ActiveTextInput::None;
        self.input_caret_on = true;
        window.focus(&self.filer_focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn refresh_filer(&mut self, cx: &mut Context<Self>) {
        if !self.local_filer_allowed() {
            return;
        }
        self.status_message = match self.filer.refresh() {
            Ok(()) => tr("Folder refreshed").to_owned(),
            Err(err) => {
                tr("Could not refresh folder: {error}").replace("{error}", &err.to_string())
            }
        };
        cx.notify();
    }

    pub(in crate::shell) fn open_filer_selection(&mut self, cx: &mut Context<Self>) {
        if !self.local_filer_allowed() {
            return;
        }
        let Some(path) = self.filer.selected_path.clone() else {
            return;
        };
        if path.is_dir() {
            self.filer.navigate_to(path);
            self.filer_path_draft = self.filer.current_dir.display().to_string();
        } else if let Err(err) = open::that_detached(&path) {
            self.status_message =
                tr("Could not open file: {error}").replace("{error}", &err.to_string());
        }
        cx.notify();
    }

    /// Local row menu actions (the SFTP menu is handled by its backend).
    pub(in crate::shell) fn handle_local_filer_row_action(
        &mut self,
        action: usize,
        target: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let directory = self.filer.current_dir.clone();
        let target = target.to_path_buf();
        match action {
            0 => self.open_filer_selection(cx),
            1 => self.begin_filer_operation(FilerOperation::Rename, window, cx),
            2 => self.begin_filer_operation(FilerOperation::Delete, window, cx),
            3 => self.begin_filer_operation(FilerOperation::Move, window, cx),
            4 => self.begin_filer_operation(FilerOperation::Copy, window, cx),
            5 => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    target.to_string_lossy().into_owned(),
                ));
                self.status_message = tr("Path copied").to_owned();
            }
            6 => self.begin_filer_operation(FilerOperation::CreateFolder, window, cx),
            // Upload belongs to listings that are not the local filesystem.
            8 => {
                if let Some(home) = std::env::var_os("HOME") {
                    self.filer.navigate_to(home);
                    self.filer_path_draft = self.filer.current_dir.display().to_string();
                }
            }
            9 => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    directory.to_string_lossy().into_owned(),
                ));
                self.status_message = tr("Folder path copied").to_owned();
            }
            10 => self.refresh_filer(cx),
            _ => {}
        }
        cx.notify();
    }
}

impl Workbench {
    pub(in crate::shell) fn filer_menu_item(
        id: &'static str,
        icon: IconName,
        label: &'static str,
        shortcut: &'static str,
        enabled: bool,
        ui: &UiTokens,
    ) -> gpui::Stateful<gpui::Div> {
        create_menu_row(id, gpui::transparent_black())
            .pr(px(10.0))
            .gap(px(8.0))
            .when(enabled, |el| {
                el.cursor_pointer().hover(|s| s.bg(to_hsla(ui.menu_hover)))
            })
            .when(!enabled, |el| el.opacity(0.45))
            .child(create_icon(icon, 14.0, to_hsla(ui.muted)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(metroterm_ui::ui_text_size(11.5))
                    .text_color(to_hsla(ui.ink))
                    .child(tr_legacy(label)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(metroterm_ui::ui_text_size(11.0))
                    .text_color(to_hsla(ui.muted))
                    .child(shortcut),
            )
    }

    pub(in crate::shell) fn begin_filer_operation(
        &mut self,
        op: FilerOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        dismiss_metro_tooltips(cx);
        self.close_popovers();
        self.cancel_remote_batch();
        if self.filer_batch_in_progress {
            self.status_message = tr("A file batch is already in progress.").to_owned();
            cx.notify();
            return;
        }
        if !self.local_filer_allowed() {
            // SFTP supports New folder and Rename through the same dialog; the
            // batch verbs (delete/copy/move/permissions) go through
            // `begin_remote_batch` instead.
            if !self.filer_is_remote()
                || !matches!(op, FilerOperation::CreateFolder | FilerOperation::Rename)
            {
                self.status_message =
                    tr("Switch to a local terminal to access local files.").to_owned();
                cx.notify();
                return;
            }
            if op == FilerOperation::Rename && self.remote_filer.selected.len() != 1 {
                self.status_message = tr("This operation supports one item at a time.").to_owned();
                cx.notify();
                return;
            }
            self.filer_operation_text = if op == FilerOperation::Rename {
                self.remote_filer
                    .selected
                    .iter()
                    .next()
                    .cloned()
                    .unwrap_or_default()
            } else {
                String::new()
            };
            self.filer_operation = Some(op);
            self.filer_operation_owner = None;
            self.status_message.clear();
            self.active_input = ActiveTextInput::FilerOperation;
            self.input_caret_on = true;
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if op == FilerOperation::Rename && self.filer.selected_paths.len() > 1 {
            self.status_message = tr("This operation supports one item at a time.").to_owned();
            cx.notify();
            return;
        }
        self.filer_operation_paths = self.filer.selected_paths.iter().cloned().collect();
        self.filer_operation_paths.sort();
        self.filer_operation_snapshots.clear();
        if matches!(
            op,
            FilerOperation::Delete
                | FilerOperation::Copy
                | FilerOperation::Move
                | FilerOperation::Permissions
        ) {
            let snapshots: Option<Vec<_>> = self
                .filer_operation_paths
                .iter()
                .map(|path| {
                    self.filer
                        .entries
                        .iter()
                        .find(|entry| &entry.path == path)
                        .and_then(|entry| entry.snapshot.clone())
                })
                .collect();
            let Some(snapshots) = snapshots.filter(|values| !values.is_empty()) else {
                self.status_message =
                    tr("Selection snapshot is unavailable; refresh and retry.").to_owned();
                cx.notify();
                return;
            };
            self.filer_operation_snapshots = snapshots;
        }
        self.filer_operation_directory = Some(self.filer.current_dir.clone());
        self.status_message.clear();
        self.filer_operation_text = if op == FilerOperation::Rename {
            self.filer
                .selected_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            String::new()
        };
        self.filer_operation = Some(op);
        self.filer_operation_owner =
            LocalFilerOperationLease::acquire(self.local_filer_allowed(), self.current_filer_tab());
        self.active_input = if op == FilerOperation::Delete {
            ActiveTextInput::None
        } else {
            ActiveTextInput::FilerOperation
        };
        self.input_caret_on = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(in crate::shell) fn submit_filer_operation(&mut self, cx: &mut Context<Self>) {
        use std::path::Path;
        let Some(op) = self.filer_operation else {
            return;
        };
        if self.remote_batch_pending() {
            self.submit_remote_batch(cx);
            return;
        }
        if self.filer_is_remote() {
            self.submit_remote_single_operation(op, cx);
            return;
        }
        if !self.filer_operation_owner.as_ref().is_some_and(|lease| {
            lease.permits(self.local_filer_allowed(), self.current_filer_tab())
        }) {
            self.filer_operation = None;
            self.filer_operation_owner = None;
            self.active_input = ActiveTextInput::None;
            self.status_message =
                tr("File operation cancelled because the active terminal changed.").to_owned();
            cx.notify();
            return;
        }
        let input = self.filer_operation_text.trim();
        if self.filer_operation_directory.as_ref() != Some(&self.filer.current_dir) {
            self.filer_operation = None;
            self.filer_operation_owner = None;
            self.filer_operation_paths.clear();
            self.filer_operation_snapshots.clear();
            self.status_message =
                tr("File operation cancelled because the folder changed.").to_owned();
            cx.notify();
            return;
        }
        if matches!(
            op,
            FilerOperation::Delete
                | FilerOperation::Copy
                | FilerOperation::Move
                | FilerOperation::Permissions
        ) {
            let action = match op {
                FilerOperation::Delete => local_batch::BatchAction::Delete,
                FilerOperation::Copy => local_batch::BatchAction::Copy,
                FilerOperation::Permissions => {
                    let mode = u32::from_str_radix(input, 8)
                        .ok()
                        .filter(|value| *value <= 0o777 && !input.is_empty() && input.len() <= 3);
                    let Some(mode) = mode else {
                        self.status_message = format!(
                            "{}: {}",
                            tr("File operation failed"),
                            tr("Enter an octal mode from 000 to 777.")
                        );
                        cx.notify();
                        return;
                    };
                    local_batch::BatchAction::Permissions(mode)
                }
                _ => local_batch::BatchAction::Move,
            };
            let destination = if matches!(
                action,
                local_batch::BatchAction::Delete | local_batch::BatchAction::Permissions(_)
            ) {
                None
            } else if input.is_empty() {
                self.status_message = tr("Enter a destination folder path.").to_owned();
                cx.notify();
                return;
            } else {
                Some(std::path::PathBuf::from(input))
            };
            let directory = self.filer.current_dir.clone();
            let paths = std::mem::take(&mut self.filer_operation_paths);
            let snapshots = std::mem::take(&mut self.filer_operation_snapshots);
            let owner = self.filer_operation_owner.take();
            self.filer_operation = None;
            self.active_input = ActiveTextInput::None;
            self.filer_batch_in_progress = true;
            self.status_message = tr("File batch in progress...").to_owned();
            let work_directory = directory.clone();
            cx.spawn(async move |weak, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        local_batch::execute_with_snapshots(
                            action,
                            &work_directory,
                            &paths,
                            destination.as_deref(),
                            &snapshots,
                        )
                    })
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    this.filer_batch_in_progress = false;
                    if owner.as_ref().is_some_and(|lease| {
                        lease.permits(this.local_filer_allowed(), this.current_filer_tab())
                    }) && this.filer.current_dir == directory
                    {
                        this.filer.clear_selection();
                        let _ = this.filer.refresh();
                    }
                    this.status_message = match result {
                        Ok(n) => format!("{}: {n}", tr("File operation completed")),
                        Err(err) => format!("{}: {err}", tr("File operation failed")),
                    };
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return;
        }
        let result: Result<(), String> = (|| {
            if self.filer.remote_mode {
                return Err(tr("Remote file operations are unavailable.").to_owned());
            }
            if op == FilerOperation::CreateFolder {
                let p = Path::new(input);
                if input.is_empty()
                    || p.components().count() != 1
                    || !matches!(p.components().next(), Some(std::path::Component::Normal(_)))
                {
                    return Err(tr("Enter a valid folder name.").to_owned());
                }
                return std::fs::create_dir(self.filer.current_dir.join(p))
                    .map_err(|e| e.to_string());
            }
            let source = self
                .filer
                .selected_path
                .clone()
                .ok_or_else(|| tr("Select a file first.").to_owned())?;
            // CreateFolder and Rename are the only operations not dispatched above.
            let p = Path::new(input);
            if input.is_empty()
                || p.components().count() != 1
                || !matches!(p.components().next(), Some(std::path::Component::Normal(_)))
            {
                return Err(tr("Enter a valid name.").to_owned());
            }
            let dest = source
                .parent()
                .ok_or_else(|| tr("Invalid source path.").to_owned())?
                .join(p);
            rename_without_overwrite(&source, &dest).map_err(|e| e.to_string())
        })();
        match result {
            Ok(()) => {
                self.filer_operation = None;
                self.active_input = ActiveTextInput::None;
                self.filer.clear_selection();
                let _ = self.filer.refresh();
                self.status_message = tr("File operation completed").to_owned();
            }
            Err(err) => {
                self.status_message = format!("{}: {err}", tr("File operation failed"));
            }
        }
        cx.notify();
    }

    pub(in crate::shell) fn render_filer_operation(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let op = self.filer_operation.unwrap_or(FilerOperation::CreateFolder);
        let title = match op {
            FilerOperation::CreateFolder => "New folder",
            FilerOperation::Rename => "Rename",
            FilerOperation::Delete => "Confirm deletion",
            FilerOperation::Move => "Move to folder",
            FilerOperation::Copy => "Copy to folder",
            FilerOperation::Permissions => "Change permissions...",
        };
        let hint = match op {
            FilerOperation::Delete if self.remote_batch_pending() => {
                tr("Permanently delete {count} remote items and all directory contents? Concurrent replacement may affect other files. This cannot be undone.").replace("{count}", &self.remote_batch_count().to_string())
            }
            FilerOperation::Copy if self.remote_batch_pending() => tr("Destination folder; copies directories, regular files and symbolic links without following links.").to_owned(),
            FilerOperation::Permissions if self.remote_batch_pending() => tr("Mode 000–777; files and directories only. Concurrent replacement may affect a different target.").to_owned(),
            FilerOperation::Delete if self.filer_operation_paths.len() > 1 => {
                if self.language == Language::English {
                    format!(
                        "Permanently delete {} selected items? This cannot be undone.",
                        self.filer_operation_paths.len()
                    )
                } else {
                    format!(
                        "永久删除选中的 {} 项？此操作无法撤销。",
                        self.filer_operation_paths.len()
                    )
                }
            }
            FilerOperation::Delete => {
                let path = self
                    .filer
                    .selected_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                if self.language == Language::English {
                    format!("Permanently delete {path}? This cannot be undone.")
                } else {
                    format!("永久删除 {path}？此操作无法撤销。")
                }
            }
            FilerOperation::Move | FilerOperation::Copy => {
                tr("Enter an absolute or relative destination path:").to_owned()
            }
            FilerOperation::Permissions if cfg!(windows) => tr("Windows: enter mode 000–777. This replaces the ACL and disables inheritance; accounts may lose access. Mapping is approximate; unsupported modes are rejected.").to_owned(),
            FilerOperation::Permissions => tr("Enter an octal mode from 000 to 777.").to_owned(),
            _ => tr("Enter a name:").to_owned(),
        };
        div()
            .id("filer-operation-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(gpui::black().opacity(0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.active_input = ActiveTextInput::None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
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
                        tr("Files"),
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
                            .when(op != FilerOperation::Delete, |el| {
                                el.child(
                                    div()
                                        .id("filer-operation-input")
                                        .relative()
                                        .when(
                                            self.active_input == ActiveTextInput::FilerOperation,
                                            |el| {
                                                el.child(ime::anchor(
                                                    cx.entity(),
                                                    self.focus_handle.clone(),
                                                ))
                                            },
                                        )
                                        .h(px(26.0))
                                        .px(px(8.0))
                                        .bg(to_hsla(ui.control_bg))
                                        .border_1()
                                        .border_color(to_hsla(
                                            if self.layout.theme_mode != MetroThemeMode::Dark
                                                || self.active_input
                                                    == ActiveTextInput::FilerOperation
                                            {
                                                ui.control_focus
                                            } else {
                                                ui.control_line
                                            },
                                        ))
                                        .when(
                                            self.layout.theme_mode == MetroThemeMode::Dark,
                                            |el| {
                                                el.hover(|s| {
                                                    s.border_color(to_hsla(ui.control_focus))
                                                        .bg(to_hsla(ui.control_hover))
                                                })
                                            },
                                        )
                                        .overflow_hidden()
                                        .flex()
                                        .items_center()
                                        .text_size(metroterm_ui::ui_text_size(12.0))
                                        .text_color(to_hsla(ui.ink))
                                        .cursor_text()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            window.focus(&this.focus_handle, cx);
                                            this.active_input = ActiveTextInput::FilerOperation;
                                            this.edit_field = ActiveTextInput::None;
                                            cx.notify();
                                        }))
                                        .child(self.interactive_edit_value(
                                            ActiveTextInput::FilerOperation,
                                            self.filer_operation_text.clone(),
                                            0,
                                            self.edit_value_view(
                                                ActiveTextInput::FilerOperation,
                                                &self.filer_operation_text,
                                                &self.filer_operation_text,
                                            ),
                                            cx.entity(),
                                            self.focus_handle.clone(),
                                        )),
                                )
                            })
                            .when(
                                self.status_message.starts_with(tr("File operation failed")),
                                |el| {
                                    el.child(
                                        div()
                                            .text_size(metroterm_ui::ui_text_size(12.0))
                                            .text_color(to_hsla(ui.ink))
                                            .child(self.status_message.clone()),
                                    )
                                },
                            ),
                    )
                    .child(
                        create_dialog_footer(ui)
                            .child(
                                create_dialog_secondary_button("filer-operation-cancel", ui)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.filer_operation = None;
                                        this.cancel_remote_batch();
                                        this.active_input = ActiveTextInput::None;
                                        cx.notify();
                                    }))
                                    .child(tr("Cancel")),
                            )
                            .child(
                                (if matches!(op, FilerOperation::Delete) {
                                    create_dialog_danger_button("filer-operation-confirm", ui)
                                } else {
                                    create_dialog_primary_button("filer-operation-confirm", ui)
                                })
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.submit_filer_operation(cx)),
                                )
                                .child(tr(
                                    if matches!(op, FilerOperation::Delete) {
                                        "Delete"
                                    } else {
                                        "OK"
                                    },
                                )),
                            ),
                    ),
            )
    }
}

pub(in crate::shell) fn filer_column_label(column: FilerSortBy) -> &'static str {
    tr(match column {
        FilerSortBy::Name => "Name",
        FilerSortBy::Modified => "Date Modified",
        FilerSortBy::Type => "Type",
        FilerSortBy::Size => "Size",
        FilerSortBy::Permissions => "Permissions",
        FilerSortBy::Owner => "Owner",
        FilerSortBy::Group => "User group",
    })
}

pub(in crate::shell) fn localized_filer_type(legacy: &str) -> String {
    if legacy == "文件" {
        return tr("Regular file").to_owned();
    }
    let translated = tr_legacy(legacy);
    if metroterm_i18n::language() == Language::English && translated == legacy {
        if let Some(extension) = legacy.strip_suffix(" 文件") {
            return tr("{extension} file").replace("{extension}", extension);
        }
    }
    translated.to_owned()
}
