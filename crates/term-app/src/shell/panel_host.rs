//! Host services that every panel adapter provides the same way.
use super::*;

pub(in crate::shell) fn theme(workbench: &WeakEntity<Workbench>, cx: &App) -> MetroTheme {
    workbench
        .upgrade()
        .map(|wb| wb.read(cx).theme.clone())
        .unwrap_or_else(|| MetroTheme::for_mode(MetroThemeMode::Dark))
}

pub(in crate::shell) fn is_locked(workbench: &WeakEntity<Workbench>, cx: &App) -> bool {
    workbench
        .upgrade()
        .is_some_and(|wb| wb.read(cx).lock_state.lock_view.is_some())
}

pub(in crate::shell) fn set_status(
    workbench: &WeakEntity<Workbench>,
    cx: &mut App,
    message: String,
) {
    if let Some(wb) = workbench.upgrade() {
        wb.update(cx, |wb, cx| {
            wb.status_message = message;
            cx.notify();
        });
    }
}

pub(in crate::shell) fn close_popovers(workbench: &WeakEntity<Workbench>, cx: &mut App) {
    if let Some(wb) = workbench.upgrade() {
        wb.update(cx, |wb, cx| {
            wb.close_popovers();
            cx.notify();
        });
    }
}

/// Watch a docked panel's focus so its stale active-field flag is cleared when
/// the panel loses window focus or the window loses OS focus. Text and
/// selection data survive the blur.
pub(in crate::shell) fn observe_field_focus<T: Focusable + 'static>(
    panel: Entity<T>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
    clear: fn(&mut T) -> bool,
) {
    let focus_handle = panel.read(cx).focus_handle(cx);
    let blur_panel = panel.clone();
    cx.on_blur(&focus_handle, window, move |wb, _window, cx| {
        if wb.clear_panel_field(&blur_panel, clear, cx) {
            cx.notify();
        }
    })
    .detach();
    cx.observe_window_activation(window, move |wb, window, cx| {
        if !window.is_window_active() && wb.clear_panel_field(&panel, clear, cx) {
            cx.notify();
        }
    })
    .detach();
}

impl Workbench {
    /// Clear stale input focus on every docked panel. Called on the capture
    /// phase of a pointer-down before the clicked input reactivates itself, so
    /// clicking non-focusable chrome or another panel's background blurs the
    /// previously focused field like a web input.
    pub(in crate::shell) fn clear_dock_panel_fields(&mut self, cx: &mut Context<Self>) -> bool {
        let explorer = self.explorer_panel.clone();
        let session = self.session_panel.clone();
        let sender = self.sender_panel.clone();
        let files = self.files_panel.clone();
        let monitor = self.monitor_panel.clone();
        let cleared = [
            self.clear_panel_field(&explorer, |panel| panel.clear_stale_field(), cx),
            self.clear_panel_field(&session, |panel| panel.clear_stale_field(), cx),
            self.clear_panel_field(&sender, |panel| panel.clear_stale_field(), cx),
            self.clear_panel_field(&files, |panel| panel.clear_stale_field(), cx),
            self.clear_panel_field(&monitor, |panel| panel.clear_stale_field(), cx),
        ];
        cleared.into_iter().any(|cleared| cleared)
    }

    /// Clear stale input focus on one docked panel, notifying the panel and shell.
    fn clear_panel_field<T: 'static>(
        &mut self,
        panel: &Entity<T>,
        clear: fn(&mut T) -> bool,
        cx: &mut Context<Self>,
    ) -> bool {
        panel.update(cx, |panel, pcx| {
            let cleared = clear(panel);
            if cleared {
                pcx.notify();
            }
            cleared
        })
    }
}
