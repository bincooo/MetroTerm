//! X11 regression: the Filer search caret is driven by the single global
//! 530ms tick, resets on activity and hides when the panel loses focus.
use super::caret_support::{CaretPhaseState, click, key, run_panel_caret_phases};
use super::*;
use term_files::{FilerAction, FilesField};

/// The search caret is painted only while the field is active, the panel holds
/// window focus, the window is OS-active, the selection is collapsed and the
/// blink phase is visible — the same predicate the renderer uses.
fn caret_painted(wb: &Workbench, cx: &App, window: &Window) -> bool {
    let panel = wb.files_panel.read(cx);
    let text = panel.state().filer.search_query.clone();
    let (anchor, cursor) = panel.edit_selection(&text);
    let selection = (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)));
    panel.caret_paintable(
        FilesField::Search,
        CaretFocus::new(&panel.focus_handle(), window),
        selection,
    )
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn files_search_caret_blinks_resets_on_activity_and_hides_on_blur() {
    run_panel_caret_phases(
        160,
        "timed out waiting for files caret GUI phases".to_owned(),
        |wb, cx| {
            wb.files_panel.update(cx, |panel, _| {
                panel.state_mut().filer.search_open = true;
                panel.state_mut().filer.search_query = "abc".into();
            });
            wb.files_panel.clone()
        },
        CaretPhaseState::default(),
        move |state, wb, window, cx| match state.phase {
            0 => {
                // Focusing the search input (an activity event) must
                // surface the caret immediately, not one blink late.
                let focus = wb.read(cx).files_panel.read(cx).focus_handle();
                window.focus(&focus, cx);
                wb.update(cx, |wb, cx| {
                    wb.files_panel.update(cx, |panel, cx| {
                        panel.apply_filer_action(FilerAction::FocusSearch, cx);
                    });
                });
                let panel = wb.read(cx).files_panel.read(cx);
                if panel.active_field() != FilesField::Search {
                    return Err(format!(
                        "search was not focused on activation: {:?}",
                        panel.active_field()
                    ));
                }
                if !caret_painted(wb.read(cx), cx, window) {
                    return Err("focused search caret was not visible immediately".into());
                }
                state.phase = 1;
                Ok(false)
            }
            1 => {
                // The single global 530ms tick must flip the caret off.
                if caret_painted(wb.read(cx), cx, window) {
                    return Ok(false);
                }
                state.phase = 2;
                Ok(false)
            }
            2 => {
                // Typing while the caret is hidden surfaces it again.
                key(window, cx, "x");
                let text = wb
                    .read(cx)
                    .files_panel
                    .read(cx)
                    .state()
                    .filer
                    .search_query
                    .clone();
                if text != "abcx" {
                    return Err(format!("typing did not edit the search: {text:?}"));
                }
                if !caret_painted(wb.read(cx), cx, window) {
                    return Err("activity did not reset the caret to visible".into());
                }
                state.typed = text;
                state.phase = 3;
                Ok(false)
            }
            3 => {
                // A non-empty selection suppresses the caret.
                key(window, cx, "shift-left");
                let panel = wb.read(cx).files_panel.read(cx);
                let (a, c) = panel.edit_selection(&panel.state().filer.search_query.clone());
                if a == c {
                    return Err("shift-left did not create a selection".into());
                }
                if caret_painted(wb.read(cx), cx, window) {
                    return Err("open selection still painted a caret".into());
                }
                state.selection = (a, c);
                state.phase = 4;
                Ok(false)
            }
            4 => {
                // Clicking another control blurs the panel; the stale
                // active field is cleared and no caret is painted.
                click(window, cx, point(px(40.0), px(385.0)));
                state.phase = 5;
                Ok(false)
            }
            _ => {
                let panel = wb.read(cx).files_panel.read(cx);
                if panel.active_field() != FilesField::None {
                    return Err(format!(
                        "blur left stale active field: {:?}",
                        panel.active_field()
                    ));
                }
                if caret_painted(wb.read(cx), cx, window) {
                    return Err("blurred search still paints a caret".into());
                }
                if panel.state().filer.search_query != state.typed {
                    return Err("blur lost the search text".into());
                }
                let preserved = panel.edit_selection(&state.typed);
                if preserved != state.selection {
                    return Err(format!(
                        "blur lost selection data: {preserved:?} != {:?}",
                        state.selection
                    ));
                }
                Ok(true)
            }
        },
    )
    .expect("files caret GUI test failed");
}
