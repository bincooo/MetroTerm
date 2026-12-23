//! Tunnel configuration dialog content exported for the application dialog window.
use crate::model::{Draft, Kind, draft_auto_name};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    ScrollHandle, StatefulInteractiveElement, Styled, Window, canvas, div, px,
};
use std::cell::Cell;
use std::rc::Rc;
use term_i18n::i18n;
use term_theme::UiTokens;
use term_ui::{
    CaretFocus, IconName, create_checkbox, create_dialog_body, create_dialog_content,
    create_dialog_footer, create_dialog_primary_button, create_dialog_scroll_content,
    create_dialog_secondary_button, create_form_label, create_icon, create_segmented_group,
    create_segmented_option, create_select_indicator, create_select_trigger, create_select_value,
    to_hsla, ui_text_size,
};

/// Editable text field identities inside the tunnel dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelField {
    Name,
    Bind,
    BindPort,
    Target,
    TargetPort,
}

/// Host contract implemented by the application dialog window.
pub trait DialogHost: Sized + 'static {
    fn ui(&self, cx: &App) -> UiTokens;
    fn draft(&self, cx: &App) -> Draft;
    fn edit_id(&self, cx: &App) -> Option<String>;
    fn editing_profile_summary(&self, cx: &App, edit_id: &str) -> Option<String>;
    fn error(&self, cx: &App) -> String;
    fn ssh_tabs(&self, cx: &App) -> Vec<(String, String)>;
    fn selected_session(&self, cx: &App) -> Option<String>;
    fn session_select_open(&self) -> bool;
    fn session_select_bounds(&self) -> Rc<Cell<Option<Bounds<Pixels>>>>;
    fn scroll_handle(&self) -> ScrollHandle;
    #[allow(clippy::too_many_arguments)]
    fn render_text_field(
        &self,
        focus: CaretFocus,
        id: &'static str,
        field: TunnelField,
        value: String,
        placeholder: &str,
        ui: &UiTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement;
    fn on_kind(&mut self, kind: Kind, cx: &mut Context<Self>);
    fn on_auto_start_toggled(&mut self, cx: &mut Context<Self>);
    fn on_session_trigger(&mut self, window: &mut Window, cx: &mut Context<Self>);
    fn on_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>);
    fn on_save(&mut self, cx: &mut Context<Self>);
    fn dismiss_select_popups(&mut self, cx: &mut Context<Self>);
}

/// Render the tunnel dialog body and footer into the host's dialog window.
pub fn render_tunnel_dialog_body<H: DialogHost>(
    host: &H,
    focus: CaretFocus,
    cx: &mut Context<H>,
) -> impl IntoElement {
    let ui = host.ui(&*cx);
    let draft = host.draft(&*cx);
    let edit_id = host.edit_id(&*cx);
    let editing = edit_id.is_some();
    let error = host.error(&*cx);
    let ssh_tabs = host.ssh_tabs(&*cx);
    let selected_id = host.selected_session(&*cx);
    let session_value = if editing {
        edit_id
            .as_deref()
            .and_then(|id| host.editing_profile_summary(&*cx, id))
            .unwrap_or_else(|| i18n("No active SSH tab").to_string())
    } else {
        selected_id
            .as_ref()
            .and_then(|sid| ssh_tabs.iter().find(|(id, _)| id == sid))
            .map(|(_, title)| title.clone())
            .unwrap_or_else(|| i18n("No SSH sessions in Explorer").to_string())
    };
    let name_placeholder = draft_auto_name(&draft);
    let kind = draft.kind;
    let select_open = host.session_select_open();
    let select_bounds = host.session_select_bounds();
    let scroll_handle = host.scroll_handle();
    let help_first = i18n(match kind {
        Kind::Local => "A port on this computer reaches a host through the SSH server. Like",
        Kind::Remote => "A port on the SSH server reaches a port on this computer. Like",
        Kind::Dynamic => {
            "Applications on this computer route their traffic through the SSH server. Like"
        }
    })
    .to_string();
    let help_chip = match kind {
        Kind::Local => "ssh -L 0.0.0.1:host:port",
        Kind::Remote => "ssh -R 127.0.0.1:host:port",
        Kind::Dynamic => "ssh -D 0.0.0.1:1080",
    };
    let help_last = i18n(match kind {
        Kind::Local => ". Only this computer can connect; listen on 0.0.0.0 to allow others.",
        Kind::Remote => ". Only the SSH server can reach the forwarded port.",
        Kind::Dynamic => ". Applications on this computer use the port above as a SOCKS proxy.",
    })
    .to_string();
    create_dialog_body()
        .child(
            create_dialog_content().child(
                create_dialog_scroll_content("tunnels-scroll")
                    .track_scroll(&scroll_handle)
                    .on_scroll(cx.listener(|this, _: &gpui::ScrollEvent, _, cx| {
                        this.dismiss_select_popups(cx);
                    }))
                    .gap(px(12.0))
                    .child(
                        create_segmented_group(&ui).children(
                            [
                                (Kind::Local, "Local", "-L"),
                                (Kind::Remote, "Remote", "-R"),
                                (Kind::Dynamic, "Dynamic", "-D"),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (choice, label, flag))| {
                                create_segmented_option(
                                    ("tunnel-kind", i),
                                    kind == choice,
                                    true,
                                    &ui,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.on_kind(choice, cx);
                                }))
                                .child(format!("{} {flag}", i18n(label).to_uppercase()))
                            }),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(create_form_label(
                                        i18n("Name (optional)").to_uppercase(),
                                        &ui,
                                    ))
                                    .child(host.render_text_field(
                                        focus,
                                        "tunnel-name",
                                        TunnelField::Name,
                                        draft.name.clone(),
                                        &name_placeholder,
                                        &ui,
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .w(px(180.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(create_form_label(
                                        i18n("SSH session").to_uppercase(),
                                        &ui,
                                    ))
                                    .child({
                                        let trigger = create_select_trigger(
                                            "tunnel-session-select",
                                            &ui,
                                            select_open,
                                        )
                                        .relative()
                                        .child(
                                            canvas(
                                                move |bounds, _, _| {
                                                    select_bounds.set(Some(bounds));
                                                },
                                                |_, (), _, _| {},
                                            )
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .size_full(),
                                        )
                                        .child(create_select_value(session_value))
                                        .child(create_select_indicator(
                                            if select_open {
                                                IconName::ChevronUp
                                            } else {
                                                IconName::ChevronDown
                                            },
                                            14.0,
                                            to_hsla(ui.muted),
                                        ));
                                        if editing || ssh_tabs.is_empty() {
                                            trigger
                                        } else {
                                            trigger.on_click(cx.listener(
                                                move |this, _, window, cx| {
                                                    this.on_session_trigger(window, cx);
                                                },
                                            ))
                                        }
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(create_form_label(
                                        i18n("Listen on this computer").to_uppercase(),
                                        &ui,
                                    ))
                                    .child(host.render_text_field(
                                        focus,
                                        "tunnel-bind",
                                        TunnelField::Bind,
                                        draft.bind_host.clone(),
                                        "127.0.0.1",
                                        &ui,
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .w(px(90.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(create_form_label(i18n("Port").to_uppercase(), &ui))
                                    .child(host.render_text_field(
                                        focus,
                                        "tunnel-bind-port",
                                        TunnelField::BindPort,
                                        draft.bind_port.clone(),
                                        "auto",
                                        &ui,
                                        cx,
                                    )),
                            ),
                    )
                    .when(kind != Kind::Dynamic, |el| {
                        el.child(
                            div()
                                .flex()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .child(create_form_label(
                                            i18n("Destination (as seen from the server)")
                                                .to_uppercase(),
                                            &ui,
                                        ))
                                        .child(host.render_text_field(
                                            focus,
                                            "tunnel-target",
                                            TunnelField::Target,
                                            draft.target_host.clone(),
                                            "localhost",
                                            &ui,
                                            cx,
                                        )),
                                )
                                .child(
                                    div()
                                        .w(px(90.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .child(create_form_label(i18n("Port").to_uppercase(), &ui))
                                        .child(host.render_text_field(
                                            focus,
                                            "tunnel-target-port",
                                            TunnelField::TargetPort,
                                            draft.target_port.clone(),
                                            "",
                                            &ui,
                                            cx,
                                        )),
                                ),
                        )
                    })
                    .child(
                        create_checkbox(
                            "tunnel-auto",
                            draft.auto_start,
                            i18n("Start when MetroTerm starts"),
                            &ui,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_auto_start_toggled(cx);
                        })),
                    )
                    .child(
                        div()
                            .w_full()
                            .p(px(10.0))
                            .border_1()
                            .border_color(to_hsla(ui.line))
                            .bg(to_hsla(ui.control_bg))
                            .text_size(ui_text_size(11.0))
                            .text_color(to_hsla(ui.muted))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(4.0))
                                    .items_center()
                                    .child(help_first)
                                    .child(
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .border_1()
                                            .border_color(to_hsla(ui.line))
                                            .bg(to_hsla(ui.pane_title_bg))
                                            .text_color(to_hsla(ui.ink))
                                            .child(help_chip),
                                    )
                                    .child(help_last),
                            ),
                    )
                    .when(!error.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(ui_text_size(11.0))
                                .text_color(to_hsla(ui.ink))
                                .child(error),
                        )
                    }),
            ),
        )
        .child(
            create_dialog_footer(&ui)
                .child(
                    create_dialog_secondary_button("tunnel-cancel", &ui)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.on_cancel(window, cx);
                        }))
                        .child(i18n("Cancel")),
                )
                .child(
                    create_dialog_primary_button("tunnel-save", &ui)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.on_save(cx);
                        }))
                        .child(i18n("Save"))
                        .child(create_icon(
                            IconName::ArrowRight,
                            14.0,
                            to_hsla(ui.primary_button_ink),
                        )),
                ),
        )
}
