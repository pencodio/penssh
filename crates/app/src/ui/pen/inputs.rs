// Every screen: text inputs, cards and frames.

//! The text input and the frames drawn around inputs and cards.

use super::{
    Align, Color32, CornerRadius, Frame, Icon, Id, Layout, Margin, Pos2, Rect, Response, Sense,
    Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2, egui, theme,
};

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
