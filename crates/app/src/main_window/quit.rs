// Design screens: 1.5 (quit with work left).

//! The dialog shown when PenSSH quits while SFTP windows still have transfers or files open for
//! editing. It is a drawing function over plain values: the SFTP windows' names and counts go in,
//! the user's answer comes out.

use eframe::egui::{self, Key};

use crate::sftp::pane::group_thousands;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonKind};
use crate::ui::theme::theme;

/// What one SFTP window still has to do.
#[derive(Debug, Clone, Default)]
pub struct BusyWindow {
    /// The profile or host name: "web-01".
    pub title: String,
    /// Transfers that have not finished (running, waiting, checking, asking or paused).
    pub transfers: usize,
    /// Compress and extract jobs that have not finished.
    pub archives: usize,
    /// Files open for editing.
    pub editing: usize,
}

/// What the user chose when quitting with work left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitAnswer {
    /// Stop the work and quit.
    Quit,
    /// Keep PenSSH open.
    Cancel,
}

/// The hint under the list of windows: quitting pauses the transfers, it does not end them.
pub const QUIT_HINT: &str =
    "Quitting pauses them. They can be resumed where they stopped the next time you open the host.";

/// Draws the "Quit PenSSH?" dialog (screen 1.5). Cancel is the default: Enter and Escape give it.
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param windows the SFTP windows with work left, one line each.
/// @return the answer once the user gives one, or None while the dialog stays open.
pub fn quit_busy_dialog(
    ctx: &egui::Context,
    id: egui::Id,
    windows: &[BusyWindow],
) -> Option<QuitAnswer> {
    let theme = theme();
    let mut answer = None;
    let head = Head {
        badge: Badge::Icon(Icon::Warn, theme.error_dot, theme.error_box),
        title: "Quit PenSSH?",
        subtitle: &[],
    };
    let lines: Vec<String> = windows.iter().filter_map(busy_line).collect();
    let escape = dialog::show(
        ctx,
        id,
        440.0,
        &head,
        |ui| {
            pen::wrapped(
                ui,
                "Transfers in these SFTP windows have not finished:",
                theme.body(13.0),
                theme.ink,
            );
            pen::code_box(ui, &lines.join("\n"));
            pen::wrapped(ui, QUIT_HINT, theme.body(12.0), theme.muted);
        },
        |ui| {
            if Button::new("Quit")
                .kind(ButtonKind::DangerSolid)
                .show(ui)
                .clicked()
            {
                answer = Some(QuitAnswer::Quit);
            }
            dialog::right_side(ui, |ui| {
                if Button::primary("Cancel").show(ui).clicked() {
                    answer = Some(QuitAnswer::Cancel);
                }
            });
        },
    );
    if answer.is_none() && (escape || ctx.input(|input| input.key_pressed(Key::Enter))) {
        answer = Some(QuitAnswer::Cancel);
    }
    answer
}

/// Writes the line of one window: "web-01: 3 transfers, 2 archive jobs, 1 file open for
/// editing". A part with 0 is left out.
///
/// @param window the window and what it has left.
/// @return the line, or None when the window has nothing left.
pub fn busy_line(window: &BusyWindow) -> Option<String> {
    let mut parts = Vec::new();
    match window.transfers {
        0 => {}
        1 => parts.push("1 transfer".to_owned()),
        count => parts.push(format!("{} transfers", group_thousands(count))),
    }
    match window.archives {
        0 => {}
        1 => parts.push("1 archive job".to_owned()),
        count => parts.push(format!("{} archive jobs", group_thousands(count))),
    }
    match window.editing {
        0 => {}
        1 => parts.push("1 file open for editing".to_owned()),
        count => parts.push(format!("{} files open for editing", group_thousands(count))),
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("{}: {}", window.title, parts.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::{BusyWindow, QUIT_HINT, busy_line};

    /// A window with work left.
    ///
    /// @param transfers the unfinished transfers.
    /// @param editing the files open for editing.
    /// @return the window.
    fn window(transfers: usize, editing: usize) -> BusyWindow {
        BusyWindow {
            title: "web-01".to_owned(),
            transfers,
            archives: 0,
            editing,
        }
    }

    #[test]
    fn the_hint_says_quitting_pauses_the_transfers() {
        assert_eq!(
            QUIT_HINT,
            "Quitting pauses them. They can be resumed where they stopped the next time you open the host."
        );
        assert!(!QUIT_HINT.contains("removed"));
    }

    #[test]
    fn the_line_leaves_out_a_part_with_zero() {
        assert_eq!(
            busy_line(&window(3, 1)).as_deref(),
            Some("web-01: 3 transfers, 1 file open for editing")
        );
        assert_eq!(
            busy_line(&window(1, 0)).as_deref(),
            Some("web-01: 1 transfer")
        );
        assert_eq!(
            busy_line(&window(0, 2)).as_deref(),
            Some("web-01: 2 files open for editing")
        );
        assert_eq!(busy_line(&window(0, 0)), None);
    }

    #[test]
    fn archive_jobs_are_a_part_of_the_line_and_alone_they_still_ask() {
        let mut busy = window(3, 1);
        busy.archives = 2;
        assert_eq!(
            busy_line(&busy).as_deref(),
            Some("web-01: 3 transfers, 2 archive jobs, 1 file open for editing")
        );
        let mut only = window(0, 0);
        only.archives = 1;
        assert_eq!(busy_line(&only).as_deref(), Some("web-01: 1 archive job"));
    }
}
