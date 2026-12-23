//! X11 regression: the terminal find-bar caret is driven by the single global
//! 530ms tick, resets on activity and hides on blur, independent of the
//! terminal cursor's own blink setting.
use super::*;
use gpui::{InputEvent, Keystroke};

fn key(window: &mut Window, cx: &mut App, name: &'static str, text: Option<&str>) {
    let mut keystroke = Keystroke::parse(name).expect("test keystroke");
    keystroke.key_char = text.map(str::to_owned);
    window.dispatch_event(
        KeyDownEvent {
            keystroke,
            is_held: false,
            prefer_character_input: false,
        }
        .to_platform_input(),
        cx,
    );
}

/// The find-bar caret is painted only while the find bar is open and focused,
/// the window is OS-active, the selection is collapsed and the blink phase is
/// visible — the same predicate the renderer uses.
fn find_caret_painted(wb: &Workbench, cx: &App, window: &Window) -> bool {
    let Some(tab) = wb.tabs.last() else {
        return false;
    };
    let view = tab.primary_view.read(cx);
    view.find_caret_paintable(
        view.focus_handle.is_focused(window),
        window.is_window_active(),
    )
}

#[derive(Default)]
struct FindCaretState {
    phase: u8,
    query: String,
    selection: (usize, usize),
}

#[test]
#[ignore = "requires isolated X11 and a window manager"]
fn terminal_find_caret_blinks_resets_on_activity_and_hides_on_blur() {
    run_gui_phases(
        160,
        Duration::from_millis(100),
        crate::actions::register_keybindings,
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(40.0), px(40.0)),
                size(px(720.0), px(480.0)),
            ))),
            show: true,
            ..Default::default()
        },
        |_, cx| {
            let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, false, cx));
            wb.update(cx, |wb, cx| {
                wb.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
            });
            wb
        },
        FindCaretState::default(),
        "timed out waiting for find caret GUI phases".to_owned(),
        Some(Box::new(|state| u32::from(state.phase))),
        move |state, app, handle| {
            update_workbench(handle, app, |wb, window, cx| -> Result<bool, String> {
                match state.phase {
                    0 => {
                        let Some(tab) = wb.tabs.last() else {
                            return Ok(false);
                        };
                        let view = tab.primary_view.clone();
                        if !view.read(cx).session.is_alive() {
                            return Ok(false);
                        }
                        // Focus the terminal and open the find bar; opening is
                        // an activity event, so the caret shows immediately.
                        let focus = view.read(cx).focus_handle.clone();
                        window.focus(&focus, cx);
                        key(window, cx, "ctrl-f", None);
                        if !view.read(cx).find_open {
                            return Err("Ctrl+F did not open the find bar".into());
                        }
                        if !find_caret_painted(wb, cx, window) {
                            return Err("focused find caret was not visible immediately".into());
                        }
                        // The render-time truth source also gates on window
                        // activation: an OS-inactive window never paints it.
                        if view.read(cx).find_caret_paintable(true, false) {
                            return Err("inactive window still painted the find caret".into());
                        }
                        state.phase = 1;
                        Ok(false)
                    }
                    1 => {
                        // The single global 530ms tick flips the caret off.
                        if find_caret_painted(wb, cx, window) {
                            return Ok(false);
                        }
                        state.phase = 2;
                        Ok(false)
                    }
                    2 => {
                        // Typing while the caret is hidden surfaces it again.
                        key(window, cx, "n", Some("n"));
                        let query = wb
                            .tabs
                            .last()
                            .map(|tab| tab.primary_view.read(cx).find_query.clone())
                            .unwrap_or_default();
                        if query != "n" {
                            return Err(format!("typing did not edit the find query: {query:?}"));
                        }
                        if !find_caret_painted(wb, cx, window) {
                            return Err("activity did not reset the find caret to visible".into());
                        }
                        state.query = query;
                        state.phase = 3;
                        Ok(false)
                    }
                    3 => {
                        // A non-empty selection suppresses the caret but keeps
                        // the selection data.
                        key(window, cx, "shift-left", None);
                        let tab = wb.tabs.last().expect("terminal tab");
                        let view = tab.primary_view.read(cx);
                        let selection = view.find_selection();
                        if selection.0 == selection.1 {
                            return Err("shift-left did not create a find selection".into());
                        }
                        if find_caret_painted(wb, cx, window) {
                            return Err("open find selection still painted a caret".into());
                        }
                        let highlight =
                            Some((selection.0.min(selection.1), selection.0.max(selection.1)));
                        if TerminalView::visible_find_selection(true, true, highlight) != highlight
                        {
                            return Err("focused find selection highlight was not shown".into());
                        }
                        state.selection = selection;
                        state.phase = 4;
                        Ok(false)
                    }
                    4 => {
                        // Moving focus to another control blurs the terminal:
                        // the caret and highlight disappear, data stays.
                        window.focus(&wb.focus_handle, cx);
                        state.phase = 5;
                        Ok(false)
                    }
                    5 => {
                        let tab = wb.tabs.last().expect("terminal tab");
                        let view = tab.primary_view.clone();
                        if find_caret_painted(wb, cx, window) {
                            return Err("blurred find bar still paints a caret".into());
                        }
                        let read = view.read(cx);
                        if !read.find_open {
                            return Err(
                                "blur closed the find bar instead of hiding its caret".into()
                            );
                        }
                        if read.find_query != state.query {
                            return Err("blur lost the find query text".into());
                        }
                        if read.find_selection() != state.selection {
                            return Err(format!(
                                "blur lost find selection data: {:?} != {:?}",
                                read.find_selection(),
                                state.selection
                            ));
                        }
                        let highlight = Some((
                            state.selection.0.min(state.selection.1),
                            state.selection.0.max(state.selection.1),
                        ));
                        if TerminalView::visible_find_selection(false, true, highlight).is_some() {
                            return Err("blurred find bar still highlighted its selection".into());
                        }
                        // Refocusing restores the highlight; collapsing the
                        // selection surfaces the caret immediately.
                        let focus = read.focus_handle.clone();
                        window.focus(&focus, cx);
                        key(window, cx, "right", None);
                        let view_read = view.read(cx);
                        if view_read.find_selection().0 != view_read.find_selection().1 {
                            return Err("right arrow did not collapse the find selection".into());
                        }
                        if !find_caret_painted(wb, cx, window) {
                            return Err("refocused find caret was not visible immediately".into());
                        }
                        // Disabling "Cursor blink" must not stop the find-bar
                        // caret; the terminal cursor stays solid instead.
                        view.update(cx, |view, vcx| view.set_cursor_blink(false, vcx));
                        let view_read = view.read(cx);
                        if view_read.cursor_blink_enabled {
                            return Err("cursor blink setting was not disabled".into());
                        }
                        if !view_read.terminal_cursor_paintable() {
                            return Err(
                                "terminal cursor stopped painting with cursor blink disabled"
                                    .into(),
                            );
                        }
                        state.phase = 6;
                        Ok(false)
                    }
                    _ => {
                        let tab = wb.tabs.last().expect("terminal tab");
                        let view = tab.primary_view.read(cx);
                        // The find caret keeps blinking on the global tick even
                        // though "Cursor blink" is off, while the terminal
                        // cursor stays solid.
                        if !view.terminal_cursor_paintable() {
                            return Err(
                                "terminal cursor stopped following the cursor blink setting".into(),
                            );
                        }
                        if find_caret_painted(wb, cx, window) {
                            return Ok(false);
                        }
                        for tab in &wb.tabs {
                            tab.primary_view.read(cx).session.shutdown();
                        }
                        Ok(true)
                    }
                }
            })
        },
        None,
    )
    .expect("find caret GUI test failed");
}
