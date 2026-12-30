// Every screen: colours, fonts and sizes from design/tokens.json.

//! The one place that holds colours, font sizes and shapes. No other file uses a colour literal;
//! widgets read [`theme()`]. Keep it in sync with `design/tokens.json`.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Shadow, Stroke, TextStyle, Visuals,
};

use crate::ui::fonts::BOLD;

/// Colours, sizes and shapes of the PenSSH look (style C: pendevo colours and font, Fluent's
/// compact spacing).
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub paper: Color32,
    pub surface: Color32,
    pub subtle: Color32,
    pub hover: Color32,
    pub chip: Color32,
    pub divider: Color32,
    pub line: Color32,
    pub control: Color32,
    pub ink: Color32,
    pub ink2: Color32,
    pub muted: Color32,
    pub disabled: Color32,
    pub hatch: Color32,
    pub primary: Color32,
    pub primary_dark: Color32,
    pub primary_tint: Color32,
    /// Selected rows of the file pane without the keyboard (screen 2.15).
    pub selection_inactive: Color32,
    /// Names of those rows.
    pub selection_inactive_ink: Color32,
    /// The cursor outline of the file pane without the keyboard.
    pub cursor_inactive: Color32,
    pub ok: Color32,
    pub ok_tint: Color32,
    pub warn: Color32,
    pub warn_box: Color32,
    pub warn_text: Color32,
    pub warn_border: Color32,
    pub error_dot: Color32,
    pub error_text: Color32,
    pub error_box: Color32,
    pub error_border: Color32,
    /// The tint of a failed transfer row.
    pub error_row: Color32,
    /// The pressed colour of a filled red button.
    pub danger_dark: Color32,
    pub overlay: Color32,
    pub menu_shadow: Color32,
    pub log_bg: Color32,
    pub log_text: Color32,
    /// Error lines in the Log tab.
    pub log_error: Color32,
    /// Search matches in the host list.
    pub mark: Color32,
    /// The selected part of a name in the Rename dialog.
    pub text_selection: Color32,
    /// The light blue inside the drop target.
    pub drop_tint: Color32,
    /// The card of the newer file in the file-exists dialog.
    pub newer_card: Color32,
    pub on_primary: Color32,

    pub radius_control: u8,
    pub radius_input: u8,
    pub radius_card: u8,
    pub radius_dialog: u8,
    pub radius_menu: u8,
    pub radius_menu_item: u8,
    pub radius_chip: u8,
    pub control_height: f32,
    pub small_control_height: f32,
    pub tiny_button_height: f32,
    pub row_height: f32,
    pub list_header_height: f32,
    pub queue_row_height: f32,
    pub menu_item_height: f32,
    /// The opacity of the icon and name of a row that was cut and waits for a paste.
    pub cut_row_opacity: f32,
    /// The most lines the path suggestion list shows before it scrolls (screen 2.14).
    pub suggestion_rows: usize,
    pub pane_footer: f32,
    /// The fade over the rows at an edge of a list that hides more.
    pub scroll_fade_height: f32,
    /// That fade on the Hosts page, whose rows are taller (screen 1.1p).
    pub page_fade_height: f32,
    /// The opacity of that fade at the edge.
    pub scroll_fade_strength: f32,
    /// A scroll bar without the pointer on it.
    pub scroll_bar_width: f32,
    pub scroll_bar_margin: f32,
    pub scroll_bar_opacity: f32,
    pub stroke_line: f32,
    pub stroke_control: f32,
    pub hatch_spacing: f32,
    /// Width of the stripes on the bar of a job whose end is not known (`bar_hatching.width`).
    pub bar_hatch_width: f32,
    /// The part of a counting bar the sliding segment covers (`busy_bar.segment`).
    pub busy_bar_segment: f32,
    /// Seconds the segment takes to cross the bar (`busy_bar.period_s`).
    pub busy_bar_period: f64,
}

/// The PenSSH look.
pub const PENSSH: Theme = Theme {
    paper: Color32::from_rgb(0xFC, 0xFB, 0xF8),
    surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    subtle: Color32::from_rgb(0xF5, 0xF4, 0xEF),
    hover: Color32::from_rgb(0xF7, 0xF6, 0xF1),
    chip: Color32::from_rgb(0xEF, 0xEE, 0xE8),
    divider: Color32::from_rgb(0xEF, 0xEE, 0xE8),
    line: Color32::from_rgb(0xE7, 0xE6, 0xE0),
    control: Color32::from_rgb(0xB5, 0xB5, 0xAF),
    ink: Color32::from_rgb(0x2B, 0x2B, 0x28),
    ink2: Color32::from_rgb(0x4E, 0x4E, 0x4A),
    muted: Color32::from_rgb(0x6B, 0x6B, 0x66),
    disabled: Color32::from_rgb(0xA3, 0xA3, 0x9D),
    hatch: Color32::from_rgb(0xD9, 0xD8, 0xD1),
    primary: Color32::from_rgb(0x2E, 0x54, 0xB8),
    primary_dark: Color32::from_rgb(0x1E, 0x3A, 0x7B),
    primary_tint: Color32::from_rgb(0xE8, 0xEE, 0xFB),
    selection_inactive: Color32::from_rgb(0xE8, 0xE7, 0xE1),
    selection_inactive_ink: Color32::from_rgb(0x4E, 0x4E, 0x4A),
    cursor_inactive: Color32::from_rgb(0xC9, 0xC8, 0xC1),
    ok: Color32::from_rgb(0x26, 0x7A, 0x4A),
    ok_tint: Color32::from_rgb(0xE6, 0xF1, 0xEA),
    warn: Color32::from_rgb(0xE3, 0xAE, 0x34),
    warn_box: Color32::from_rgb(0xFB, 0xF1, 0xD9),
    warn_text: Color32::from_rgb(0x7A, 0x52, 0x00),
    warn_border: Color32::from_rgb(0xEB, 0xD4, 0x9A),
    error_dot: Color32::from_rgb(0xC2, 0x37, 0x2B),
    error_text: Color32::from_rgb(0xA3, 0x30, 0x1F),
    error_box: Color32::from_rgb(0xFB, 0xEA, 0xE7),
    error_border: Color32::from_rgb(0xE9, 0xC4, 0xBE),
    error_row: Color32::from_rgb(0xFD, 0xF7, 0xF6),
    danger_dark: Color32::from_rgb(0x85, 0x27, 0x1A),
    overlay: Color32::from_rgba_premultiplied(14, 14, 13, 82),
    menu_shadow: Color32::from_rgba_premultiplied(7, 7, 6, 41),
    log_bg: Color32::from_rgb(0x2B, 0x2B, 0x28),
    log_text: Color32::from_rgb(0xE7, 0xE6, 0xE0),
    log_error: Color32::from_rgb(0xF0, 0xA1, 0x94),
    mark: Color32::from_rgb(0xFB, 0xF1, 0xD9),
    text_selection: Color32::from_rgb(0xC9, 0xD6, 0xF5),
    drop_tint: Color32::from_rgba_premultiplied(128, 131, 138, 140),
    newer_card: Color32::from_rgb(0xF7, 0xF9, 0xFE),
    on_primary: Color32::from_rgb(0xFF, 0xFF, 0xFF),

    radius_control: 7,
    radius_input: 6,
    radius_card: 10,
    radius_dialog: 12,
    radius_menu: 10,
    radius_menu_item: 7,
    radius_chip: 5,
    control_height: 32.0,
    small_control_height: 28.0,
    tiny_button_height: 24.0,
    row_height: 22.0,
    list_header_height: 30.0,
    queue_row_height: 30.0,
    menu_item_height: 30.0,
    cut_row_opacity: 0.5,
    suggestion_rows: 10,
    pane_footer: 28.0,
    scroll_fade_height: 16.0,
    page_fade_height: 32.0,
    scroll_fade_strength: 0.95,
    scroll_bar_width: 4.0,
    scroll_bar_margin: 4.0,
    scroll_bar_opacity: 0.35,
    stroke_line: 1.0,
    stroke_control: 1.5,
    hatch_spacing: 7.0,
    bar_hatch_width: 2.0,
    busy_bar_segment: 0.3,
    busy_bar_period: 1.6,
};

/// Returns the look in use.
///
/// @return the theme.
pub fn theme() -> &'static Theme {
    &PENSSH
}

impl Theme {
    /// Noto Sans Regular (design weights 400 and 500).
    ///
    /// @param size the size in points.
    /// @return the font.
    pub fn body(&self, size: f32) -> FontId {
        FontId::new(size, FontFamily::Proportional)
    }

    /// Noto Sans SemiBold (design weights 600 and 700).
    ///
    /// @param size the size in points.
    /// @return the font.
    pub fn bold(&self, size: f32) -> FontId {
        FontId::new(size, FontFamily::Name(BOLD.into()))
    }

    /// Noto Sans Mono (paths, host:port, the Log tab).
    ///
    /// @param size the size in points.
    /// @return the font.
    pub fn mono(&self, size: f32) -> FontId {
        FontId::new(size, FontFamily::Monospace)
    }

    /// The border of buttons.
    ///
    /// @return the stroke.
    pub fn control_stroke(&self) -> Stroke {
        Stroke::new(self.stroke_control, self.control)
    }

    /// The border of cards, panes and menus.
    ///
    /// @return the stroke.
    pub fn line_stroke(&self) -> Stroke {
        Stroke::new(self.stroke_line, self.line)
    }

    /// A corner radius.
    ///
    /// @param radius one of the `radius_*` values.
    /// @return the radius.
    pub fn corner(&self, radius: u8) -> CornerRadius {
        CornerRadius::same(radius)
    }

    /// The shadow under menus.
    ///
    /// @return the shadow.
    pub fn menu_shadow(&self) -> Shadow {
        Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: self.menu_shadow,
        }
    }

    /// The shadow under dialogs.
    ///
    /// @return the shadow.
    pub fn dialog_shadow(&self) -> Shadow {
        Shadow {
            offset: [0, 18],
            blur: 48,
            spread: 0,
            color: Color32::from_rgba_premultiplied(10, 10, 10, 61),
        }
    }

    /// Applies the look to egui's visuals and text styles. Called once per window context.
    ///
    /// @param context the egui context.
    pub fn apply(&self, context: &egui::Context) {
        let mut visuals = Visuals::light();
        visuals.panel_fill = self.paper;
        visuals.window_fill = self.surface;
        visuals.window_stroke = Stroke::NONE;
        visuals.window_corner_radius = self.corner(self.radius_dialog);
        visuals.window_shadow = self.dialog_shadow();
        visuals.popup_shadow = self.menu_shadow();
        visuals.menu_corner_radius = self.corner(self.radius_menu);
        visuals.extreme_bg_color = self.surface;
        visuals.text_edit_bg_color = Some(self.surface);
        visuals.faint_bg_color = self.subtle;
        visuals.code_bg_color = self.subtle;
        visuals.hyperlink_color = self.primary;
        visuals.warn_fg_color = self.warn_text;
        visuals.error_fg_color = self.error_text;
        visuals.selection.bg_fill = self.text_selection;
        visuals.selection.stroke = Stroke::new(1.0, self.ink);
        visuals.text_cursor.stroke = Stroke::new(1.0, self.ink);

        let control = self.corner(self.radius_control);
        for widget in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.bg_fill = self.surface;
            widget.weak_bg_fill = self.surface;
            widget.fg_stroke = Stroke::new(1.0, self.ink);
            widget.corner_radius = control;
            widget.expansion = 0.0;
        }
        visuals.widgets.noninteractive.bg_stroke = self.line_stroke();
        visuals.widgets.inactive.bg_stroke = self.control_stroke();
        visuals.widgets.hovered.weak_bg_fill = self.chip;
        visuals.widgets.hovered.bg_stroke = Stroke::new(self.stroke_control, self.ink2);
        visuals.widgets.active.weak_bg_fill = self.chip;
        visuals.widgets.active.bg_stroke = Stroke::new(self.stroke_control, self.primary);
        visuals.widgets.open.weak_bg_fill = self.chip;
        visuals.widgets.open.bg_stroke = Stroke::new(self.stroke_control, self.primary);
        // PenSSH has one light look; it does not follow the Windows dark mode.
        context.set_theme(egui::ThemePreference::Light);
        context.set_visuals(visuals);

        context.all_styles_mut(|style| {
            style.text_styles = [
                (TextStyle::Heading, self.bold(18.0)),
                (TextStyle::Button, self.body(13.0)),
                (TextStyle::Body, self.body(13.0)),
                (TextStyle::Small, self.body(12.0)),
                (TextStyle::Monospace, self.mono(12.0)),
            ]
            .into();
            style.spacing.interact_size.y = 24.0;
            style.spacing.button_padding = egui::vec2(9.0, 3.0);
            style.spacing.item_spacing = egui::vec2(6.0, 6.0);
            style.spacing.scroll.bar_width = 8.0;
            style.spacing.scroll.floating = true;
            style.spacing.scroll.floating_width = self.scroll_bar_width;
            style.spacing.scroll.bar_outer_margin = self.scroll_bar_margin;
            style.spacing.scroll.dormant_handle_opacity = self.scroll_bar_opacity;
            style.spacing.scroll.fade.size = self.scroll_fade_height;
            style.spacing.scroll.fade.strength = self.scroll_fade_strength;
            style.interaction.selectable_labels = false;
            style.url_in_tooltip = false;
        });
    }
}
