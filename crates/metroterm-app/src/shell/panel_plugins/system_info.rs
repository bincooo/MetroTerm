//! Demo extension panel: read-only session and environment facts.
//!
//! This panel exists to prove the plugin seam: it ships as one
//! [`PanelPlugin`] implementation plus a single `register` call in
//! [`Workbench::new`], with no edits to the body dispatch, pane switchers,
//! tab metadata or dock persistence.
use super::*;

pub(in crate::shell) struct SystemInfoPanel;

impl PanelPlugin for SystemInfoPanel {
    fn view(&self) -> DockPanelView {
        DockPanelView::Custom("system-info")
    }

    fn label_key(&self) -> &'static str {
        "System Info"
    }

    fn swatch(&self) -> ColorRgba {
        ColorRgba::rgb(0x7aa2c8)
    }

    fn show_in_switcher(&self) -> bool {
        true
    }

    fn render_body(&self, wb: &Workbench, _cx: &mut Context<Workbench>) -> gpui::AnyElement {
        let ui = &wb.theme.ui;
        let m = &wb.theme.metrics;
        let rows: [(&'static str, String); 6] = [
            ("App version", env!("CARGO_PKG_VERSION").to_owned()),
            (
                "Platform",
                format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH),
            ),
            ("Language", format!("{:?}", metroterm_i18n::language())),
            (
                "Theme",
                match wb.layout.theme_mode {
                    MetroThemeMode::Dark => tr("Dark"),
                    MetroThemeMode::Light => tr("Light"),
                    MetroThemeMode::Gold => tr("Gold"),
                }
                .to_owned(),
            ),
            ("Open tabs", wb.tabs.len().to_string()),
            (
                "Config dir",
                Workbench::config_dir()
                    .map_or_else(|| tr("Unavailable").to_owned(), |p| p.display().to_string()),
            ),
        ];
        div()
            .id("system-info-body")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(8.0)).h(px(8.0)).bg(to_hsla(self.swatch())))
                    .child(
                        div()
                            .text_size(px(m.ui_font_size))
                            .text_color(to_hsla(ui.ink))
                            .child(tr(self.label_key())),
                    ),
            )
            .children(rows.into_iter().map(|(key, value)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(120.0))
                            .flex_shrink_0()
                            .text_size(metroterm_ui::ui_text_size(11.5))
                            .text_color(to_hsla(ui.muted))
                            .child(tr(key)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(metroterm_ui::ui_text_size(11.5))
                            .text_color(to_hsla(ui.ink))
                            .child(value),
                    )
            }))
            .into_any_element()
    }
}
