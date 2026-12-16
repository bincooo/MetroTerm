use super::*;

impl Workbench {
    pub(in crate::shell) fn render_filer_view_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let ui = &self.theme.ui;
        let remote = self.filer_is_remote();
        if !remote && !self.local_filer_allowed() {
            let session = self.tabs.get(self.active_tab_idx);
            let identity = session.map_or_else(
                || tr("No active terminal").to_owned(),
                |tab| format!("{} · {}", tab.profile.transport.badge(), tab.profile.host),
            );
            return div()
                .id("filer-unavailable")
                .flex_1().w_full().min_h_0().overflow_hidden()
                .p(px(12.0)).flex().flex_col().gap(px(8.0))
                .text_size(metroterm_ui::ui_text_size(12.0)).text_color(to_hsla(ui.ink))
                .child(div().text_color(to_hsla(ui.muted)).child(identity))
                .child(div().child(tr("Remote file access is unavailable")))
                .child(div().text_color(to_hsla(ui.muted)).child(tr("No local paths or file operations are available for this session. Switch to a local terminal to use local files.")))
                .into_any_element();
        }
        self.render_filer_panel(cx)
    }
}
