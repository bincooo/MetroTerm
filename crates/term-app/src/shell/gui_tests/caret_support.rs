//! Shared harness for the caret GUI regression tests.
use super::*;
use gpui::{InputEvent, Keystroke, MouseUpEvent};

/// Test-only probe mounting one docked panel plus a focusable blur target.
pub(crate) struct PanelCaretProbe<P: 'static + Render> {
    pub(crate) workbench: Entity<Workbench>,
    pub(crate) panel: Entity<P>,
    pub(crate) blur_focus: FocusHandle,
}

impl<P: 'static + Render> Render for PanelCaretProbe<P> {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let blur_focus = self.blur_focus.clone();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().w_full().child(self.panel.clone()))
            .child(
                div()
                    .id("caret-blur-target")
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w(px(120.0))
                    .h(px(30.0))
                    .track_focus(&blur_focus)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&blur_focus, cx);
                    }),
            )
    }
}

#[derive(Default)]
pub(crate) struct CaretPhaseState {
    pub(crate) phase: u8,
    pub(crate) typed: String,
    pub(crate) selection: (usize, usize),
}

pub(crate) fn click(window: &mut Window, cx: &mut App, position: gpui::Point<gpui::Pixels>) {
    window.dispatch_event(
        MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }
        .to_platform_input(),
        cx,
    );
    window.dispatch_event(
        MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        }
        .to_platform_input(),
        cx,
    );
}

/// Click the probe's blur target below the panel to move focus out of it.
pub(crate) fn click_blur_target(window: &mut Window, cx: &mut App) {
    click(window, cx, point(px(40.0), px(385.0)));
}

pub(crate) fn key(window: &mut Window, cx: &mut App, name: &'static str) {
    let text = (name.len() == 1).then_some(name);
    key_text(window, cx, name, text);
}

pub(crate) fn key_text(window: &mut Window, cx: &mut App, name: &'static str, text: Option<&str>) {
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

/// Drive a docked panel's caret phase machine with the shared probe/window setup.
pub(crate) fn run_panel_caret_phases<P, S>(
    iterations: usize,
    timeout: String,
    setup: impl FnOnce(&mut Workbench, &mut Context<Workbench>) -> Entity<P> + 'static,
    state: CaretPhaseState,
    mut tick: S,
) -> Result<(), String>
where
    P: 'static + Render,
    S: FnMut(
            &mut CaretPhaseState,
            &Entity<Workbench>,
            &mut Window,
            &mut App,
        ) -> Result<bool, String>
        + 'static,
{
    run_gui_phases(
        iterations,
        Duration::from_millis(100),
        crate::actions::register_keybindings,
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(40.0), px(40.0)),
                size(px(400.0), px(400.0)),
            ))),
            show: true,
            ..Default::default()
        },
        |window, cx| {
            let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
            let (panel, blur_focus) = wb.update(cx, |wb, wcx| {
                let panel = setup(wb, wcx);
                wb.observe_popup_parent(window, wcx);
                wb.observe_panel_focuses(window, wcx);
                (panel, wcx.focus_handle())
            });
            cx.new(|cx| {
                cx.observe(&wb, |_, _, cx| cx.notify()).detach();
                PanelCaretProbe {
                    workbench: wb,
                    panel,
                    blur_focus,
                }
            })
        },
        state,
        timeout,
        None,
        move |state, app, handle| {
            let wb = handle
                .read_with(app, |probe, _| probe.workbench.clone())
                .map_err(|e| e.to_string())?;
            app.update_window(handle.into(), |_, window, cx| -> Result<bool, String> {
                tick(state, &wb, window, cx)
            })
            .map_err(|e| e.to_string())?
        },
        None,
    )
}
