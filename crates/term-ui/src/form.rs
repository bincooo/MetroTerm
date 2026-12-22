//! Reusable form presentation, independent of preference state and actions.
use crate::{IconName, create_icon, to_hsla};
use gpui::{
    App, Bounds, BoxShadow, ElementId, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, SharedString,
    StatefulInteractiveElement, Styled, TextRun, Window, canvas, div, fill, point,
    prelude::FluentBuilder, px, relative, size,
};
use std::cell::RefCell;
use std::rc::Rc;
use term_theme::{ColorRgba, UiTokens};

/// Font size used for secondary explanatory text in compact forms.
pub const METRO_HINT_TEXT_SIZE: f32 = 11.0;

/// Height shared by compact input fields and dialog actions.
pub const METRO_COMPACT_FORM_HEIGHT: f32 = 26.0;

/// Fieldset with a real gap in the top border for the title. The line is
/// built from separate segments so it cannot show through text in any theme.
pub fn create_settings_fieldset(
    title: impl Into<SharedString>,
    ui: &UiTokens,
    body: impl IntoElement,
) -> gpui::Div {
    let title = title.into();
    let line = to_hsla(ui.control_line);
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(
            div()
                .relative()
                .w_full()
                .flex()
                .items_center()
                .child(div().w(px(12.0)).h(px(1.0)).flex_shrink_0().bg(line))
                .child(
                    create_form_label(title.as_ref().to_uppercase(), ui)
                        .px(px(4.0))
                        .flex_shrink_0(),
                )
                .child(div().flex_1().h(px(1.0)).bg(line))
                .child(
                    div()
                        .absolute()
                        .top(relative(0.5))
                        .bottom_0()
                        .left_0()
                        .w(px(1.0))
                        .bg(line),
                )
                .child(
                    div()
                        .absolute()
                        .top(relative(0.5))
                        .bottom_0()
                        .right_0()
                        .w(px(1.0))
                        .bg(line),
                ),
        )
        .child(
            create_form_section()
                .border_l_1()
                .border_r_1()
                .border_b_1()
                .border_color(line)
                .p(px(12.0))
                .child(body),
        )
}

/// Left-aligned form group with a small label-to-control gap.
pub fn create_form_section() -> gpui::Div {
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(crate::METRO_SPACE_TIGHT))
}
/// A muted, consistently sized form field label.
pub fn create_form_label(text: impl Into<SharedString>, ui: &UiTokens) -> gpui::Div {
    form_text(text.into(), ui, 12.0)
}
/// Secondary explanatory text for a form field or group.
pub fn create_form_hint(text: impl Into<SharedString>, ui: &UiTokens) -> gpui::Div {
    form_text(text.into(), ui, METRO_HINT_TEXT_SIZE)
}

fn form_text(text: SharedString, ui: &UiTokens, size: f32) -> gpui::Div {
    div()
        .text_size(crate::ui_text_size(size))
        .text_color(to_hsla(ui.muted))
        .child(text)
}
/// Compact single-line text input shell. The caller supplies editing and IME behavior.
/// Unlike `flex_1` inside a vertical form group, the fixed height is not shrunk to text height.
pub fn create_form_text_input(
    id: impl Into<ElementId>,
    ui: &UiTokens,
    focused: bool,
) -> gpui::Stateful<gpui::Div> {
    create_form_field(
        div()
            .id(id)
            .relative()
            .min_w_0()
            .h(px(METRO_COMPACT_FORM_HEIGHT))
            .flex_shrink_0()
            .px(px(crate::METRO_INPUT_INSET)),
        ui,
        focused,
    )
    .flex()
    .items_center()
    .overflow_hidden()
    .cursor_text()
    .text_size(crate::ui_text_size(12.0))
    .text_color(to_hsla(ui.ink))
}

/// Fixed trailing icon slot for form controls. It right-aligns its child so the
/// icon edge matches `METRO_INPUT_INSET`; the caller supplies interaction.
#[must_use]
pub fn create_input_icon_slot() -> gpui::Div {
    div()
        .w(px(crate::METRO_INPUT_ICON_BOX))
        .h_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
}

/// Password visibility eye for form inputs: icon slot with click and
/// mouse-down affordances; callers chain `.on_click(...)` to flip their own
/// visibility flag.
#[must_use]
pub fn create_password_eye_slot(
    id: impl Into<gpui::ElementId>,
    show: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    create_input_icon_slot()
        .id(id)
        .cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(create_icon(
            if show {
                IconName::Eye
            } else {
                IconName::EyeOff
            },
            14.0,
            to_hsla(if show { ui.ink } else { ui.muted }),
        ))
}

/// An explicitly non-interactive select display; use create_select_trigger for live menus.
pub fn create_form_readonly_select(value: impl Into<SharedString>, ui: &UiTokens) -> gpui::Div {
    div()
        .w_full()
        .h(px(METRO_COMPACT_FORM_HEIGHT))
        .px(px(crate::METRO_INPUT_INSET))
        .bg(to_hsla(ui.control_bg))
        .border_1()
        .border_color(to_hsla(ui.control_line))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(crate::METRO_SPACE_RELATED))
        .min_w_0()
        .overflow_hidden()
        .text_size(crate::ui_text_size(12.0))
        .text_color(to_hsla(ui.muted))
        .child(create_select_value(value))
        .child(create_select_indicator(
            IconName::ChevronDown,
            13.0,
            to_hsla(ui.muted),
        ))
}
/// Square switch geometry: generous hit area around a padded 31×18 track.
pub const SWITCH_HIT_PADDING: f32 = 6.0;
pub const SWITCH_TRACK_WIDTH: f32 = 31.0;
pub const SWITCH_TRACK_HEIGHT: f32 = 18.0;
pub const SWITCH_THUMB_SIZE: f32 = 13.0;
pub const SWITCH_TRACK_INSET: f32 = 3.0;

/// Compact square-cornered on/off switch. The caller owns state and behavior.
pub fn create_switch(
    id: impl Into<ElementId>,
    checked: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let track = to_hsla(if checked {
        ui.control_focus
    } else {
        ui.control_line
    });
    let thumb = to_hsla(if checked { ui.ink } else { ui.muted });
    div()
        .id(id)
        .w(px(SWITCH_TRACK_WIDTH + 2.0 * SWITCH_HIT_PADDING))
        .h(px(SWITCH_TRACK_HEIGHT + 2.0 * SWITCH_HIT_PADDING))
        .p(px(SWITCH_HIT_PADDING))
        .flex_shrink_0()
        .cursor_pointer()
        .child(
            div()
                .w(px(SWITCH_TRACK_WIDTH))
                .h(px(SWITCH_TRACK_HEIGHT))
                .px(px(SWITCH_TRACK_INSET))
                .flex()
                .items_center()
                .when(checked, |el| el.justify_end())
                .bg(track)
                .child(
                    div()
                        .w(px(SWITCH_THUMB_SIZE))
                        .h(px(SWITCH_THUMB_SIZE))
                        .bg(thumb),
                ),
        )
}

/// Compact, square-cornered single-choice control track. Add two or more flexible
/// `create_segmented_option` children; the caller owns the selected value.
pub fn create_segmented_group(ui: &UiTokens) -> gpui::Div {
    div()
        .w_full()
        .h(px(crate::METRO_SEGMENTED_HEIGHT))
        .flex_shrink_0()
        .p(px(2.0))
        .border_1()
        .border_color(to_hsla(ui.segmented_line))
        .bg(to_hsla(ui.segmented_track))
        .flex()
        .items_stretch()
}

/// An option in a compact segmented control. Only attach an action when
/// `enabled` is true; callers may supply any number of children or labels.
pub fn create_segmented_option(
    id: impl Into<ElementId>,
    selected: bool,
    enabled: bool,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let hover = to_hsla(ui.hover);
    div()
        .id(id)
        .flex_auto()
        .min_w_0()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(4.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(crate::ui_text_size(12.0))
        .text_color(to_hsla(if selected {
            ui.segmented_selected_ink
        } else {
            ui.control_text
        }))
        .when(selected, |el| {
            el.bg(to_hsla(ui.segmented_selected))
                .border_1()
                .border_color(to_hsla(ui.segmented_selected_line))
                .shadow(vec![BoxShadow {
                    color: to_hsla(ui.menu_shadow.with_alpha(20)),
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(2.0),
                    spread_radius: px(0.0),
                    inset: false,
                }])
        })
        .when(enabled, |el| {
            el.cursor_pointer()
                .when(!selected, |el| el.hover(move |style| style.bg(hover)))
        })
        .when(!enabled, |el| el.opacity(0.55))
}

/// A bordered, theme-aware preview area for form content.
pub fn create_form_preview(ui: &UiTokens) -> gpui::Div {
    div()
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .bg(to_hsla(ui.control_bg))
        .border_1()
        .border_color(to_hsla(ui.control_line))
        .flex()
        .flex_col()
        .gap(px(4.0))
}
/// Read-only slider display, with caller-provided end label.
pub fn create_form_readonly_slider(label: impl Into<SharedString>, ui: &UiTokens) -> gpui::Div {
    div()
        .h(px(METRO_COMPACT_FORM_HEIGHT))
        .flex()
        .items_center()
        .gap(px(15.0))
        .child(
            div()
                .relative()
                .flex_1()
                .h(px(2.0))
                .bg(to_hsla(ui.control_line))
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .top(px(-5.0))
                        .w(px(10.0))
                        .h(px(12.0))
                        .bg(to_hsla(ui.muted)),
                ),
        )
        .child(
            div()
                .text_size(crate::ui_text_size(12.0))
                .text_color(to_hsla(ui.muted))
                .child(label.into()),
        )
}
/// Numeric field shells and steppers. Editing, validation and callbacks stay with the caller.
pub fn create_number_field(
    id: impl Into<ElementId>,
    width: f32,
    height: f32,
    bg: Hsla,
    line: Hsla,
    focus: Hsla,
    hover: Hsla,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(width))
        .h(px(height))
        .bg(bg)
        .border_1()
        .border_color(line)
        .hover(move |s| s.border_color(focus).bg(hover))
        .flex()
        .items_stretch()
}
/// Flexible numeric value area inside a number field.
pub fn create_number_value_area() -> gpui::Div {
    div()
        .flex_1()
        .h_full()
        .px(px(crate::METRO_INPUT_INSET))
        .flex()
        .items_center()
        .justify_between()
        .text_size(crate::ui_text_size(12.0))
}
/// Bordered vertical rail for increment and decrement controls.
pub fn create_number_stepper(width: f32, line: Hsla, bg: Hsla) -> gpui::Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .h_full()
        .border_l_1()
        .border_color(line)
        .bg(bg)
        .flex()
        .flex_col()
}
/// Palette for a Metro number stepper box, shared by workbench and dialog inputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberStepperColors {
    pub line: Hsla,
    pub focus: Hsla,
    pub background: Hsla,
    pub hover_background: Hsla,
    pub button_hover_background: Hsla,
    pub text: Hsla,
}

/// Resolve the stepper palette for the active theme and interaction state.
#[must_use]
pub fn number_stepper_colors(
    ui: &UiTokens,
    dark: bool,
    focused: bool,
    box_hovered: bool,
) -> NumberStepperColors {
    NumberStepperColors {
        line: to_hsla(if dark {
            ui.control_line
        } else {
            ui.sender_field_line
        }),
        focus: to_hsla(ui.control_focus),
        background: to_hsla(if focused || box_hovered {
            ui.control_hover
        } else {
            ui.control_bg
        }),
        hover_background: to_hsla(ui.control_hover),
        button_hover_background: to_hsla(if dark {
            ui.menu_hover
        } else {
            ui.stepper_hover_bg
        }),
        text: to_hsla(if dark { ui.control_text } else { ui.ink }),
    }
}

/// Resolve the stepper arrow color for the active theme and interaction state.
#[must_use]
pub fn number_stepper_arrow_color(
    ui: &UiTokens,
    dark: bool,
    at_limit: bool,
    focused: bool,
    box_hovered: bool,
    button_hovered: bool,
) -> ColorRgba {
    if dark {
        if at_limit {
            ui.muted.with_alpha(89)
        } else if button_hovered {
            ui.ink
        } else {
            ui.muted
        }
    } else if at_limit {
        ui.stepper_disabled
    } else if button_hovered {
        ui.ink
    } else if focused || box_hovered {
        ui.control_focus
    } else {
        ui.stepper_normal
    }
}

/// Paint a numeric value with its caret at the boundary between `before` and
/// `after`, keeping fractional glyph rounding stable.
pub fn render_number_value(
    before: String,
    after: String,
    selection: Option<(usize, usize)>,
    caret_visible: bool,
    text_color: Hsla,
    caret_color: Hsla,
    selection_color: Hsla,
) -> gpui::Div {
    let cursor = before.len();
    render_form_text(
        format!("{before}{after}"),
        cursor,
        selection,
        caret_visible,
        text_color,
        caret_color,
        selection_color,
    )
    .pr(px(FORM_CARET_WIDTH))
}

/// A single flexible stepper action slot; the caller supplies icon and action.
pub fn create_number_step(id: impl Into<ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_1()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
}

#[cfg(test)]
mod segmented_tests {
    use super::*;
    use term_theme::MetroThemeMode;

    #[test]
    fn compact_segmented_controls_support_two_or_more_equal_options() {
        for mode in MetroThemeMode::ALL {
            let ui = term_theme::MetroTheme::for_mode(mode).ui;
            for count in [2_usize, 3, 4, 5] {
                let mut group = create_segmented_group(&ui).children((0..count).map(|index| {
                    create_segmented_option(("segmented-test", index), index == 1, true, &ui)
                        .child("Option")
                }));
                assert_eq!(group.style().size.height, Some(px(28.0).into()));
                assert!(group.style().corner_radii.top_left.is_none());
                for index in 0..count {
                    let mut option =
                        create_segmented_option(("style-test", index), index == 1, true, &ui);
                    assert_eq!(option.style().flex_grow, Some(1.0));
                    assert_eq!(option.style().flex_shrink, Some(1.0));
                    assert_eq!(option.style().flex_basis, Some(gpui::Length::Auto));
                    assert_eq!(option.style().padding.left, Some(px(4.0).into()));
                    assert_eq!(option.style().padding.right, Some(px(4.0).into()));
                    assert!(option.style().corner_radii.top_left.is_none());
                    assert_eq!(option.style().background.is_some(), index == 1);
                }
            }
            let mut disabled = create_segmented_option("disabled", true, false, &ui);
            assert_eq!(disabled.style().opacity, Some(0.55));
        }
    }
}

/// Width of the insertion caret in application form fields.
pub const FORM_CARET_WIDTH: f32 = 2.0;
/// Height of the insertion caret in application form fields.
pub const FORM_CARET_HEIGHT: f32 = 14.0;

/// Draw caret and selection without changing the layout of the shaped text.
pub fn render_form_text(
    text: String,
    cursor: usize,
    selection: Option<(usize, usize)>,
    caret_visible: bool,
    text_color: Hsla,
    caret_color: Hsla,
    selection_color: Hsla,
) -> gpui::Div {
    let paint_text = text.clone();
    div()
        .relative()
        .flex_shrink_0()
        .min_w(px(FORM_CARET_WIDTH))
        .min_h(px(FORM_CARET_HEIGHT))
        .text_color(text_color)
        .when(selection.is_some() || caret_visible, |el| {
            el.child(
                canvas(
                    move |_, window, _| {
                        let style = window.text_style();
                        let run = TextRun {
                            len: paint_text.len(),
                            font: style.font(),
                            color: text_color,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line = window.text_system().shape_line(
                            SharedString::from(paint_text.clone()),
                            style.font_size.to_pixels(window.rem_size()),
                            &[run],
                            None,
                        );
                        (
                            line.x_for_index(cursor),
                            selection.map(|(a, b)| (line.x_for_index(a), line.x_for_index(b))),
                        )
                    },
                    move |bounds, (x, selected), window, _| {
                        if let Some((a, b)) = selected {
                            window.paint_quad(fill(
                                window.pixel_snap_bounds(Bounds::new(
                                    point(bounds.origin.x + a, bounds.origin.y),
                                    size(b - a, bounds.size.height),
                                )),
                                selection_color,
                            ));
                        } else if caret_visible {
                            let y = bounds.origin.y
                                + (bounds.size.height - px(FORM_CARET_HEIGHT)) / 2.0;
                            window.paint_quad(fill(
                                window.pixel_snap_bounds(Bounds::new(
                                    point(bounds.origin.x + x, y),
                                    size(px(FORM_CARET_WIDTH), px(FORM_CARET_HEIGHT)),
                                )),
                                caret_color,
                            ));
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
        })
        .child(text)
}

/// Square checkbox and optional label; the caller owns and updates its checked state.
pub fn create_checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    label: &'static str,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let focus_col = ui.control_focus;
    let hover_bg = ui.control_hover;
    div()
        .id(id)
        .px(px(3.0))
        .h(px(22.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .hover(move |s| s.bg(to_hsla(hover_bg)))
        .cursor_pointer()
        .child(
            div()
                .w(px(14.0))
                .h(px(14.0))
                .bg(if checked {
                    to_hsla(ui.active)
                } else {
                    to_hsla(ui.control_bg)
                })
                .border_1()
                .border_color(if checked {
                    to_hsla(ui.checkbox_checked_line)
                } else {
                    to_hsla(ui.sender_field_line)
                })
                .hover(move |s| s.border_color(to_hsla(focus_col)))
                .flex()
                .items_center()
                .justify_center()
                .when(checked, |el| {
                    el.child(create_icon(
                        IconName::Check,
                        12.0,
                        to_hsla(ui.checkbox_mark),
                    ))
                }),
        )
        .when(!label.is_empty(), |el| {
            el.child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .text_size(crate::ui_text_size(12.0))
                    .text_color(to_hsla(if checked {
                        ui.ink
                    } else {
                        ui.sender_controls_ink
                    }))
                    .child(label),
            )
        })
}

/// Square single-choice indicator and optional label; the caller owns selection.
pub fn create_radio(
    id: impl Into<ElementId>,
    selected: bool,
    label: &'static str,
    ui: &UiTokens,
) -> gpui::Stateful<gpui::Div> {
    let colors = crate::MetroDesignColors::from_ui(ui);
    let focus = colors.border_focus;
    let hover = colors.control_hover;
    div()
        .id(id)
        .px(px(3.0))
        .h(px(22.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .hover(move |s| s.bg(to_hsla(hover)))
        .cursor_pointer()
        .child(
            div()
                .size(px(14.0))
                .bg(to_hsla(ui.control_bg))
                .border_1()
                .border_color(to_hsla(if selected {
                    ui.control_focus
                } else {
                    ui.control_line
                }))
                .hover(move |s| s.border_color(to_hsla(focus)))
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |el| {
                    el.child(div().size(px(6.0)).bg(to_hsla(ui.radio_dot)))
                }),
        )
        .when(!label.is_empty(), |el| {
            el.child(
                div()
                    .h_full()
                    .line_height(px(22.0))
                    .text_size(crate::ui_text_size(12.0))
                    .text_color(to_hsla(if selected {
                        ui.ink
                    } else {
                        ui.sender_controls_ink
                    }))
                    .child(label),
            )
        })
}

type TextHitProbe = Option<(Bounds<Pixels>, gpui::ShapedLine, Pixels)>;

/// Persistent geometry for an editable single-line viewport. It contains no source text.
#[derive(Clone, Default)]
pub struct TextViewport(Rc<RefCell<TextViewportData>>);

#[derive(Default)]
struct TextViewportData {
    offset: Pixels,
    probe: TextHitProbe,
}

impl TextViewport {
    /// Position of a shaped UTF-8 byte index in the most recent viewport, for IME placement.
    pub fn bounds_for_index(&self, index: usize) -> Option<Bounds<Pixels>> {
        let data = self.0.borrow();
        let (bounds, line, origin) = data.probe.as_ref()?;
        let x = (*origin + line.x_for_index(index.min(line.len)))
            .max(bounds.left())
            .min(bounds.right() - px(1.0));
        Some(Bounds::new(
            point(x, bounds.top()),
            size(px(1.0), bounds.size.height),
        ))
    }
    /// Current horizontal scroll in logical pixels.
    pub fn offset(&self) -> Pixels {
        self.0.borrow().offset
    }
}

fn follow_caret(offset: Pixels, width: Pixels, text_width: Pixels, caret: Pixels) -> Pixels {
    let width = width.max(px(0.0));
    let max_offset = (text_width + px(FORM_CARET_WIDTH) - width).max(px(0.0));
    let mut next = offset.max(px(0.0)).min(max_offset);
    if caret < next {
        next = caret;
    }
    if caret + px(FORM_CARET_WIDTH) > next + width {
        next = caret + px(FORM_CARET_WIDTH) - width;
    }
    next.max(px(0.0)).min(max_offset)
}

/// An editable viewport that clips its content and follows the caret horizontally.
/// Cursor and pointer indexes are UTF-8 byte offsets in `text`. A `None` cursor
/// leaves the viewport at its previous position. State is reusable across frames.
#[allow(clippy::too_many_arguments)]
pub fn create_scrolling_text_hitbox(
    id: impl Into<ElementId>,
    text: String,
    content: gpui::Div,
    align_right: bool,
    viewport: TextViewport,
    cursor: Option<usize>,
    on_down: impl Fn(usize, &MouseDownEvent, &mut Window, &mut App) + 'static,
    on_drag: impl Fn(usize, &mut App) + 'static,
    on_up: impl Fn(&mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let down_probe = viewport.clone();
    let move_probe = viewport.clone();
    let paint_probe = viewport.clone();
    let paint_text = text.clone();
    let offset = viewport.offset();
    let index_for = |state: &TextViewportData, x: Pixels| {
        state
            .probe
            .as_ref()
            .map(|(_, line, origin)| line.closest_index_for_x(x - *origin))
    };
    div()
        .id(id)
        .relative()
        .flex_1()
        .h_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .flex()
        .items_center()
        .when(align_right, |el| el.justify_end())
        .cursor_text()
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            let pos = index_for(&down_probe.0.borrow(), ev.position.x).unwrap_or(text.len());
            on_down(pos, ev, window, cx);
            cx.stop_propagation();
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            if !cx.has_active_drag() && ev.pressed_button == Some(MouseButton::Left) {
                if let Some(pos) = index_for(&move_probe.0.borrow(), ev.position.x) {
                    on_drag(pos, cx);
                    cx.stop_propagation();
                }
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            if !cx.has_active_drag() {
                on_up(cx);
                cx.stop_propagation();
            }
        })
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .relative()
                .left(-offset)
                .flex_shrink_0()
                .child(content),
        )
        .child(
            canvas(
                move |bounds, window, _| {
                    let style = window.text_style();
                    let run = TextRun {
                        len: paint_text.len(),
                        font: style.font(),
                        color: style.color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(
                        SharedString::from(paint_text.clone()),
                        style.font_size.to_pixels(window.rem_size()),
                        &[run],
                        None,
                    );
                    (bounds, line)
                },
                move |_, (bounds, line), window, cx| {
                    let mut data = paint_probe.0.borrow_mut();
                    let aligned = if align_right {
                        (bounds.size.width - line.width - px(FORM_CARET_WIDTH)).max(px(0.0))
                    } else {
                        px(0.0)
                    };
                    // The current child is positioned with the offset from render; use that
                    // exact offset for hit-testing until the next refreshed frame.
                    data.probe = Some((bounds, line.clone(), bounds.left() + aligned - offset));
                    let next = if let Some(index) = cursor {
                        follow_caret(
                            data.offset,
                            bounds.size.width,
                            line.width,
                            line.x_for_index(index.min(line.len)),
                        )
                    } else {
                        data.offset.min(
                            (line.width + px(FORM_CARET_WIDTH) - bounds.size.width).max(px(0.0)),
                        )
                    };
                    if (next - data.offset).abs() > px(0.1) {
                        data.offset = next;
                        let handle = window.window_handle();
                        cx.defer(move |app| {
                            let _ = handle.update(app, |_, window, _| window.refresh());
                        });
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
}

/// Shared geometry and appearance for select controls and their detached menus.
pub const METRO_SELECT_GAP: f32 = 6.0;
/// Height of one compact select option.
pub const METRO_SELECT_ROW_HEIGHT: f32 = 26.0;
/// Vertical inset surrounding a detached select menu.
pub const METRO_SELECT_MENU_PADDING: f32 = 4.0;

/// Position a menu to the same width as its trigger, with a visible gap; flip
/// above only if there is insufficient room below. Coordinates share an origin.
#[must_use]
pub fn create_select_popup_rect(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    menu_height: f32,
    viewport_height: f32,
) -> (f32, f32, f32, bool) {
    let below = viewport_height - (y + height);
    if below < menu_height + METRO_SELECT_GAP && y > below {
        (
            x,
            width.max(1.0),
            (y - menu_height - METRO_SELECT_GAP).max(4.0),
            false,
        )
    } else {
        (x, width.max(1.0), y + height + METRO_SELECT_GAP, true)
    }
}

/// Fit a scrolling popup on the roomier side of its trigger without covering it.
/// Returns (x, width, top, actual height, opens below) in viewport coordinates.
#[must_use]
pub fn create_select_popup_rect_fit(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    desired_height: f32,
    viewport_height: f32,
) -> (f32, f32, f32, f32, bool) {
    let above = (y - METRO_SELECT_GAP - 4.0).max(0.0);
    let below = (viewport_height - y - height - METRO_SELECT_GAP - 4.0).max(0.0);
    let opens_below = below >= desired_height || (above < desired_height && below >= above);
    let actual = desired_height
        .min(if opens_below { below } else { above })
        .max(1.0);
    let top = if opens_below {
        y + height + METRO_SELECT_GAP
    } else {
        y - METRO_SELECT_GAP - actual
    };
    (x, width.max(1.0), top, actual, opens_below)
}

#[must_use]
/// Compute the height of a select popup including its border and insets.
pub fn create_select_menu_height(option_count: usize) -> f32 {
    option_count as f32 * METRO_SELECT_ROW_HEIGHT + 2.0 * METRO_SELECT_MENU_PADDING + 2.0
}

/// Match independently rounded option, padding and frame lengths at display scale.
#[must_use]
pub fn create_select_menu_height_at_scale(option_count: usize, scale: f32) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let device = |length: f32| (length * scale - 0.5).ceil();
    (option_count as f32 * device(METRO_SELECT_ROW_HEIGHT)
        + 2.0 * (device(METRO_SELECT_MENU_PADDING) + device(1.0).max(1.0)))
        / scale
}

/// Natural menu height unless the caller explicitly supplies a height limit.
/// Viewport fitting is separate; when content exceeds the actual viewport, show a scrollbar.
#[must_use]
pub fn create_select_requested_height(option_count: usize, height_limit: Option<f32>) -> f32 {
    let natural = create_select_menu_height(option_count);
    height_limit.map_or(natural, |limit| natural.min(limit.max(1.0)))
}

/// Clip a select label to its inner content area, leaving padding and any trailing icon clear.
pub fn create_select_value(value: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(value.into())
}

/// A select's trailing icon keeps its size while the adjacent value truncates.
pub fn create_select_indicator(name: IconName, size_px: f32, color: Hsla) -> gpui::Svg {
    create_icon(name, size_px, color).flex_shrink_0()
}

/// Themed select trigger shell with explicit open and hover feedback.
pub fn create_select_trigger(
    id: impl Into<ElementId>,
    ui: &UiTokens,
    open: bool,
) -> gpui::Stateful<gpui::Div> {
    create_select_trigger_configured(
        id,
        ui,
        SelectTriggerConfig {
            open,
            ..Default::default()
        },
    )
}

/// Presentation configuration for a reusable select. Editable controls supply their own
/// text hitbox and IME handler; the indicator remains a separately clickable menu trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelectTriggerConfig {
    pub open: bool,
    pub editable: bool,
    pub focused: bool,
}

pub fn create_select_trigger_configured(
    id: impl Into<ElementId>,
    ui: &UiTokens,
    config: SelectTriggerConfig,
) -> gpui::Stateful<gpui::Div> {
    let colors = crate::MetroDesignColors::from_ui(ui);
    let focus = colors.border_focus;
    let hover = colors.control_hover;
    let open = config.open;
    div()
        .id(id)
        .h(px(METRO_COMPACT_FORM_HEIGHT))
        .flex_shrink_0()
        .min_w_0()
        .overflow_hidden()
        .px(px(crate::METRO_INPUT_INSET))
        .bg(to_hsla(if open { hover } else { colors.surface_control }))
        .border_1()
        .border_color(to_hsla(if open || config.focused {
            focus
        } else {
            colors.border_control
        }))
        .hover(move |s| s.border_color(to_hsla(focus)).bg(to_hsla(hover)))
        .when(!config.editable, |el| el.cursor_pointer())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(crate::METRO_SPACE_RELATED))
}

/// Bordered and shadowed select popup; the caller supplies position and options.
pub fn create_select_menu(id: impl Into<ElementId>, ui: &UiTokens) -> gpui::Stateful<gpui::Div> {
    let colors = crate::MetroDesignColors::from_ui(ui);
    let primary = colors.overlay_shadow;
    let contact = primary.with_alpha((primary.a / 2).max(16));
    div()
        .id(id)
        .occlude()
        .bg(to_hsla(colors.surface_overlay))
        .border_1()
        .border_color(to_hsla(colors.border_overlay))
        .shadow(vec![
            BoxShadow {
                color: to_hsla(primary),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(18.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: to_hsla(contact),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ])
        .py(px(METRO_SELECT_MENU_PADDING))
        .flex()
        .flex_col()
}

/// Positioned select popup surface used by in-window dropdowns. The caller
/// supplies scroll handling, rows and any animation.
pub fn create_positioned_select_menu(
    id: impl Into<ElementId>,
    ui: &UiTokens,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
) -> gpui::Stateful<gpui::Div> {
    create_select_menu(id, ui)
        .absolute()
        .top(px(top))
        .left(px(left))
        .w(px(width))
        .h(px(height))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Compact select row with selected and hover feedback; caller attaches action.
pub fn create_select_option(
    id: impl Into<ElementId>,
    ui: &UiTokens,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    let hover = ui.menu_hover;
    div()
        .id(id)
        .h(px(METRO_SELECT_ROW_HEIGHT))
        .min_w_0()
        .flex_shrink_0()
        .overflow_hidden()
        .px(px(10.0))
        .bg(if selected {
            to_hsla(ui.active)
        } else {
            gpui::transparent_black()
        })
        .hover(move |s| s.bg(to_hsla(hover)))
        .text_color(to_hsla(ui.ink))
        .text_size(crate::ui_text_size(12.0))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(crate::METRO_SPACE_RELATED))
}

/// Shared appearance for standard single-line form controls.
pub fn create_form_field<E: StatefulInteractiveElement + Styled>(
    el: E,
    ui: &UiTokens,
    focused: bool,
) -> E {
    let colors = crate::MetroDesignColors::from_ui(ui);
    let bg = colors.surface_control;
    let line = if focused {
        colors.border_focus
    } else {
        colors.border_control
    };
    let hover_line = colors.border_focus;
    let hover_bg = colors.control_hover;
    el.bg(to_hsla(bg))
        .border_1()
        .border_color(to_hsla(line))
        .hover(move |s| s.border_color(to_hsla(hover_line)).bg(to_hsla(hover_bg)))
}

#[cfg(test)]
mod select_tests {
    use super::*;
    #[test]
    fn compact_text_and_select_shells_have_the_same_fixed_height() {
        use term_theme::{MetroTheme, MetroThemeMode};
        for theme in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(theme).ui;
            let mut field = create_form_text_input("field", &ui, false);
            let mut select = create_select_trigger("select", &ui, false);
            assert_eq!(
                field.style().size.height,
                Some(px(METRO_COMPACT_FORM_HEIGHT).into())
            );
            assert_eq!(
                select.style().size.height,
                Some(px(METRO_COMPACT_FORM_HEIGHT).into())
            );
            assert_eq!(field.style().flex_shrink, Some(0.0));
        }
    }

    #[test]
    fn viewport_keeps_caret_visible_and_clamps_after_shrinking() {
        assert_eq!(
            follow_caret(px(0.0), px(100.0), px(300.0), px(300.0)),
            px(202.0)
        );
        assert_eq!(
            follow_caret(px(202.0), px(100.0), px(300.0), px(0.0)),
            px(0.0)
        );
        assert_eq!(
            follow_caret(px(200.0), px(100.0), px(40.0), px(40.0)),
            px(0.0)
        );
        assert_eq!(
            follow_caret(px(50.0), px(100.0), px(300.0), px(80.0)),
            px(50.0)
        );
    }

    #[test]
    fn select_height_is_natural_without_an_explicit_limit() {
        assert_eq!(
            create_select_menu_height_at_scale(3, 1.0),
            create_select_menu_height(3)
        );
        assert_eq!(
            create_select_menu_height_at_scale(3, 1.1),
            (3.0 * 29.0 + 2.0 * 5.0) / 1.1
        );
        assert_eq!(
            create_select_requested_height(20, None),
            create_select_menu_height(20)
        );
        assert_eq!(create_select_requested_height(20, Some(320.0)), 320.0);
        assert_eq!(
            create_select_requested_height(2, Some(320.0)),
            create_select_menu_height(2)
        );
    }

    #[test]
    fn tall_popup_is_clipped_on_roomier_side_without_overlapping_trigger() {
        let (_, _, y, height, below) =
            create_select_popup_rect_fit(10.0, 250.0, 100.0, 26.0, 320.0, 450.0);
        assert!(!below);
        assert!(height < 320.0);
        assert!(y >= 4.0);
        assert_eq!(y + height + METRO_SELECT_GAP, 250.0);
        let (_, _, y, height, below) =
            create_select_popup_rect_fit(10.0, 50.0, 100.0, 26.0, 320.0, 450.0);
        assert!(below);
        assert_eq!((y, height), (82.0, 320.0));
    }

    #[test]
    fn popup_uses_shared_gap_alignment_and_flips() {
        let h = create_select_menu_height(6);
        assert_eq!(
            create_select_popup_rect(20.0, 40.0, 120.0, 26.0, h, 400.0),
            (20.0, 120.0, 72.0, true)
        );
        assert_eq!(
            create_select_popup_rect(20.0, 330.0, 120.0, 26.0, h, 400.0),
            (20.0, 120.0, 330.0 - h - METRO_SELECT_GAP, false)
        );
    }

    #[test]
    fn settings_fieldset_returns_a_div() {
        let ui = term_theme::MetroTheme::for_mode(term_theme::MetroThemeMode::Dark).ui;
        let _: gpui::Div = create_settings_fieldset("Category", &ui, gpui::div());
    }
}

#[cfg(test)]
mod number_stepper_tests {
    use super::*;
    use term_theme::{MetroTheme, MetroThemeMode};

    #[test]
    fn stepper_palette_and_arrow_colors_follow_theme_tokens() {
        for mode in MetroThemeMode::ALL {
            let ui = MetroTheme::for_mode(mode).ui;
            let colors = number_stepper_colors(&ui, false, false, false);
            assert_eq!(colors.line, to_hsla(ui.sender_field_line));
            assert_eq!(colors.focus, to_hsla(ui.control_focus));
            assert_eq!(colors.background, to_hsla(ui.control_bg));
            assert_eq!(colors.hover_background, to_hsla(ui.control_hover));
            assert_eq!(colors.button_hover_background, to_hsla(ui.stepper_hover_bg));
            assert_eq!(colors.text, to_hsla(ui.ink));

            let dark = number_stepper_colors(&ui, true, true, false);
            assert_eq!(dark.line, to_hsla(ui.control_line));
            assert_eq!(dark.background, to_hsla(ui.control_hover));
            assert_eq!(dark.button_hover_background, to_hsla(ui.menu_hover));
            assert_eq!(dark.text, to_hsla(ui.control_text));
        }
    }

    #[test]
    fn stepper_arrows_distinguish_disabled_normal_focus_and_hover() {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        let disabled = number_stepper_arrow_color(&ui, false, true, true, true, true);
        let normal = number_stepper_arrow_color(&ui, false, false, false, false, false);
        let focused = number_stepper_arrow_color(&ui, false, false, true, false, false);
        let box_hov = number_stepper_arrow_color(&ui, false, false, false, true, false);
        let btn_hov = number_stepper_arrow_color(&ui, false, false, true, true, true);
        assert_eq!(disabled, ui.stepper_disabled);
        assert_eq!(normal, ui.stepper_normal);
        assert_eq!(focused, ui.control_focus);
        assert_eq!(box_hov, ui.control_focus);
        assert_eq!(btn_hov, ui.ink);

        assert_eq!(
            number_stepper_arrow_color(&ui, true, true, false, false, false),
            ui.muted.with_alpha(89)
        );
        assert_eq!(
            number_stepper_arrow_color(&ui, true, false, false, false, true),
            ui.ink
        );
        assert_eq!(
            number_stepper_arrow_color(&ui, true, false, false, false, false),
            ui.muted
        );
    }

    #[test]
    fn positioned_select_menu_keeps_square_absolute_geometry() {
        let ui = MetroTheme::for_mode(MetroThemeMode::Dark).ui;
        let mut menu = create_positioned_select_menu("select-test", &ui, 10.0, 20.0, 148.0, 88.0);
        let style = menu.style();
        assert_eq!(style.position, Some(gpui::Position::Absolute));
        assert_eq!(style.size.width, Some(px(148.0).into()));
        assert_eq!(style.size.height, Some(px(88.0).into()));
        assert!(style.corner_radii.top_left.is_none());
    }
}
