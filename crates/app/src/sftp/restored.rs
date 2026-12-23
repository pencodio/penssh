// Design screens: 2.1h (the banner of transfers that did not finish last time, with Resume all
// and Discard), and the Discard question in the shape of 2.7.

//! The banner of an SFTP window that opened with transfers left from an earlier run, and the
//! question that Discard asks first.
//!
//! Core takes the journals of the window's host and puts their rows in the queue, paused
//! (`snapshot.restored` counts the ones not resumed yet). The functions here only draw the
//! banner and the question and tell which button was pressed; the window sends the command.

use eframe::egui::{self, Key, Pos2, Rect, Vec2};

use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonKind, ButtonSize};
use crate::ui::theme::theme;

/// The height of the banner, as the other banners of the window.
pub const BANNER_HEIGHT: f32 = 44.0;

/// What the user pressed in the banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerButton {
    /// Resume all: the restored rows go on from where they stopped.
    ResumeAll,
    /// Discard: ask first, then remove the restored rows.
    Discard,
}

/// What the user answered in the Discard question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardAnswer {
    /// Remove the rows and their half-sent parts.
    Discard,
    /// Keep everything.
    Cancel,
}

/// Writes the bold sentence of the banner: "3 transfers to web-01 did not finish last time."
///
/// @param count the restored rows that are not resumed yet.
/// @param title the window's host: "web-01".
/// @return the sentence.
pub fn banner_title(count: usize, title: &str) -> String {
    if count == 1 {
        format!("1 transfer to {title} did not finish last time.")
    } else {
        format!(
            "{} transfers to {title} did not finish last time.",
            crate::sftp::pane::group_thousands(count)
        )
    }
}

/// Writes the rest of the banner's text.
///
/// @param count the restored rows that are not resumed yet.
/// @return the sentence.
pub fn banner_detail(count: usize) -> &'static str {
    if count == 1 {
        " It goes on from where it stopped."
    } else {
        " They go on from where they stopped."
    }
}

/// Writes the title of the Discard question: "Discard 3 unfinished transfers?"
///
/// @param count the restored rows that are not resumed yet.
/// @return the title.
pub fn discard_title(count: usize) -> String {
    if count == 1 {
        "Discard 1 unfinished transfer?".to_owned()
    } else {
        format!("Discard {count} unfinished transfers?")
    }
}

/// Writes the text of the Discard question.
///
/// @param count the restored rows that are not resumed yet.
/// @return the text.
pub fn discard_text(count: usize) -> &'static str {
    if count == 1 {
        "Its half-sent part is deleted. Finished files stay."
    } else {
        "Their half-sent parts are deleted. Finished files stay."
    }
}

/// Draws the banner (`.banner.note-info`): the info icon, the text, Discard and Resume all.
///
/// @param ui the window.
/// @param rect the banner.
/// @param count the restored rows that are not resumed yet.
/// @param title the window's host.
/// @return the button that was pressed, if any.
pub fn banner(ui: &mut egui::Ui, rect: Rect, count: usize, title: &str) -> Option<BannerButton> {
    let theme = theme();
    ui.painter().rect(
        rect,
        8.0,
        theme.subtle,
        egui::Stroke::new(1.0, theme.line),
        egui::StrokeKind::Inside,
    );
    let bold = banner_title(count, title);
    let rest = banner_detail(count);
    let resume = Button::primary("Resume all")
        .icon(Icon::Play)
        .icon_size(14.0)
        .size(ButtonSize::Small);
    let discard = Button::new("Discard").size(ButtonSize::Small);
    let buttons = resume.width(ui) + discard.width(ui) + 6.0 + 10.0;
    let mut pressed = None;
    pen::place(
        ui,
        Rect::from_min_max(
            rect.min + Vec2::new(12.0, 8.0),
            rect.max - Vec2::new(8.0, 8.0),
        ),
        pen::row(),
        "restored-banner",
        |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            pen::icon(ui, Icon::Info, 16.0, theme.ink2);
            let text_width = ui.available_width() - buttons;
            ui.allocate_ui(Vec2::new(text_width, 28.0), |ui| {
                ui.set_width(text_width);
                pen::spans(
                    ui,
                    &[
                        (&bold, theme.bold(13.0), theme.ink2),
                        (rest, theme.body(13.0), theme.ink2),
                    ],
                );
            });
            ui.with_layout(pen::row_from_right(), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if resume.show(ui).clicked() {
                    pressed = Some(BannerButton::ResumeAll);
                }
                if discard.show(ui).clicked() {
                    pressed = Some(BannerButton::Discard);
                }
            });
        },
    );
    pressed
}

/// Where the banner goes under the banners above it, or at the top of the window.
///
/// @param window the whole window.
/// @param top the bottom of what is above.
/// @return the banner's rect.
pub fn banner_rect(window: Rect, top: f32) -> Rect {
    Rect::from_min_size(
        Pos2::new(window.left() + 12.0, top + 12.0),
        Vec2::new(window.width() - 24.0, BANNER_HEIGHT),
    )
}

/// Draws the Discard question (the shape of screen 2.7). Cancel is the default: Enter and
/// Escape give it.
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param count the rows that Discard removes.
/// @return the answer once the user gives one, or None while the question stays open.
pub fn discard_dialog(ctx: &egui::Context, id: egui::Id, count: usize) -> Option<DiscardAnswer> {
    let theme = theme();
    let mut answer = None;
    let title = discard_title(count);
    let head = Head {
        badge: Badge::Icon(Icon::Trash, theme.error_dot, theme.error_box),
        title: &title,
        subtitle: &[],
    };
    let escape = dialog::show(
        ctx,
        id,
        420.0,
        &head,
        |ui| {
            pen::wrapped(ui, discard_text(count), theme.body(13.0), theme.ink);
        },
        |ui| {
            if Button::new("Discard")
                .kind(ButtonKind::DangerSolid)
                .show(ui)
                .clicked()
            {
                answer = Some(DiscardAnswer::Discard);
            }
            dialog::right_side(ui, |ui| {
                if Button::primary("Cancel").show(ui).clicked() {
                    answer = Some(DiscardAnswer::Cancel);
                }
            });
        },
    );
    if answer.is_none() && (escape || ctx.input(|input| input.key_pressed(Key::Enter))) {
        answer = Some(DiscardAnswer::Cancel);
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::{banner_detail, banner_title, discard_text, discard_title};

    #[test]
    fn the_banner_names_the_count_and_the_host() {
        assert_eq!(
            banner_title(3, "web-01"),
            "3 transfers to web-01 did not finish last time."
        );
        assert_eq!(
            banner_title(1, "web-01"),
            "1 transfer to web-01 did not finish last time."
        );
        assert_eq!(banner_detail(3), " They go on from where they stopped.");
        assert_eq!(banner_detail(1), " It goes on from where it stopped.");
    }

    #[test]
    fn the_discard_question_says_what_is_deleted() {
        assert_eq!(discard_title(3), "Discard 3 unfinished transfers?");
        assert_eq!(discard_title(1), "Discard 1 unfinished transfer?");
        assert_eq!(
            discard_text(3),
            "Their half-sent parts are deleted. Finished files stay."
        );
        assert_eq!(
            discard_text(1),
            "Its half-sent part is deleted. Finished files stay."
        );
    }
}
