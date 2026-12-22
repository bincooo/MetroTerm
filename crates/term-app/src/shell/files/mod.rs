//! Application adapter for the Files panel crate: host services and panel
//! plugin adapter. Host callbacks defer layout-mutating work to avoid nested
//! entity leases.
use super::*;
use term_core::SharedSshLease;
use term_files::{FilerMenuRow, FilesPopup, FilesSource, Host as FilesHost, Panel as FilesPanel};

pub(in crate::shell) struct FilesHostAdapter {
    workbench: WeakEntity<Workbench>,
}

impl FilesHostAdapter {
    pub(in crate::shell) fn new(workbench: WeakEntity<Workbench>) -> Self {
        Self { workbench }
    }
}

fn popup_kind(popup: FilesPopup) -> FloatingPopover {
    match popup {
        FilesPopup::More => FloatingPopover::FilerMore,
        FilesPopup::RowContext => FloatingPopover::FilerRowContext,
        FilesPopup::BlankContext => FloatingPopover::FilerBlankContext,
    }
}

impl FilesHost for FilesHostAdapter {
    fn theme(&self, cx: &App) -> MetroTheme {
        self.workbench
            .upgrade()
            .map(|wb| wb.read(cx).theme.clone())
            .unwrap_or_else(|| MetroTheme::for_mode(MetroThemeMode::Dark))
    }

    fn is_locked(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).lock_state.lock_view.is_some())
    }

    fn source(&self, cx: &App) -> FilesSource {
        let Some(wb) = self.workbench.upgrade() else {
            return FilesSource::default();
        };
        let wb = wb.read(cx);
        let tab = wb.tabs.get(wb.active_tab_idx);
        let is_ssh = tab.is_some_and(|tab| tab.profile.transport == TransportKind::Ssh);
        let sftp_enabled = tab.is_some_and(|tab| tab.profile.sftp_enabled);
        let remote = is_ssh && sftp_enabled;
        let tab_permits_local = tab.is_some_and(|tab| tab.profile.transport.permits_local_filer());
        let (session_alive, ssh_lease): (bool, Option<SharedSshLease>) =
            tab.map_or((false, None), |tab| {
                let session = &tab.primary_view.read(cx).session;
                (session.is_alive(), session.shared_ssh())
            });
        let windows_target =
            cfg!(windows) && tab.is_some_and(|tab| tab.profile.transport == TransportKind::Local);
        FilesSource {
            workspace: wb.current_window,
            tab_id: tab.map(|tab| tab.id.clone()),
            is_ssh,
            sftp_enabled,
            remote,
            tab_permits_local,
            session_alive,
            ssh_lease,
            windows_target,
        }
    }

    fn is_panel_visible(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).is_dock_view_visible(DockPanelView::Filer))
    }

    fn active_terminal_cwd(&self, cx: &App) -> Option<(String, std::path::PathBuf)> {
        let wb = self.workbench.upgrade()?;
        let wb = wb.read(cx);
        let tab = wb.tabs.get(wb.active_tab_idx)?;
        let cwd = tab.primary_view.read(cx).session.current_cwd()?;
        Some((tab.id.clone(), cwd))
    }

    fn active_terminal_identity(&self, cx: &App) -> Option<(String, String)> {
        let wb = self.workbench.upgrade()?;
        let wb = wb.read(cx);
        let tab = wb.tabs.get(wb.active_tab_idx)?;
        Some((
            tab.profile.transport.badge().to_string(),
            tab.profile.host.clone(),
        ))
    }

    fn reveal_panel(&self, window: &mut Window, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                if wb.layout.focus_mode {
                    wb.exit_focus_mode(window, cx);
                }
                wb.layout.terminal_fullscreen = false;
                if !wb.is_dock_view_visible(DockPanelView::Filer) {
                    wb.open_dock_view_in_zone(DockZone::Left, DockPanelView::Filer, cx);
                }
            });
        }
    }

    fn focus_active_terminal(&self, window: &mut Window, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                if let Some(tab) = wb.tabs.get(wb.active_tab_idx) {
                    let focus = tab.primary_view.read(cx).focus_handle.clone();
                    window.focus(&focus, cx);
                } else {
                    window.focus(&wb.focus_handle, cx);
                }
            });
        }
    }

    fn set_status(&self, cx: &mut App, message: String) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                wb.status_message = message;
                cx.notify();
            });
        }
    }

    fn status_message(&self, cx: &App) -> String {
        self.workbench
            .upgrade()
            .map(|wb| wb.read(cx).status_message.clone())
            .unwrap_or_default()
    }

    fn open_path(&self, path: &std::path::Path, _cx: &mut App) -> Result<(), String> {
        open::that_detached(path).map_err(|err| err.to_string())
    }

    fn write_clipboard(&self, cx: &mut App, text: String) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
    }

    fn send_to_terminal(&self, text: String, cx: &mut App) -> bool {
        let Some(wb) = self.workbench.upgrade() else {
            return false;
        };
        let session = {
            let wb = wb.read(cx);
            let Some(tab) = wb.tabs.get(wb.active_tab_idx) else {
                return false;
            };
            tab.primary_view.read(cx).session.clone()
        };
        if !session.is_alive() {
            return false;
        }
        session.send_paste(text);
        true
    }

    fn popup_open(&self, popup: FilesPopup, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).active_popover == Some(popup_kind(popup)))
    }

    fn open_popup(&self, popup: FilesPopup, window: &mut Window, cx: &mut App) {
        let Some(wb) = self.workbench.upgrade() else {
            return;
        };
        let kind = popup_kind(popup);
        // Run after the panel's own update ends so the popover layout can read
        // the panel state and the Workbench stays free for host callbacks.
        window.defer(cx, move |window, app| {
            wb.update(app, |wb, cx| {
                term_ui::dismiss_metro_tooltips(cx);
                wb.close_popovers();
                wb.active_popover = Some(kind);
                wb.bump_menu_anim();
                wb.show_workbench_popup(kind, window, cx);
                wb.active_input = ActiveTextInput::None;
                cx.notify();
            });
        });
    }

    fn close_popovers(&self, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                wb.close_popovers();
                cx.notify();
            });
        }
    }

    fn close_filer_popovers(&self, cx: &mut App) {
        if let Some(wb) = self.workbench.upgrade() {
            wb.update(cx, |wb, cx| {
                if matches!(
                    wb.active_popover,
                    Some(
                        FloatingPopover::FilerMore
                            | FloatingPopover::FilerRowContext
                            | FloatingPopover::FilerBlankContext
                    )
                ) {
                    wb.close_popovers();
                    cx.notify();
                }
            });
        }
    }

    fn has_open_popover(&self, cx: &App) -> bool {
        self.workbench
            .upgrade()
            .is_some_and(|wb| wb.read(cx).has_open_popover())
    }

    fn dismiss_tooltips(&self, cx: &mut App) {
        term_ui::dismiss_metro_tooltips(cx);
    }
}

pub(in crate::shell) struct FilesPanelAdapter {
    entity: Entity<FilesPanel>,
}

impl FilesPanelAdapter {
    pub(in crate::shell) fn new(entity: Entity<FilesPanel>) -> Self {
        Self { entity }
    }
}

impl PanelPlugin for FilesPanelAdapter {
    fn view(&self) -> DockPanelView {
        DockPanelView::Filer
    }

    fn label_key(&self) -> &'static str {
        "Files"
    }

    fn swatch(&self) -> ColorRgba {
        DockPanelView::Filer.swatch_color()
    }

    fn show_in_switcher(&self) -> bool {
        true
    }

    fn focus_handle(&self, _wb: &Workbench, cx: &App) -> FocusHandle {
        self.entity.read(cx).focus_handle()
    }

    fn render_body(&self, _wb: &Workbench, _cx: &mut Context<Workbench>) -> gpui::AnyElement {
        self.entity.clone().into_any_element()
    }
}

impl Workbench {
    /// Transport flags for the Files panel, computed from Workbench fields so
    /// they are safe while a Workbench update is active.
    fn files_flags(&self, cx: &App) -> (bool, bool, Option<String>, bool) {
        let panel = self.files_panel.read(cx);
        let tab = self.tabs.get(self.active_tab_idx);
        let remote = tab.is_some_and(|tab| {
            tab.profile.transport == TransportKind::Ssh && tab.profile.sftp_enabled
        });
        let local_allowed = panel
            .local_allowed_for(tab.is_some_and(|tab| tab.profile.transport.permits_local_filer()));
        (
            remote,
            local_allowed,
            tab.map(|tab| tab.id.clone()),
            std::env::var_os("HOME").is_some(),
        )
    }

    pub(in crate::shell) fn filer_local_allowed(&self, cx: &App) -> bool {
        self.files_flags(cx).1
    }

    pub(in crate::shell) fn notify_filer_tab_changed(&mut self, cx: &mut Context<Self>) {
        let panel = self.files_panel.clone();
        cx.defer(move |cx| {
            panel.update(cx, |panel, pcx| panel.on_tab_changed(pcx));
        });
    }

    pub(in crate::shell) fn filer_navigate_to(
        &mut self,
        path: impl Into<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let path = path.into();
        self.files_panel
            .update(cx, |panel, pcx| panel.navigate_to(path, pcx));
    }

    pub(in crate::shell) fn filer_cancel_remote_batch(&mut self, cx: &mut Context<Self>) {
        self.files_panel
            .update(cx, |panel, _| panel.cancel_remote_batch());
    }

    pub(in crate::shell) fn filer_cancel_remote_transfer(&mut self, cx: &mut Context<Self>) {
        self.files_panel
            .update(cx, |panel, _| panel.cancel_remote_transfer());
    }

    pub(in crate::shell) fn filer_dismiss_operation(&mut self, cx: &mut Context<Self>) {
        self.files_panel
            .update(cx, |panel, pcx| panel.dismiss_operation(pcx));
    }

    pub(in crate::shell) fn files_operation_overlay_open(&self, cx: &App) -> bool {
        let panel = self.files_panel.read(cx);
        let local_allowed = panel.local_allowed_for(
            self.tabs
                .get(self.active_tab_idx)
                .is_some_and(|tab| tab.profile.transport.permits_local_filer()),
        );
        panel.operation_overlay_open(local_allowed)
    }

    pub(in crate::shell) fn filer_more_menu_rows(&self, cx: &App) -> Vec<FilerMenuRow> {
        let (remote, local_allowed, _, home) = self.files_flags(cx);
        self.files_panel
            .read(cx)
            .more_menu_rows(remote, local_allowed, home)
    }

    pub(in crate::shell) fn files_row_context_menu_rows(&self, cx: &App) -> Vec<FilerMenuRow> {
        let (remote, local_allowed, _, home) = self.files_flags(cx);
        self.files_panel
            .read(cx)
            .current_row_context_menu_rows(remote, local_allowed, home)
    }

    pub(in crate::shell) fn files_row_context_valid(&self, cx: &App) -> bool {
        let (remote, local_allowed, tab_id, _) = self.files_flags(cx);
        self.files_panel.read(cx).current_row_context_valid(
            remote,
            local_allowed,
            tab_id.as_deref(),
        )
    }

    pub(in crate::shell) fn filer_remove_terminal_cwd(
        &mut self,
        tab_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.files_panel
            .update(cx, |panel, _| panel.forget_terminal_cwd(tab_id));
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_filer_more_popover_panel(
        &self,
        geom: &WorkbenchGeometry,
        win_w: f32,
        win_h: f32,
        content_left: f32,
        content_top: f32,
        anim_seq: u64,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let ui = self.theme.ui;
        let menu_w = FILER_MENU_WIDTH;
        let rows = self.filer_more_menu_rows(&*cx);
        let separators = rows.iter().filter(|row| row.separator_before).count();
        let menu_h = popup_menu_height_at_scale(rows.len(), separators, scale);
        let bounds = self.files_panel.read(&*cx).more_bounds();
        let (left_x, _, top_y, opens_down) = if let Some(b) = bounds {
            Self::popup_rect_for_bounds(b, content_left, content_top, menu_w, menu_h, win_w, win_h)
        } else {
            (
                (geom.left_panel.right() - menu_w - 6.0).max(6.0),
                menu_w,
                90.0,
                true,
            )
        };
        self.files_panel.update(cx, |panel, pcx| {
            panel.render_more_popover_menu(
                &ui, rows, left_x, top_y, menu_w, menu_h, win_h, opens_down, anim_seq, pcx,
            )
        })
    }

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
                    .text_size(term_ui::ui_text_size(11.5))
                    .text_color(to_hsla(ui.ink))
                    .child(i18n(label)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(term_ui::ui_text_size(11.0))
                    .text_color(to_hsla(ui.muted))
                    .child(shortcut),
            )
    }

    pub(in crate::shell) fn files_panel_focused(&self, window: &Window, cx: &App) -> bool {
        self.files_panel.read(cx).focus_handle().is_focused(window)
    }
}
