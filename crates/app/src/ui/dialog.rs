// Every dialog: 1.2, 1.4, 2.2, 2.3, 2.3b, 2.4, 2.7, 2.8.

//! The dialog box over a dimmed window (`.scrim`, `.dialog`, `.dlg-head`, `.dlg-body`,
//! `.dlg-foot`).

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Frame, Id, Margin, Pos2, Rect, Sense, Ui, Vec2,
};

use crate::ui::icons::Icon;
use crate::ui::pen;
use crate::ui::theme::theme;

/// The badge left of a dialog title.
#[derive(Debug, Clone, Copy)]
pub enum Badge {
    None,
    /// A 20-point icon on a 36-point tinted square: icon colour and background.
    Icon(Icon, Color32, Color32),
    /// The PenSSH logo, 44 points (About).
    Logo,
}

/// The top of a dialog.
pub struct Head<'a> {
    pub badge: Badge,
    pub title: &'a str,
    /// Grey text under the title, in parts so a path can be in the mono font.
    pub subtitle: &'a [(&'a str, FontId, Color32)],
}

/// Draws a dialog in the middle of the window over a dim layer.
///
/// @param ctx the egui context of the window.
/// @param id a name for the dialog.
/// @param width the dialog width (460 unless the design says otherwise).
/// @param head the badge, title and subtitle.
/// @param body the fields and text, laid out top to bottom 12 points apart.
/// @param foot the buttons, laid out left to right 8 points apart.
/// @return true when Escape was pressed: the caller closes the dialog as Cancel would.
pub fn show(
    ctx: &egui::Context,
    id: Id,
    width: f32,
    head: &Head<'_>,
    body: impl FnOnce(&mut Ui),
    foot: impl FnOnce(&mut Ui),
) -> bool {
    let theme = theme();
    egui::Modal::new(id)
        .backdrop_color(theme.overlay)
        .frame(
            Frame::new()
                .fill(theme.surface)
                .corner_radius(theme.corner(theme.radius_dialog))
                .shadow(theme.dialog_shadow()),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 20,
                    bottom: 4,
                })
                .show(ui, |ui| {
                    ui.set_width(width - 40.0);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        match head.badge {
                            Badge::None => {}
                            Badge::Icon(icon, color, fill) => {
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                                ui.painter().rect_filled(rect, CornerRadius::same(9), fill);
                                icon.paint(
                                    ui,
                                    Rect::from_center_size(rect.center(), Vec2::splat(20.0)),
                                    color,
                                );
                            }
                            Badge::Logo => {
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                                egui::Image::new(crate::ui::icons::logo()).paint_at(ui, rect);
                            }
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            // The title's line box is 1.3 × 18 points high, as in the mockups.
                            let galley = ui.painter().layout(
                                head.title.to_owned(),
                                theme.bold(18.0),
                                theme.ink,
                                ui.available_width(),
                            );
                            let line_gap =
                                (23.4 - galley.rows.first().map_or(23.4, |row| row.height())) / 2.0;
                            let size = galley.size() + Vec2::new(0.0, line_gap * 2.0);
                            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                            ui.painter().galley(
                                Pos2::new(rect.left(), rect.top() + line_gap),
                                galley,
                                theme.ink,
                            );
                            if !head.subtitle.is_empty() {
                                pen::spans(ui, head.subtitle);
                            }
                        });
                    });
                });
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 12,
                    bottom: 4,
                })
                .show(ui, |ui| {
                    ui.set_width(width - 40.0);
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 12.0);
                    body(ui);
                });
            Frame::new()
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 16,
                    bottom: 20,
                })
                .show(ui, |ui| {
                    ui.set_width(width - 40.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        foot(ui);
                    });
                });
        });
    ctx.input(|input| input.key_pressed(egui::Key::Escape))
}

/// Puts the rest of a row at the right edge (the `flex:1` spacer of the dialog foot).
///
/// @param ui the foot row.
/// @param right the buttons at the right, drawn from right to left.
pub fn right_side(ui: &mut Ui, right: impl FnOnce(&mut Ui)) {
    ui.with_layout(pen::row_from_right(), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        right(ui);
    });
}
