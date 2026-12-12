// Every screen: buttons and chips.

//! The button and the chip, drawn the way the mockups draw them.

use super::{
    Color32, CornerRadius, Icon, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, egui,
    elided, theme,
};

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
    pub(super) fn height(self) -> f32 {
        match self {
            ButtonSize::Normal => theme().control_height,
            ButtonSize::Small => theme().small_control_height,
            ButtonSize::Tiny => theme().tiny_button_height,
        }
    }

    /// The space left and right of the content.
    ///
    /// @return the padding in points.
    pub(super) fn padding(self) -> f32 {
        match self {
            ButtonSize::Normal => 12.0,
            ButtonSize::Small => 9.0,
            ButtonSize::Tiny => 8.0,
        }
    }

    /// The text size.
    ///
    /// @return the size in points.
    pub(super) fn font_size(self) -> f32 {
        match self {
            ButtonSize::Normal | ButtonSize::Small => 13.0,
            ButtonSize::Tiny => 12.0,
        }
    }

    /// The corner radius.
    ///
    /// @return the radius.
    pub(super) fn radius(self) -> u8 {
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
    pub(super) fn content_width(&self, text_width: Option<f32>) -> f32 {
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
    pub(super) fn colors(&self, hovered: bool, pressed: bool) -> (Color32, Color32, Color32) {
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
