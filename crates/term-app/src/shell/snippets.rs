//! Snippets panel rendering (kept outside the Session panel crate).
use super::*;

impl Workbench {
    pub(in crate::shell) fn render_snippets_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.theme.ui;
        let m = &self.theme.metrics;
        let accent = self.active_accent();
        let active_profile_id = self
            .tabs
            .get(self.active_tab_idx)
            .map(|tab| tab.profile.id.as_str())
            .unwrap_or_default();
        let visible_snippets = self
            .snippets
            .iter()
            .filter(|snippet| snippet.profile_id == active_profile_id)
            .collect::<Vec<_>>();
        div()
            .relative()
            .flex_1()
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .id("snippets-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.scrolls.scroll_snippets)
                    .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| cx.notify()))
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(visible_snippets.into_iter().enumerate().map(|(i, snip)| {
                        let cmd = snip.command.clone();
                        let title = snip.title.clone();
                        let cat = snip.category.clone();
                        with_metro_tooltip(
                            div()
                                .id(("snip-card", i))
                                .p(px(8.0))
                                .bg(to_hsla(ui.control_bg))
                                .border_1()
                                .border_color(to_hsla(ui.line))
                                .hover(move |s| s.border_color(to_hsla(accent)))
                                .cursor_pointer()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(tab) = this.tabs.get(this.active_tab_idx) {
                                        tab.primary_view
                                            .read(cx)
                                            .session
                                            .send_raw(format!("{cmd}\r").into_bytes());
                                        this.status_message =
                                            i18n_args("Ran snippet: {title}", &[("title", &title)]);
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .justify_between()
                                        .text_size(px(m.ui_font_size))
                                        .child(
                                            div()
                                                .text_color(to_hsla(ui.ink))
                                                .child(snip.title.clone()),
                                        )
                                        .child(div().text_color(to_hsla(accent)).child(cat)),
                                )
                                .child(
                                    div()
                                        .text_size(px(m.ui_font_size))
                                        .text_color(to_hsla(ui.muted))
                                        .child(snip.command.clone()),
                                ),
                            i18n("Click to send this snippet to the current terminal"),
                            ui,
                        )
                    })),
            )
            .child(self.render_metro_v_scrollbar(ScrollbarId::Snippets, 0.0, 0.0, cx))
    }
}
