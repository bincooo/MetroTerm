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
