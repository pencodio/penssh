// Every screen: buttons, chips, inputs, checkboxes, segmented controls, hatching, spinners and busy bars.

//! Small widgets drawn the way the mockups draw them (`design/build-screens.js`, `BASE_CSS`).
//! Every colour comes from [`theme()`].

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Galley, Id, Layout, Margin, Pos2,
    Rect, Response, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2,
    text::LayoutJob,
};
use std::sync::Arc;

use crate::ui::icons::Icon;
use crate::ui::theme::theme;

mod button;
mod choices;
mod inputs;

pub use button::*;
pub use choices::*;
pub use inputs::*;

/// Lays out one line of text, cut with "…" when it is wider than `max_width`.
///
/// @param ui where it will be drawn.
/// @param text the text.
/// @param font the font.
/// @param max_width the widest it may be.
/// @return the laid-out text; its colour comes from the painter call.
pub fn elided(ui: &Ui, text: &str, font: FontId, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, Color32::PLACEHOLDER);
    job.wrap.max_width = max_width.max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ui.painter().layout_job(job)
}

/// Lays out one line of text, cut in the middle with "…" when it is wider than `max_width`, so
/// both the start and the end of a path stay readable.
///
/// @param ui where it will be drawn.
/// @param text the text.
/// @param font the font.
/// @param max_width the widest it may be.
/// @return the laid-out text; its colour comes from the painter call.
pub fn elided_middle(ui: &Ui, text: &str, font: FontId, max_width: f32) -> Arc<Galley> {
    let layout = |line: String| {
        ui.painter()
            .layout_no_wrap(line, font.clone(), Color32::PLACEHOLDER)
    };
    let whole = layout(text.to_owned());
    if whole.size().x <= max_width {
        return whole;
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |kept: usize| -> String {
        let front = kept.div_ceil(2);
        let back = kept / 2;
        let start: String = chars.iter().take(front).collect();
        let end: String = chars.iter().skip(chars.len() - back).collect();
        format!("{start}…{end}")
    };
    // The most characters that still fit, found by halving.
    let mut fits = 0;
    let mut too_many = chars.len();
    while too_many - fits > 1 {
        let middle = (fits + too_many) / 2;
        if layout(cut(middle)).size().x <= max_width {
            fits = middle;
        } else {
            too_many = middle;
        }
    }
    layout(cut(fits))
}

/// Draws one line of text at its natural size, cut with "…" when it does not fit the space left.
///
/// @param ui where to draw.
/// @param text the text.
/// @param font the font.
/// @param color the colour.
/// @return the response.
pub fn text(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> Response {
    let galley = elided(ui, text, font, ui.available_width());
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    response
}

/// Draws wrapped text that fills the width.
///
/// @param ui where to draw.
/// @param text the text.
/// @param font the font.
/// @param color the colour.
/// @return the response.
pub fn wrapped(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> Response {
    let job = LayoutJob::simple(text.to_owned(), font, color, ui.available_width());
    let galley = ui.painter().layout_job(job);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    response
}

/// Draws a text link (`<a>`): one line of coloured text that gets an underline and the
/// pointing-hand cursor when the pointer is over it.
///
/// @param ui where to draw.
/// @param text the link text, also its accessible label.
/// @param font the font.
/// @param color the colour.
/// @return the response; `clicked()` is true once per click.
pub fn link(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> Response {
    let galley = elided(ui, text, font, ui.available_width());
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    ui.painter().galley(rect.min, galley, color);
    if response.hovered() {
        let y = rect.bottom() - 1.5;
        ui.painter().line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, color),
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, text));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Draws text made of parts in different fonts and colours, wrapped to the width.
///
/// @param ui where to draw.
/// @param parts the text, font and colour of each part.
/// @return the response.
pub fn spans(ui: &mut Ui, parts: &[(&str, FontId, Color32)]) -> Response {
    let mut job = LayoutJob::default();
    for (part, font, color) in parts {
        job.append(
            part,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: *color,
                ..Default::default()
            },
        );
    }
    job.wrap.max_width = ui.available_width();
    let galley = ui.painter().layout_job(job);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, theme().ink);
    response
}

/// Draws an icon of a given size where the layout puts it.
///
/// @param ui where to draw.
/// @param icon the icon.
/// @param size the size in points.
/// @param color the colour.
/// @return the response.
pub fn icon(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    icon.paint(ui, rect, color);
    response
}

/// Draws the hatching of empty states: 1-point lines at 45°, 7 points apart.
///
/// @param painter the painter.
/// @param rect the area to fill.
pub fn hatch(painter: &egui::Painter, rect: Rect) {
    hatch_with(painter, rect, Stroke::new(1.0, theme().hatch));
}

/// Draws the hatching with a stroke of its own, at the same 45° and spacing as [`hatch`]: the
/// bar of a job whose end is not known (`.bar.hatch`) uses darker, 2-point lines.
///
/// @param painter the painter.
/// @param rect the area to fill.
/// @param stroke the colour and width of the lines.
pub fn hatch_with(painter: &egui::Painter, rect: Rect, stroke: Stroke) {
    let theme = theme();
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let mut offset = -rect.height();
    while offset < rect.width() {
        let start = Pos2::new(rect.left() + offset, rect.bottom());
        let end = Pos2::new(start.x + rect.height(), rect.top());
        painter.line_segment([start, end], stroke);
        offset += theme.hatch_spacing * std::f32::consts::SQRT_2;
    }
}

/// Draws an empty state: a hatched box with a white label in the middle (`.empty.hatch`).
///
/// @param ui where to draw.
/// @param rect the box.
/// @param message the label.
pub fn empty_state(ui: &Ui, rect: Rect, message: &str) {
    let theme = theme();
    ui.painter()
        .rect_filled(rect, theme.corner(theme.radius_control), theme.surface);
    hatch(ui.painter(), rect.shrink(0.5));
    let galley = ui
        .painter()
        .layout_no_wrap(message.to_owned(), theme.body(13.0), theme.muted);
    let label = Rect::from_center_size(rect.center(), galley.size() + Vec2::new(20.0, 8.0));
    ui.painter()
        .rect_filled(label, theme.corner(theme.radius_chip), theme.surface);
    ui.painter()
        .galley(label.center() - galley.size() / 2.0, galley, theme.muted);
}

/// How often a turning spinner asks for its next frame: about 30 frames a second, smooth enough
/// for a 1.25 s turn without drawing every frame the screen could show.
pub const SPINNER_FRAME: std::time::Duration = std::time::Duration::from_millis(33);

/// Draws a turning spinner: a light ring with a coloured quarter (`.spin`).
///
/// @param ui where to draw; asks for the next frame.
/// @param center the centre.
/// @param ring the colour of the ring.
/// @param head the colour of the moving quarter.
pub fn spinner(ui: &Ui, center: Pos2, ring: Color32, head: Color32) {
    let radius = 7.0;
    ui.painter()
        .circle_stroke(center, radius, Stroke::new(2.0, ring));
    let start = angle_of_time(ui.input(|input| input.time));
    let points: Vec<Pos2> = (0..=12_u8)
        .map(|step| {
            let angle = start + f32::from(step) / 12.0 * std::f32::consts::FRAC_PI_2;
            let (sin, cos) = angle.sin_cos();
            Pos2::new(center.x + radius * cos, center.y + radius * sin)
        })
        .collect();
    ui.painter()
        .add(Shape::line(points, Stroke::new(2.0, head)));
    ui.ctx().request_repaint_after(SPINNER_FRAME);
}

/// The angle of the spinner's head at a time: one turn every 1.25 s.
///
/// @param time seconds since the app started.
/// @return the angle in radians, from 0 to 2π.
#[expect(
    clippy::cast_possible_truncation,
    reason = "an angle below 2π fits f32 with room to spare"
)]
fn angle_of_time(time: f64) -> f32 {
    ((time * 5.0) % std::f64::consts::TAU) as f32
}

/// Draws the bar of something whose end is not known yet, such as files being counted: a
/// segment slides from left to right over the track (`.bar.busy`, `busy_bar` in the tokens).
///
/// @param ui where to draw; asks for the next frame.
/// @param rect the bar.
/// @param track the colour of the track.
/// @param color the colour of the segment.
pub fn busy_bar(ui: &Ui, rect: Rect, track: Color32, color: Color32) {
    let theme = theme();
    let radius = rect.height() / 2.0;
    ui.painter().rect_filled(rect, radius, track);
    let left = busy_segment_left(ui.input(|input| input.time));
    let segment = Rect::from_min_size(
        Pos2::new(rect.left() + rect.width() * left, rect.top()),
        Vec2::new(rect.width() * theme.busy_bar_segment, rect.height()),
    );
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .rect_filled(segment, radius, color);
    ui.ctx().request_repaint_after(SPINNER_FRAME);
}

/// Where the busy bar's segment starts at a time, as a part of the bar's width: from just left
/// of the bar to its right end once a period. At time 0 it is in the middle, as the mockups
/// draw it.
///
/// @param time seconds since the app started.
/// @return the left end, from minus the segment to 1.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a part of a bar between -1 and 1 fits f32 with room to spare"
)]
fn busy_segment_left(time: f64) -> f32 {
    let theme = theme();
    let segment = f64::from(theme.busy_bar_segment);
    let phase = (time / theme.busy_bar_period + 0.5).rem_euclid(1.0);
    (phase * (1.0 + segment) - segment) as f32
}

/// Converts a count for drawing and layout.
///
/// @param count the count.
/// @return the count as f32, at most 65 535.
pub fn count_f32(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

/// Draws a field label above a control (`.field > label`).
///
/// @param ui where to draw.
/// @param label the text.
pub fn field_label(ui: &mut Ui, label: &str) {
    let theme = theme();
    text(ui, label, theme.body(12.0), theme.ink2);
}

/// Draws a note box: an icon and wrapped text on a tinted background (`.note`).
///
/// @param ui where to draw.
/// @param icon the icon and its colour, or None.
/// @param fill the background.
/// @param border the border colour, or None.
/// @param body the text.
pub fn note(
    ui: &mut Ui,
    icon: Option<(Icon, Color32)>,
    fill: Color32,
    border: Option<Color32>,
    body: impl FnOnce(&mut Ui),
) {
    let mut frame = Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10));
    if let Some(border) = border {
        frame = frame.stroke(Stroke::new(1.0, border));
    }
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if let Some((icon, color)) = icon {
                ui.add_space(0.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 18.0), Sense::hover());
                icon.paint(
                    ui,
                    Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
                    color,
                );
            }
            ui.vertical(body);
        });
    });
}

/// Draws a grey code box with lines of names (`.code`); a line that is too long wraps.
///
/// @param ui the dialog body.
/// @param lines the lines, separated by newlines.
pub fn code_box(ui: &mut Ui, lines: &str) {
    let theme = theme();
    Frame::new()
        .fill(theme.subtle)
        .corner_radius(theme.corner(theme.radius_input))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            for line in lines.lines() {
                wrapped(ui, line, theme.mono(12.0), theme.ink);
            }
        });
}

/// Draws a horizontal divider line across a rect.
///
/// @param ui where to draw.
/// @param left start x.
/// @param right end x.
/// @param y the line's y.
/// @param color the colour.
pub fn hline(ui: &Ui, left: f32, right: f32, y: f32, color: Color32) {
    ui.painter().line_segment(
        [Pos2::new(left, y + 0.5), Pos2::new(right, y + 0.5)],
        Stroke::new(1.0, color),
    );
}

/// Lays out a ui at an exact place.
///
/// @param ui the parent ui.
/// @param rect the place.
/// @param layout the layout inside.
/// @param id_salt a name for the child.
/// @param add the contents.
/// @return what `add` returned.
pub fn place<R>(
    ui: &mut Ui,
    rect: Rect,
    layout: Layout,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.scope_builder(
        UiBuilder::new()
            .id_salt(id_salt)
            .max_rect(rect)
            .layout(layout),
        add,
    )
    .inner
}

/// A row layout: left to right, centred vertically.
///
/// @return the layout.
pub fn row() -> Layout {
    Layout::left_to_right(Align::Center)
}

/// A row layout from the right edge.
///
/// @return the layout.
pub fn row_from_right() -> Layout {
    Layout::right_to_left(Align::Center)
}

/// Draws text with the middle of its left edge at a point.
///
/// @param ui where to draw.
/// @param pos the point.
/// @param text the text.
/// @param font the font.
/// @param color the colour.
/// @return the rect the text took.
pub fn paint_text(ui: &Ui, pos: Pos2, text: &str, font: FontId, color: Color32) -> Rect {
    ui.painter()
        .text(pos, Align2::LEFT_CENTER, text, font, color)
}

/// A stable id for something drawn in a window.
///
/// @param parts what makes it unique.
/// @return the id.
pub fn id(parts: impl std::hash::Hash + std::fmt::Debug) -> Id {
    Id::unique(parts)
}
