// Every screen: checkboxes, radio buttons and segmented controls.

//! The controls that choose: the checkbox, the three-state box, the radio button and the segmented
//! control.

use super::{
    Arc, Color32, CornerRadius, FontId, Galley, Icon, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, Vec2, count_f32, egui, spans, theme,
};

/// Draws a checkbox with its label (`.check`, `.box`).
///
/// @param ui where to draw.
/// @param checked the value; flipped on click.
/// @param label the text after the box.
/// @return the response of the whole line.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, label: &[(&str, FontId, Color32)]) -> Response {
    let theme = theme();
    let response = line_of_text(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
        if *checked {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), theme.primary);
            Icon::Check.paint(
                ui,
                Rect::from_center_size(rect.center(), Vec2::splat(12.0)),
                theme.on_primary,
            );
        } else {
            ui.painter().rect(
                rect,
                CornerRadius::same(4),
                theme.surface,
                theme.control_stroke(),
                StrokeKind::Inside,
            );
        }
        spans(ui, label);
    });
    let response = response.interact(Sense::click());
    if response.clicked() {
        *checked = !*checked;
    }
    let text = plain_text(label);
    let state = *checked;
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, state, &text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The state of a [`tristate_box`]: ticked, empty, or a dash for "the items differ".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxState {
    On,
    Off,
    Mixed,
}

/// Paints one 16-point box (`.box`, `.box.on`, `.box.mixed`): blue with a tick, white with a
/// grey border, or white with a blue border and a short blue dash.
///
/// @param ui where to draw.
/// @param rect the box.
/// @param state what it shows.
pub(super) fn paint_state_box(ui: &Ui, rect: Rect, state: BoxState) {
    let theme = theme();
    match state {
        BoxState::On => {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(4), theme.primary);
            Icon::Check.paint(
                ui,
                Rect::from_center_size(rect.center(), Vec2::splat(12.0)),
                theme.on_primary,
            );
        }
        BoxState::Off => {
            ui.painter().rect(
                rect,
                CornerRadius::same(4),
                theme.surface,
                theme.control_stroke(),
                StrokeKind::Inside,
            );
        }
        BoxState::Mixed => {
            ui.painter().rect(
                rect,
                CornerRadius::same(4),
                theme.surface,
                Stroke::new(theme.stroke_control, theme.primary),
                StrokeKind::Inside,
            );
            ui.painter().rect_filled(
                Rect::from_center_size(rect.center(), Vec2::new(8.0, 2.0)),
                CornerRadius::same(1),
                theme.primary,
            );
        }
    }
}

/// Draws a box alone, in a rect the caller chose (a cell of a grid).
///
/// @param ui where to draw.
/// @param rect the box.
/// @param click_area where a click counts (the box and its label).
/// @param state what it shows.
/// @param name what it is called for screen readers and tests ("Owner Read").
/// @return the response; `clicked()` is the click.
pub fn tristate_box(
    ui: &mut Ui,
    rect: Rect,
    click_area: Rect,
    state: BoxState,
    name: &str,
) -> Response {
    paint_state_box(ui, rect, state);
    let response = ui.interact(
        click_area,
        ui.scope_id().with(("state-box", name)),
        Sense::click(),
    );
    response.widget_info(|| match state {
        BoxState::On => egui::WidgetInfo::selected(egui::Role::CheckBox, true, true, name),
        BoxState::Off => egui::WidgetInfo::selected(egui::Role::CheckBox, true, false, name),
        // No selected value: screen readers announce a mixed check box.
        BoxState::Mixed => egui::WidgetInfo::labeled(egui::Role::CheckBox, true, name),
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Lays out a control and its label on one line that is as high as the text (the mockups'
/// `.check` and `.radio` rows), not as high as the theme's 24-point control height.
///
/// @param ui where to draw.
/// @param content draws the control and the label, left to right 8 points apart.
/// @return the response of the whole line.
pub(super) fn line_of_text(ui: &mut Ui, content: impl FnOnce(&mut Ui)) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            content(ui);
        })
        .response
    })
    .inner
}

/// Joins the parts of a label into plain text.
///
/// @param label the parts.
/// @return the text.
pub(super) fn plain_text(label: &[(&str, FontId, Color32)]) -> String {
    label.iter().map(|(part, _, _)| *part).collect()
}

/// Draws a radio button with its label (`.radio`).
///
/// @param ui where to draw.
/// @param selected true when this option is chosen.
/// @param label the text after the circle.
/// @return the response of the whole line; `clicked()` chooses it.
pub fn radio(ui: &mut Ui, selected: bool, label: &[(&str, FontId, Color32)]) -> Response {
    let theme = theme();
    let response = line_of_text(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
        if selected {
            ui.painter()
                .circle_filled(rect.center(), 8.0, theme.primary);
            ui.painter()
                .circle_filled(rect.center(), 3.0, theme.surface);
        } else {
            ui.painter()
                .circle(rect.center(), 7.25, theme.surface, theme.control_stroke());
        }
        spans(ui, label);
    });
    let response = response.interact(Sense::click());
    let text = plain_text(label);
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, &text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One part of a [`segmented`] control.
pub struct Segment<'a> {
    pub label: &'a str,
    /// A small count after the label ("Queue 5"), or "".
    pub count: &'a str,
}

/// Draws a segmented control (`.seg`): parts side by side in one border, the chosen one blue.
///
/// @param ui where to draw.
/// @param segments the parts.
/// @param selected the index of the chosen part.
/// @param height 28 or 32 points.
/// @param width a fixed total width shared by the parts, or None to fit the labels.
/// @return the index of a clicked part.
pub fn segmented(
    ui: &mut Ui,
    segments: &[Segment<'_>],
    selected: usize,
    height: f32,
    width: Option<f32>,
) -> Option<usize> {
    segmented_with_off(ui, segments, selected, height, width, &[])
}

/// Draws a segmented control as [`segmented`] does, with some parts off: grey on the hover
/// fill, and a click on them does nothing (`.seg .off`).
///
/// @param ui where to draw.
/// @param segments the parts.
/// @param selected the index of the chosen part.
/// @param height 28 or 32 points.
/// @param width a fixed total width shared by the parts, or None to fit the labels.
/// @param off the indexes of the parts that cannot be chosen.
/// @return the index of a clicked part that is not off.
pub fn segmented_with_off(
    ui: &mut Ui,
    segments: &[Segment<'_>],
    selected: usize,
    height: f32,
    width: Option<f32>,
    off: &[usize],
) -> Option<usize> {
    let theme = theme();
    let font = theme.body(13.0);
    let galleys: Vec<(Arc<Galley>, Option<Arc<Galley>>)> = segments
        .iter()
        .map(|segment| {
            let label = ui.painter().layout_no_wrap(
                segment.label.to_owned(),
                font.clone(),
                Color32::PLACEHOLDER,
            );
            let count = (!segment.count.is_empty()).then(|| {
                ui.painter().layout_no_wrap(
                    segment.count.to_owned(),
                    theme.body(11.0),
                    Color32::PLACEHOLDER,
                )
            });
            (label, count)
        })
        .collect();
    let natural: Vec<f32> = galleys
        .iter()
        .map(|(label, count)| {
            label.size().x + 22.0 + count.as_ref().map_or(0.0, |count| count.size().x + 6.0)
        })
        .collect();
    let total: f32 = width.unwrap_or_else(|| natural.iter().sum::<f32>() + 3.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total, height), Sense::hover());
    let inner = rect.shrink(theme.stroke_control);
    let share = if width.is_some() {
        (inner.width()) / count_f32(segments.len().max(1))
    } else {
        0.0
    };
    let mut clicked = None;
    let mut x = inner.left();
    let clip = ui.painter().with_clip_rect(inner);
    ui.painter()
        .rect_filled(rect, theme.corner(theme.radius_control), theme.surface);
    for (index, ((label, count), natural_width)) in galleys.into_iter().zip(natural).enumerate() {
        let part_width = if width.is_some() {
            share
        } else {
            natural_width
        };
        let part = Rect::from_min_size(
            Pos2::new(x, inner.top()),
            Vec2::new(part_width, inner.height()),
        );
        let response = ui.interact(part, ui.scope_id().with(("segment", index)), Sense::click());
        let on = index == selected;
        let is_off = off.contains(&index);
        let name = segments.get(index).map_or("", |segment| segment.label);
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, !is_off, on, name));
        if on {
            clip.rect_filled(part, CornerRadius::ZERO, theme.primary);
        } else if is_off || response.hovered() {
            clip.rect_filled(part, CornerRadius::ZERO, theme.hover);
        }
        if index > 0 && !on && index != selected + 1 {
            clip.line_segment(
                [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
                theme.line_stroke(),
            );
        }
        let color = if on {
            theme.on_primary
        } else if is_off {
            theme.disabled
        } else {
            theme.ink
        };
        let count_width = count.as_ref().map_or(0.0, |count| count.size().x + 6.0);
        let content = label.size().x + count_width;
        let left = part.center().x - content / 2.0;
        let label_height = label.size().y;
        clip.galley(
            Pos2::new(left, part.center().y - label_height / 2.0),
            label.clone(),
            color,
        );
        if let Some(count) = count {
            let count_color = if on { theme.primary_tint } else { theme.muted };
            let size = count.size();
            clip.galley(
                Pos2::new(
                    left + label.size().x + 6.0,
                    part.center().y - size.y / 2.0 + 0.5,
                ),
                count,
                count_color,
            );
        }
        if response.clicked() && !is_off {
            clicked = Some(index);
        }
        x += part_width;
    }
    ui.painter().rect_stroke(
        rect,
        theme.corner(theme.radius_control),
        theme.control_stroke(),
        StrokeKind::Inside,
    );
    clicked
}
