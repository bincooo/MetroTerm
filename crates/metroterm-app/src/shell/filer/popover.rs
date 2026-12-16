//! Filer-specific floating menu for the in-window fallback.
use super::*;

impl Workbench {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shell) fn render_filer_more_popover(
        &self,
        geom: &WorkbenchGeometry,
        win_w: f32,
        win_h: f32,
        content_left: f32,
        content_top: f32,
        anim_seq: u64,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ui = &self.theme.ui;
        let menu_w = FILER_MENU_WIDTH;
        let rows = self.filer_more_menu_rows();
        let separators = rows.iter().filter(|row| row.separator_before).count();
        let menu_h = popup_menu_height_at_scale(rows.len(), separators, scale);
        let (left_x, _, top_y, opens_down) = if let Some(b) = self.filer_more_bounds.get() {
            Self::resolve_pane_settings_popup_rect(
                b.origin.x / px(1.0) - content_left,
                b.origin.y / px(1.0) - content_top,
                b.size.width / px(1.0),
                b.size.height / px(1.0),
                menu_w,
                menu_h,
                win_w,
                win_h,
            )
        } else {
            (
                (geom.left_panel.right() - menu_w - 6.0).max(6.0),
                menu_w,
                90.0,
                true,
            )
        };
        let slide_dir = if opens_down { -5.0_f32 } else { 5.0_f32 };
        metroterm_ui::create_menu_panel("popover-filer-more", ui)
            .occlude()
            .absolute()
            .top(px(top_y))
            .left(px(left_x))
            .w(px(menu_w))
            .h(px(menu_h.min((win_h - 12.0).max(50.0))))
            .shadow(Self::floating_menu_shadows(ui))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                metroterm_ui::create_menu_scroll_content("popover-filer-more-scroll").children(
                    // Same items and dispatch as the native popup.
                    rows.into_iter().map(
                        |FilerMenuRow {
                             action,
                             id,
                             icon,
                             label,
                             hint,
                             enabled,
                             separator_before,
                         }| {
                            div()
                                .flex()
                                .flex_col()
                                .when(separator_before, |el| el.child(create_menu_separator(ui)))
                                .child(
                                    Self::filer_menu_item(id, icon, label, hint, enabled, ui).when(
                                        enabled,
                                        |el| {
                                            el.on_click(cx.listener(move |this, _, window, cx| {
                                                this.handle_filer_more_action(action, window, cx);
                                            }))
                                        },
                                    ),
                                )
                        },
                    ),
                ),
            )
            .with_animation(
                ("pop-fl-anim", anim_seq),
                Animation::new(Duration::from_millis(135)).with_easing(|t| 1.0 - (1.0 - t).powi(4)),
                move |el, delta| {
                    el.opacity(0.18 + 0.82 * delta)
                        .top(px(top_y + slide_dir * (1.0 - delta)))
                },
            )
    }
}
