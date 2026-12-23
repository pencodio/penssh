// Design screens: 1.5 (quit with work left), 1.5b (quit with SFTP windows open), 1.5c and 1.5d
// (the same two before the restart of an update).

//! The dialogs shown when PenSSH quits, or restarts for an update, while SFTP windows are open:
//! 1.5 and 1.5c when they still have transfers or files open for editing, 1.5b and 1.5d when they
//! have nothing left to do. They are drawing
//! functions over plain values: the SFTP windows' names and counts go in, the user's answer comes
//! out.

use eframe::egui::{self, Key};

use crate::sftp::pane::group_thousands;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonKind};
use crate::ui::theme::theme;

/// What one SFTP window still has to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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

/// The SFTP windows that closing PenSSH would close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenWork {
    /// The windows with work left.
    Busy(Vec<BusyWindow>),
    /// The titles of all windows: none has anything left to do.
    Idle(Vec<String>),
}

/// Restart now of the Updates dialog, between the dialog and the app.
#[derive(Debug, Default)]
pub struct RestartRequest {
    /// Restart now was clicked: the app installs, or asks `question` first.
    pub clicked: bool,
    /// What to ask before the restart (screens 1.5c and 1.5d); Cancel sets it to None.
    pub question: Option<OpenWork>,
    /// The question was answered with Restart.
    pub confirmed: bool,
}

/// What the user chose when quitting with work left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitAnswer {
    /// Stop the work and quit.
    Quit,
    /// Keep PenSSH open.
    Cancel,
}

/// The sentence about transfers in the hint under the list of windows: quitting pauses them.
pub const TRANSFERS_HINT: &str =
    "Quitting pauses transfers, which can be resumed the next time you open the host.";

const RESTART_TRANSFERS_HINT: &str =
    "Restarting pauses transfers, which can be resumed the next time you open the host.";

/// The sentence about compress, extract, copy, move and delete jobs in the hint: they cannot be paused.
pub const ARCHIVES_HINT: &str = "Compress, extract, copy, move and delete jobs stop.";

struct Question {
    title: &'static str,
    confirm: &'static str,
}

const QUIT: Question = Question {
    title: "Quit PenSSH?",
    confirm: "Quit",
};

const RESTART: Question = Question {
    title: "Restart PenSSH to update?",
    confirm: "Restart",
};

const BUSY_INTRO: &str = "Work in these SFTP windows has not finished:";
const OPEN_INTRO: &str = "These SFTP windows are open:";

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
    let lines: Vec<String> = windows.iter().filter_map(busy_line).collect();
    let hint = quit_hint(windows);
    quit_dialog(ctx, id, &QUIT, BUSY_INTRO, &lines, hint.as_deref())
}

/// Screen 1.5c; [`QuitAnswer::Quit`] means Restart.
pub fn restart_busy_dialog(
    ctx: &egui::Context,
    id: egui::Id,
    windows: &[BusyWindow],
) -> Option<QuitAnswer> {
    let lines: Vec<String> = windows.iter().filter_map(busy_line).collect();
    let hint = hint_with(RESTART_TRANSFERS_HINT, windows);
    quit_dialog(ctx, id, &RESTART, BUSY_INTRO, &lines, hint.as_deref())
}

/// Draws the "Quit PenSSH?" dialog for SFTP windows that are open with nothing left to do
/// (screen 1.5b). Cancel is the default: Enter and Escape give it.
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param titles the open SFTP windows' titles, one line each.
/// @return the answer once the user gives one, or None while the dialog stays open.
pub fn quit_open_dialog(
    ctx: &egui::Context,
    id: egui::Id,
    titles: &[String],
) -> Option<QuitAnswer> {
    let hint = Some("Quitting closes them.");
    quit_dialog(ctx, id, &QUIT, OPEN_INTRO, titles, hint)
}

/// Screen 1.5d; [`QuitAnswer::Quit`] means Restart.
pub fn restart_open_dialog(
    ctx: &egui::Context,
    id: egui::Id,
    titles: &[String],
) -> Option<QuitAnswer> {
    let hint = Some("Restarting closes them.");
    quit_dialog(ctx, id, &RESTART, OPEN_INTRO, titles, hint)
}

/// Draws a "Quit PenSSH?" or "Restart PenSSH to update?" dialog: an intro, the windows' lines,
/// an optional hint, the button that goes on and Cancel.
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param intro the sentence above the lines.
/// @param lines one line per window.
/// @param hint the small text under the lines, if any.
/// @return the answer once the user gives one, or None while the dialog stays open.
fn quit_dialog(
    ctx: &egui::Context,
    id: egui::Id,
    question: &Question,
    intro: &str,
    lines: &[String],
    hint: Option<&str>,
) -> Option<QuitAnswer> {
    let theme = theme();
    let mut answer = None;
    let head = Head {
        badge: Badge::Icon(Icon::Warn, theme.error_dot, theme.error_box),
        title: question.title,
        subtitle: &[],
    };
    let escape = dialog::show(
        ctx,
        id,
        440.0,
        &head,
        |ui| {
            pen::wrapped(ui, intro, theme.body(13.0), theme.ink);
            pen::code_box(ui, &lines.join("\n"));
            if let Some(text) = hint {
                pen::wrapped(ui, text, theme.body(12.0), theme.muted);
            }
        },
        |ui| {
            if Button::new(question.confirm)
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

/// Writes the hint under the list: one sentence for transfers when any window has some, one for
/// compress and extract jobs when any window has some.
///
/// @param windows the SFTP windows with work left.
/// @return the hint, or None when no window has transfers or archive jobs (only files open for
/// editing).
pub fn quit_hint(windows: &[BusyWindow]) -> Option<String> {
    hint_with(TRANSFERS_HINT, windows)
}

fn hint_with(transfers_hint: &'static str, windows: &[BusyWindow]) -> Option<String> {
    let mut sentences = Vec::new();
    if windows.iter().any(|window| window.transfers > 0) {
        sentences.push(transfers_hint);
    }
    if windows.iter().any(|window| window.archives > 0) {
        sentences.push(ARCHIVES_HINT);
    }
    if sentences.is_empty() {
        return None;
    }
    Some(sentences.join(" "))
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
    use super::{ARCHIVES_HINT, BusyWindow, TRANSFERS_HINT, busy_line, quit_hint};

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
    fn the_hint_has_a_sentence_for_each_kind_of_work_left() {
        let mut with_archives = window(0, 0);
        with_archives.archives = 1;
        assert_eq!(
            TRANSFERS_HINT,
            "Quitting pauses transfers, which can be resumed the next time you open the host."
        );
        assert_eq!(
            ARCHIVES_HINT,
            "Compress, extract, copy, move and delete jobs stop."
        );
        // Transfers in one window, archive jobs in another: both sentences.
        assert_eq!(
            quit_hint(&[window(3, 1), with_archives.clone()]).as_deref(),
            Some(
                "Quitting pauses transfers, which can be resumed the next time you open the host. Compress, extract, copy, move and delete jobs stop."
            )
        );
        assert_eq!(quit_hint(&[window(1, 0)]).as_deref(), Some(TRANSFERS_HINT));
        // Only archive jobs: only that sentence.
        assert_eq!(quit_hint(&[with_archives]).as_deref(), Some(ARCHIVES_HINT));
        // Only files open for editing: no hint.
        assert_eq!(quit_hint(&[window(0, 2)]), None);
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
