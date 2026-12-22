//! GPUI rendering for the Tunnels panel entity.
use crate::{Panel, Phase};
use gpui::prelude::FluentBuilder;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, div, px,
};
use term_i18n::i18n;
use term_ui::{create_dialog_secondary_button, create_form_hint, to_hsla, ui_text_size};

impl Render for Panel {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.host.theme(&*cx);
        let ui = theme.ui;
        let rows: Vec<_> = self
            .state
            .configs
            .iter()
            .map(|config| {
                let run = self.state.runs.get(&config.id);
                let state = match run.map(|r| &r.phase) {
                    Some(Phase::Starting) => i18n("Starting"),
                    Some(Phase::Stopping) => i18n("Stopping"),
                    Some(Phase::Running(_)) => i18n("Running"),
                    None => i18n("Stopped"),
                };
                (
                    config.id.clone(),
                    config.name.clone(),
                    state.to_string(),
                    run.is_some(),
                )
            })
            .collect();
        div()
            .id("tunnel-panel-scroll")
            .track_focus(&self.focus_handle)
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                create_dialog_secondary_button("tunnel-manage", &ui)
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.host.open_tunnels_dialog(&mut *cx);
                    }))
                    .child(i18n("Manage tunnels")),
            )
            .when(rows.is_empty(), |el| {
                el.child(create_form_hint(i18n("No saved tunnels."), &ui))
            })
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(index, (id, name, state, running))| {
                        let toggle_id = id.clone();
                        let edit_id = id.clone();
                        let delete_id = id;
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(ui_text_size(11.0))
                                    .text_color(to_hsla(ui.ink))
                                    .child(format!("{name} · {state}")),
                            )
                            .child(
                                create_dialog_secondary_button(("tunnel-panel-toggle", index), &ui)
                                    .on_click(cx.listener(move |panel, _, _, cx| {
                                        if running {
                                            panel.stop_tunnel(&toggle_id, cx);
                                        } else {
                                            panel.start_tunnel(&toggle_id, cx);
                                        }
                                    }))
                                    .child(i18n(if running { "Stop" } else { "Start" })),
                            )
                            .when(!running, |el| {
                                el.child(
                                    create_dialog_secondary_button(
                                        ("tunnel-panel-edit", index),
                                        &ui,
                                    )
                                    .on_click(cx.listener(move |panel, _, _, cx| {
                                        panel.edit_tunnel(&edit_id, cx);
                                        panel.host.open_tunnels_dialog(&mut *cx);
                                    }))
                                    .child(i18n("Edit")),
                                )
                                .child(
                                    create_dialog_secondary_button(
                                        ("tunnel-panel-delete", index),
                                        &ui,
                                    )
                                    .on_click(cx.listener(move |panel, _, _, cx| {
                                        panel.delete_tunnel(&delete_id, cx);
                                    }))
                                    .child(i18n("Delete")),
                                )
                            })
                    }),
            )
            .when(!self.state.error.is_empty(), |el| {
                el.child(create_form_hint(self.state.error.clone(), &ui))
            })
    }
}
