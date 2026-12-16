//! Local filesystem transport for the shared Files panel: raw rows plus the
//! small navigation primitives. All behaviour lives in `shell_filer_view.rs`.
use super::*;
use gpui::Point;

/// Zero-sized backend for local tabs.
pub(in crate::shell) struct LocalFiler;

impl FilerSource for LocalFiler {
    fn path_text(&self, wb: &Workbench) -> String {
        wb.filer_path_draft.clone()
    }

    fn rows(&self, wb: &Workbench) -> Vec<FilerRow> {
        wb.filer
            .visible_entries()
            .into_iter()
            .take(250)
            .map(|entry| FilerRow {
                key: entry.path.to_string_lossy().into_owned(),
                name: entry.name.clone(),
                is_dir: entry.is_dir_target,
                is_symlink: entry.kind == metroterm_filer::FileKind::Symlink,
                is_hidden: entry.hidden,
                modified_epoch_secs: entry.modified_epoch_secs,
                size_bytes: (!entry.is_dir_target).then_some(entry.size_bytes),
                permissions: entry.permissions.clone(),
                owner: entry.owner.clone(),
                group: entry.group.clone(),
                extension_name: if entry.is_dir_target {
                    String::new()
                } else {
                    entry.name.clone()
                },
            })
            .collect()
    }

    fn selected(&self, wb: &Workbench) -> HashSet<String> {
        wb.filer
            .selected_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    fn sort(&self, wb: &Workbench) -> (FilerSortBy, bool) {
        (wb.filer.sort_by, wb.filer.sort_ascending)
    }
}

impl FilerBackend for LocalFiler {
    fn open_dir(&self, wb: &mut Workbench, key: &str, _cx: &mut Context<Workbench>) {
        wb.filer.navigate_to(std::path::PathBuf::from(key));
        wb.filer_path_draft = wb.filer.current_dir.display().to_string();
    }

    fn navigate(&self, wb: &mut Workbench, path: &str, _cx: &mut Context<Workbench>) {
        wb.filer.navigate_to(std::path::PathBuf::from(path));
        wb.filer_path_draft = wb.filer.current_dir.display().to_string();
    }

    fn up(&self, wb: &mut Workbench, _cx: &mut Context<Workbench>) {
        wb.filer.navigate_up();
        wb.filer_path_draft = wb.filer.current_dir.display().to_string();
    }

    fn back(&self, wb: &mut Workbench) {
        wb.filer.navigate_back();
        wb.filer_path_draft = wb.filer.current_dir.display().to_string();
    }

    fn refresh(&self, wb: &mut Workbench, _cx: &mut Context<Workbench>) {
        let _ = wb.filer.refresh();
    }

    fn select(&self, wb: &mut Workbench, key: &str, control: bool, shift: bool) {
        wb.filer
            .select_path(std::path::Path::new(key), control, shift);
    }

    fn cycle_sort(&self, wb: &mut Workbench, column: FilerSortBy) {
        wb.filer.cycle_sort(column);
    }

    fn context(
        &self,
        wb: &mut Workbench,
        key: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if !wb.local_filer_allowed() {
            return;
        }
        cx.stop_propagation();
        dismiss_metro_tooltips(cx);
        wb.close_popovers();
        let path = std::path::PathBuf::from(key);
        wb.filer.select_path(&path, false, false);
        let Some(lease) =
            LocalFilerOperationLease::acquire(wb.local_filer_allowed(), wb.current_filer_tab())
        else {
            return;
        };
        wb.filer_row_context = Some((path, wb.filer.current_dir.clone(), Some(lease)));
        wb.filer_row_context_pos = (position.x / px(1.0), position.y / px(1.0));
        wb.active_popover = Some(FloatingPopover::FilerRowContext);
        wb.bump_menu_anim();
        wb.show_workbench_popup(FloatingPopover::FilerRowContext, window, cx);
        wb.active_input = ActiveTextInput::None;
        window.focus(&wb.filer_focus_handle, cx);
        cx.notify();
    }

    fn supports_terminal_follow(&self) -> bool {
        true
    }

    fn terminal_folder(&self, wb: &Workbench, cx: &App) -> Option<String> {
        let _ = wb;
        wb.active_terminal_cwd_any(cx)
            .map(|cwd| cwd.display().to_string())
    }

    fn send_paths(&self, wb: &Workbench) -> Vec<String> {
        let mut selected: Vec<_> = wb
            .filer
            .selected_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        selected.sort();
        if selected.is_empty() {
            vec![wb.filer.current_dir.to_string_lossy().into_owned()]
        } else {
            selected
        }
    }

    fn row_menu(&self, wb: &Workbench, target: &std::path::Path) -> Vec<FilerMenuRow> {
        let is_dir = wb
            .filer
            .entries
            .iter()
            .find(|entry| entry.path == target)
            .is_some_and(|entry| entry.is_dir_target);
        filer_row_menu(
            is_dir,
            FilerRowMenuCaps {
                selected: wb.filer.selected_path.is_some(),
                can_mutate: wb.local_filer_allowed(),
                can_rename: wb.local_filer_allowed(),
                can_create_folder: wb.local_filer_allowed(),
                can_download: false,
                can_upload: false,
                has_home: std::env::var_os("HOME").is_some(),
            },
        )
    }

    fn row_action(
        &self,
        wb: &mut Workbench,
        action: usize,
        target: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        wb.handle_local_filer_row_action(action, target, window, cx);
    }
    fn more_rows(&self, wb: &Workbench) -> Vec<FilerMenuRow> {
        let local = wb.local_filer_allowed();
        filer_more_menu_base(FilerRowMenuCaps {
            selected: wb.filer.selected_path.is_some(),
            can_mutate: local,
            can_rename: local,
            can_create_folder: local,
            can_download: false,
            can_upload: false,
            has_home: std::env::var_os("HOME").is_some(),
        })
        .into_iter()
        .map(|mut row| {
            if row.action == 8 {
                row.icon = if wb.filer.show_hidden {
                    IconName::Check
                } else {
                    IconName::Eye
                };
            }
            row
        })
        .collect()
    }

    fn more_action(
        &self,
        wb: &mut Workbench,
        action: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if action != 0 && !wb.local_filer_allowed() {
            wb.close_popovers();
            return;
        }
        match action {
            0 => wb.open_filer_search(window, cx),
            1 => wb.begin_filer_operation(FilerOperation::CreateFolder, window, cx),
            2..=5 if wb.filer.selected_path.is_some() => {
                let op = match action {
                    2 => FilerOperation::Rename,
                    3 => FilerOperation::Delete,
                    4 => FilerOperation::Move,
                    _ => FilerOperation::Copy,
                };
                wb.begin_filer_operation(op, window, cx);
            }
            9 if wb.filer.selected_path.is_some() => {
                wb.begin_filer_operation(FilerOperation::Permissions, window, cx)
            }
            6 => {
                wb.close_popovers();
                if let Ok(home) = std::env::var("HOME") {
                    wb.filer.navigate_to(home);
                    wb.filer_path_draft = wb.filer.current_dir.display().to_string();
                }
            }
            7 => {
                wb.close_popovers();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    wb.filer.current_dir.to_string_lossy().into_owned(),
                ));
                wb.status_message = tr("Folder path copied").to_owned();
            }
            8 => {
                wb.close_popovers();
                wb.filer.toggle_hidden();
            }
            _ => {}
        }
    }
}
