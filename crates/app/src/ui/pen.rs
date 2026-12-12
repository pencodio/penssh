// Every screen: buttons, chips, inputs, checkboxes, segmented controls, hatching and spinners.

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

/// How a [`Button`] looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// Filled blue with white text (`.btn-p`).
    Primary,
    /// White with a grey border (`.btn`).
    Secondary,
    /// White with a light red border and red text (`.btn-d`).
    Danger,
    /// Filled red with white text (`.btn-dp`), only in the Delete dialog.
    DangerSolid,
    /// Light blue with a blue border: a toggle that is on (`.btn-on`).
    On,
}

/// The height of a [`Button`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonSize {
    /// 32 points, 13 pt text.
    Normal,
    /// 28 points, 13 pt text (`.btn-s`).
    Small,
    /// 24 points, 12 pt text (`.btn-t`).
    Tiny,
}

impl ButtonSize {
    /// The button height.
    ///
    /// @return the height in points.
    fn height(self) -> f32 {
        match self {
            ButtonSize::Normal => theme().control_height,
            ButtonSize::Small => theme().small_control_height,
            ButtonSize::Tiny => theme().tiny_button_height,
        }
    }

    /// The space left and right of the content.
    ///
    /// @return the padding in points.
    fn padding(self) -> f32 {
        match self {
            ButtonSize::Normal => 12.0,
            ButtonSize::Small => 9.0,
            ButtonSize::Tiny => 8.0,
        }
    }

    /// The text size.
    ///
    /// @return the size in points.
    fn font_size(self) -> f32 {
        match self {
            ButtonSize::Normal | ButtonSize::Small => 13.0,
            ButtonSize::Tiny => 12.0,
        }
    }

    /// The corner radius.
    ///
    /// @return the radius.
    fn radius(self) -> u8 {
        match self {
            ButtonSize::Normal | ButtonSize::Small => theme().radius_control,
            ButtonSize::Tiny => 6,
        }
    }
}

/// A button: text, an optional icon before it, or only an icon (square).
#[derive(Debug, Clone)]
pub struct Button {
    text: String,
    icon: Option<Icon>,
    icon_size: f32,
    kind: ButtonKind,
    size: ButtonSize,
    enabled: bool,
    /// The name for screen readers and tests of a button without text ("Bookmarks").
    name: Option<String>,
}

impl Button {
    /// A secondary button of normal size.
    ///
    /// @param text the label; empty for an icon-only button.
    /// @return the button.
    pub fn new(text: impl Into<String>) -> Button {
        Button {
            text: text.into(),
            icon: None,
            icon_size: 16.0,
            kind: ButtonKind::Secondary,
            size: ButtonSize::Normal,
            enabled: true,
            name: None,
        }
    }

    /// A primary button of normal size.
    ///
    /// @param text the label.
    /// @return the button.
    pub fn primary(text: impl Into<String>) -> Button {
        Button::new(text).kind(ButtonKind::Primary)
    }

    /// Sets how the button looks.
    ///
    /// @param kind the kind.
    /// @return the button.
    pub fn kind(mut self, kind: ButtonKind) -> Button {
        self.kind = kind;
        self
    }

    /// Sets the height.
    ///
    /// @param size the size.
    /// @return the button.
    pub fn size(mut self, size: ButtonSize) -> Button {
        self.size = size;
        if size == ButtonSize::Tiny {
            self.icon_size = 12.0;
        }
        self
    }

    /// Puts an icon before the text.
    ///
    /// @param icon the icon.
    /// @return the button.
    pub fn icon(mut self, icon: Icon) -> Button {
        self.icon = Some(icon);
        self
    }

    /// Changes the icon size (16 by default, 12 for tiny buttons).
    ///
    /// @param size the size in points.
    /// @return the button.
    pub fn icon_size(mut self, size: f32) -> Button {
        self.icon_size = size;
        self
    }

    /// Names a button without text for screen readers and tests.
    ///
    /// @param name the name: "Bookmarks".
    /// @return the button.
    pub fn name(mut self, name: &str) -> Button {
        self.name = Some(name.to_owned());
        self
    }

    /// Enables or disables the button.
    ///
    /// @param enabled false to grey it out.
    /// @return the button.
    pub fn enabled(mut self, enabled: bool) -> Button {
        self.enabled = enabled;
        self
    }

    /// Draws the button.
    ///
    /// @param ui where to draw.
    /// @return the response; `clicked()` is false when the button is disabled.
    pub fn show(self, ui: &mut Ui) -> Response {
        let theme = theme();
        let font = theme.body(self.size.font_size());
        let galley = (!self.text.is_empty()).then(|| {
            ui.painter()
                .layout_no_wrap(self.text.clone(), font, Color32::PLACEHOLDER)
        });
        let gap = 6.0;
        let content = self.content_width(galley.as_ref().map(|text| text.size().x));
        let width = self.width(ui);
        let height = self.size.height();
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width.round(), height), sense);
        if ui.is_rect_visible(rect) {
            let hovered = self.enabled && response.hovered();
            let pressed = self.enabled && response.is_pointer_button_down_on();
            let (fill, border, color) = self.colors(hovered, pressed);
            ui.painter().rect(
                rect,
                CornerRadius::same(self.size.radius()),
                fill,
                Stroke::new(theme.stroke_control, border),
                StrokeKind::Inside,
            );
            let mut x = rect.center().x - content / 2.0;
            if let Some(icon) = self.icon {
                let square = Rect::from_center_size(
                    Pos2::new(x + self.icon_size / 2.0, rect.center().y),
                    Vec2::splat(self.icon_size),
                );
                icon.paint(ui, square, color);
                x += self.icon_size + gap;
            }
            if let Some(text) = galley {
                let size = text.size();
                ui.painter()
                    .galley(Pos2::new(x, rect.center().y - size.y / 2.0), text, color);
            }
        }
        let label = self.name.clone().unwrap_or_else(|| self.text.clone());
        let enabled = self.enabled;
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &label));
        if self.enabled {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        }
    }

    /// The width of the icon, the gap and the text.
    ///
    /// @param text_width the width of the label, or None without one.
    /// @return the width in points.
    fn content_width(&self, text_width: Option<f32>) -> f32 {
        let mut content = 0.0;
        if self.icon.is_some() {
            content += self.icon_size;
        }
        if let Some(text_width) = text_width {
            if self.icon.is_some() {
                content += 6.0;
            }
            content += text_width;
        }
        content
    }

    /// How wide the button will be, to leave room for it before it is drawn.
    ///
    /// @param ui where it will be drawn.
    /// @return the width in points.
    pub fn width(&self, ui: &Ui) -> f32 {
        if self.text.is_empty() {
            return self.size.height();
        }
        let font = theme().body(self.size.font_size());
        let text = ui
            .painter()
            .layout_no_wrap(self.text.clone(), font, Color32::PLACEHOLDER);
        (self.content_width(Some(text.size().x)) + self.size.padding() * 2.0).round()
    }

    /// The fill, border and content colours.
    ///
    /// @param hovered the pointer is over the button.
    /// @param pressed the button is held down.
    /// @return fill, border, text colour.
    fn colors(&self, hovered: bool, pressed: bool) -> (Color32, Color32, Color32) {
        let theme = theme();
        if !self.enabled {
            return (theme.surface, theme.hatch, theme.disabled);
        }
        match self.kind {
            ButtonKind::Primary => {
                let fill = if hovered || pressed {
                    theme.primary_dark
                } else {
                    theme.primary
                };
                (fill, fill, theme.on_primary)
            }
            ButtonKind::DangerSolid => {
                let fill = if hovered || pressed {
                    theme.danger_dark
                } else {
                    theme.error_text
                };
                (fill, fill, theme.on_primary)
            }
            ButtonKind::Danger => {
                let fill = if hovered || pressed {
                    theme.error_box
                } else {
                    theme.surface
                };
                (fill, theme.error_border, theme.error_text)
            }
            ButtonKind::On => (theme.primary_tint, theme.primary, theme.primary_dark),
            ButtonKind::Secondary => {
                let fill = if pressed {
                    theme.chip
                } else if hovered {
                    theme.hover
                } else {
                    theme.surface
                };
                (fill, theme.control, theme.ink)
            }
        }
    }
}

/// The colour scheme of a [`chip`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChipKind {
    Grey,
    Ok,
    Primary,
    /// Light yellow with brown text and a yellow icon (`.chip-warn`): "No key".
    Warn,
}

/// Draws a chip: 22 points high, radius 5, 12 pt text, an optional icon (`.chip`).
///
/// @param ui where to draw.
/// @param icon the icon before the text, or None.
/// @param text the label.
/// @param kind the colours.
/// @param max_width the widest the chip may be; longer text is cut with "…".
/// @return the response.
pub fn chip(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    kind: ChipKind,
    max_width: f32,
) -> Response {
    let theme = theme();
    let (fill, color) = match kind {
        ChipKind::Grey => (theme.chip, theme.ink2),
        ChipKind::Ok => (theme.ok_tint, theme.ok),
        ChipKind::Primary => (theme.primary_tint, theme.primary_dark),
        ChipKind::Warn => (theme.warn_box, theme.warn_text),
    };
    let icon_color = if kind == ChipKind::Warn {
        theme.warn
    } else {
        color
    };
    let icon_width = if icon.is_some() { 12.0 + 5.0 } else { 0.0 };
    let galley = elided(ui, text, theme.body(12.0), max_width - 14.0 - icon_width);
    let width = galley.size().x + 14.0 + icon_width;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, theme.corner(theme.radius_chip), fill);
    let mut x = rect.left() + 7.0;
    if let Some(icon) = icon {
        icon.paint(
            ui,
            Rect::from_center_size(Pos2::new(x + 6.0, rect.center().y), Vec2::splat(12.0)),
            icon_color,
        );
        x += icon_width;
    }
    let size = galley.size();
    ui.painter()
        .galley(Pos2::new(x, rect.center().y - size.y / 2.0), galley, color);
    response
}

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
    let theme = theme();
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let stroke = Stroke::new(1.0, theme.hatch);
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

/// Converts a count for drawing and layout.
///
/// @param count the count.
/// @return the count as f32, at most 65 535.
pub fn count_f32(count: usize) -> f32 {
    f32::from(u16::try_from(count).unwrap_or(u16::MAX))
}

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
fn paint_state_box(ui: &Ui, rect: Rect, state: BoxState) {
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
fn line_of_text(ui: &mut Ui, content: impl FnOnce(&mut Ui)) -> Response {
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
fn plain_text(label: &[(&str, FontId, Color32)]) -> String {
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
        let name = segments.get(index).map_or("", |segment| segment.label);
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
        if on {
            clip.rect_filled(part, CornerRadius::ZERO, theme.primary);
        } else if response.hovered() {
            clip.rect_filled(part, CornerRadius::ZERO, theme.hover);
        }
        if index > 0 && !on && index != selected + 1 {
            clip.line_segment(
                [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
                theme.line_stroke(),
            );
        }
        let color = if on { theme.on_primary } else { theme.ink };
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
        if response.clicked() {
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

/// Options of a [`text_input`].
#[derive(Debug, Clone, Copy)]
pub struct InputStyle {
    pub height: f32,
    pub mono: bool,
    pub password: bool,
    /// An icon at the left (the search box).
    pub icon: Option<Icon>,
    /// 12 pt text and 8 points of padding (the filter box of the panes).
    pub small: bool,
    /// A red frame for a field that failed its check (`.input.err`, screen 1.2b).
    pub error: bool,
}

impl Default for InputStyle {
    fn default() -> Self {
        InputStyle {
            height: 32.0,
            mono: false,
            password: false,
            icon: None,
            small: false,
            error: false,
        }
    }
}

/// Draws a one-line text box (`.input`): white, grey 1-point border, a blue border with a light
/// ring while it has the keyboard.
///
/// @param ui where to draw; the box takes the width given.
/// @param id_salt a name for the text box that stays the same between frames.
/// @param text the text.
/// @param hint grey text shown while it is empty.
/// @param width the box width.
/// @param style height, font and icon.
/// @return the response of the text edit inside.
pub fn text_input(
    ui: &mut Ui,
    id_salt: &str,
    text: &mut String,
    hint: &str,
    width: f32,
    style: InputStyle,
) -> Response {
    let id = ui.scope_id().with(id_salt);
    text_input_with_id(ui, id, text, hint, width, style)
}

/// Draws a one-line text box as [`text_input`] does, with an id that does not depend on where
/// it is drawn: for passphrase fields, whose text box state (the undo history with copies of
/// the text) is wiped by that id and must not be left under an older one when the layout
/// around them changes.
///
/// @param ui where to draw; the box takes the width given.
/// @param id the text box's id.
/// @param text the text.
/// @param hint grey text shown while it is empty.
/// @param width the box width.
/// @param style height, font and icon.
/// @return the response of the text edit inside.
pub fn text_input_with_id(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    hint: &str,
    width: f32,
    style: InputStyle,
) -> Response {
    let theme = theme();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, style.height), Sense::hover());
    let focused = ui.memory(|memory| memory.has_focus(id));
    paint_input_frame(ui, rect, focused);
    if style.error && !focused {
        ui.painter().rect_stroke(
            rect,
            theme.corner(theme.radius_input),
            Stroke::new(1.5, theme.error_dot),
            StrokeKind::Inside,
        );
    }
    let font = if style.mono {
        theme.mono(12.0)
    } else if style.small {
        theme.body(12.0)
    } else {
        theme.body(13.0)
    };
    let padding = if style.small { 8.0 } else { 10.0 };
    let mut inner = rect.shrink2(Vec2::new(padding, 0.0));
    if let Some(icon) = style.icon {
        icon.paint(
            ui,
            Rect::from_center_size(
                Pos2::new(inner.left() + 7.0, rect.center().y),
                Vec2::splat(14.0),
            ),
            theme.muted,
        );
        inner.min.x += 20.0;
    }
    let row_height = ui.fonts_mut(|fonts| fonts.row_height(&font));
    let edit_rect = Rect::from_center_size(
        Pos2::new(inner.center().x, rect.center().y),
        Vec2::new(inner.width(), row_height),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(edit_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let mut hint_text = egui::RichText::new(hint).color(theme.disabled);
    if style.mono {
        hint_text = hint_text.font(font.clone());
    }
    let edit = TextEdit::singleline(text)
        .id(id)
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .font(font)
        .text_color(theme.ink)
        .hint_text(hint_text)
        .desired_width(edit_rect.width())
        .password(style.password);
    child.add(edit)
}

/// Paints the frame of a text box.
///
/// @param ui where to draw.
/// @param rect the box.
/// @param focused true while it has the keyboard.
pub fn paint_input_frame(ui: &Ui, rect: Rect, focused: bool) {
    let theme = theme();
    let radius = theme.corner(theme.radius_input);
    if focused {
        ui.painter().rect_filled(
            rect.expand(3.0),
            CornerRadius::same(theme.radius_input + 3),
            theme.primary_tint,
        );
        ui.painter().rect(
            rect,
            radius,
            theme.surface,
            Stroke::new(1.5, theme.primary),
            StrokeKind::Inside,
        );
    } else {
        ui.painter().rect(
            rect,
            radius,
            theme.surface,
            Stroke::new(1.0, theme.control),
            StrokeKind::Inside,
        );
    }
}

/// Paints a card's background and border.
///
/// @param ui where to draw.
/// @param rect the card.
pub fn paint_card(ui: &Ui, rect: Rect) {
    let theme = theme();
    ui.painter().rect(
        rect,
        theme.corner(theme.radius_card),
        theme.surface,
        theme.line_stroke(),
        StrokeKind::Inside,
    );
}

/// Paints a dashed border with rounded corners (the empty Key box).
///
/// @param ui where to draw.
/// @param rect the box; the border is drawn inside it.
/// @param radius the corner radius.
/// @param color the border colour.
pub fn paint_dashed_frame(ui: &Ui, rect: Rect, radius: f32, color: Color32) {
    let rect = rect.shrink(0.5);
    let corners = [
        (
            Pos2::new(rect.left() + radius, rect.top() + radius),
            180.0_f32,
        ),
        (Pos2::new(rect.right() - radius, rect.top() + radius), 270.0),
        (
            Pos2::new(rect.right() - radius, rect.bottom() - radius),
            0.0,
        ),
        (
            Pos2::new(rect.left() + radius, rect.bottom() - radius),
            90.0,
        ),
    ];
    let mut points = Vec::new();
    for (center, start) in corners {
        for step in 0..=6_u8 {
            let angle = (start + 15.0 * f32::from(step)).to_radians();
            points.push(Pos2::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            ));
        }
    }
    if let Some(first) = points.first().copied() {
        points.push(first);
    }
    ui.painter().extend(Shape::dashed_line(
        &points,
        Stroke::new(1.0, color),
        3.0,
        3.0,
    ));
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

/// Draws a grey code box with lines of names (`.code`).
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
                text(ui, line, theme.mono(12.0), theme.ink);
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
