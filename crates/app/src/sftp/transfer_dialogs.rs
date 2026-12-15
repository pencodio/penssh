// Design screens: 2.2 (file exists), 2.2b (changed on the server), 2.10 (close with work left).

//! The dialogs of transfers and opened files in the SFTP window. Each one is a drawing function
//! that takes plain values (names, counts, sizes, times) and gives back the user's answer, so
//! the window can pass it on to core.

use eframe::egui::{self, Color32, FontId, Key, Vec2};
use penssh_core::time::{format_local_minutes, format_minutes};
use penssh_core::transfer::conflict::{ClashAnswer, FileExistsQuestion};
use penssh_core::transfer::edit::{EditAnswer, EditChangedQuestion};

use crate::sftp::pane::{format_size, group_thousands};
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, ButtonKind};
use crate::ui::theme::theme;

/// What the user answered in the file-exists dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileExistsAnswer {
    /// Go on with the chosen option (Continue, Enter).
    Continue,
    /// Cancel the whole row (Cancel upload / Cancel download, Escape).
    CancelRow,
}

/// The options of the file-exists dialog, top to bottom.
const CLASH_OPTIONS: [ClashAnswer; 4] = [
    ClashAnswer::Overwrite,
    ClashAnswer::OverwriteIfNewer,
    ClashAnswer::Skip,
    ClashAnswer::KeepBoth,
];

/// Writes a modified time for a card.
///
/// @param unix seconds since 1970 UTC, or None when the file has no time.
/// @param local_times true to show the local time zone.
/// @return "2026-11-24 18:17", or "" without a time.
fn time_text(unix: Option<i64>, local_times: bool) -> String {
    match unix {
        None => String::new(),
        Some(unix) if local_times => format_local_minutes(unix),
        Some(unix) => format_minutes(unix),
    }
}

/// Draws the file-exists dialog (screen 2.2) for an upload or a download. Continue is the
/// default (Enter); Escape cancels the whole row.
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param question the open question from core.
/// @param local_times true to show times in the local time zone.
/// @param choice the chosen option.
/// @param same the "Do the same for the other files" box; ignored when the question has no
///   other clash.
/// @return the answer once the user gives one, or None while the dialog stays open.
pub fn file_exists_dialog(
    ctx: &egui::Context,
    id: egui::Id,
    question: &FileExistsQuestion,
    local_times: bool,
    choice: &mut ClashAnswer,
    same: &mut bool,
) -> Option<FileExistsAnswer> {
    let theme = theme();
    let mut answer = None;
    let title = question.title();
    let subtitle = [
        ("in ", theme.body(13.0), theme.muted),
        (question.folder.as_str(), theme.mono(12.0), theme.muted),
    ];
    let head = Head {
        badge: Badge::Icon(Icon::File, theme.primary, theme.primary_tint),
        title: &title,
        subtitle: &subtitle,
    };
    let existing_size = format_size(question.existing_size);
    let existing_modified = time_text(question.existing_modified, local_times);
    let incoming_size = format_size(question.incoming_size);
    let incoming_modified = time_text(question.incoming_modified, local_times);
    let keep_both = question.keep_both_note();
    let others = question.others_text();
    let escape = dialog::show(
        ctx,
        id,
        460.0,
        &head,
        |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let width = (ui.available_width() - 10.0) / 2.0;
                file_card(
                    ui,
                    width,
                    question.existing_label(),
                    &existing_size,
                    &existing_modified,
                    false,
                );
                file_card(
                    ui,
                    width,
                    question.incoming_label(),
                    &incoming_size,
                    &incoming_modified,
                    question.incoming_newer,
                );
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let options: [&[(&str, FontId, Color32)]; 4] = [
                    &[("Overwrite", theme.body(13.0), theme.ink)],
                    &[("Overwrite if newer", theme.body(13.0), theme.ink)],
                    &[("Skip", theme.body(13.0), theme.ink)],
                    &[
                        ("Keep both ", theme.body(13.0), theme.ink),
                        (keep_both.as_str(), theme.body(13.0), theme.muted),
                    ],
                ];
                for (option, label) in CLASH_OPTIONS.iter().zip(options.iter()) {
                    if pen::radio(ui, *choice == *option, label).clicked() {
                        *choice = *option;
                    }
                }
            });
            if let Some(text) = &others {
                pen::checkbox(ui, same, &[(text.as_str(), theme.body(13.0), theme.ink)]);
            }
        },
        |ui| {
            if Button::new(question.cancel_label()).show(ui).clicked() {
                answer = Some(FileExistsAnswer::CancelRow);
            }
            dialog::right_side(ui, |ui| {
                if Button::primary("Continue").show(ui).clicked() {
                    answer = Some(FileExistsAnswer::Continue);
                }
            });
        },
    );
    if answer.is_none() {
        if escape {
            answer = Some(FileExistsAnswer::CancelRow);
        } else if ctx.input(|input| input.key_pressed(Key::Enter)) {
            answer = Some(FileExistsAnswer::Continue);
        }
    }
    answer
}

/// Draws a card of one side of the file-exists and changed-on-the-server dialogs.
///
/// @param ui the row.
/// @param width the card width.
/// @param label "On the server".
/// @param size "5.0 MB".
/// @param modified "2026-11-20 09:02"; empty draws no third line.
/// @param newer true for the newer file: a blue border.
fn file_card(ui: &mut egui::Ui, width: f32, label: &str, size: &str, modified: &str, newer: bool) {
    let theme = theme();
    let (fill, stroke) = if newer {
        (theme.newer_card, egui::Stroke::new(1.5, theme.primary))
    } else {
        (theme.surface, egui::Stroke::new(1.0, theme.line))
    };
    ui.allocate_ui_with_layout(
        Vec2::new(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            egui::Frame::new()
                .fill(fill)
                .stroke(stroke)
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(width - 24.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    pen::text(ui, label, theme.body(12.0), theme.muted);
                    pen::text(ui, size, theme.bold(13.0), theme.ink);
                    if !modified.is_empty() {
                        pen::text(ui, modified, theme.body(12.0), theme.muted);
                    }
                });
        },
    );
}

/// The size and modified time of one side of a file, as text.
#[derive(Debug, Clone, Default)]
pub struct FileFacts {
    /// "3.6 KB".
    pub size: String,
    /// "2026-12-09 12:46".
    pub modified: String,
}

/// The file the "changed on the server" dialog asks about.
#[derive(Debug, Clone, Default)]
pub struct EditChangedInfo {
    pub name: String,
    /// The remote folder of the file.
    pub folder: String,
    /// The file on the server now, or None when it is gone.
    pub server: Option<FileFacts>,
    /// The saved copy that would be uploaded.
    pub copy: FileFacts,
    /// The free name Keep both would upload as.
    pub renamed: String,
}

impl EditChangedInfo {
    /// The dialog's texts for a question from core.
    ///
    /// @param question the open question.
    /// @param local_times true to show times in the local time zone.
    /// @return the texts.
    pub fn from_question(question: &EditChangedQuestion, local_times: bool) -> EditChangedInfo {
        EditChangedInfo {
            name: question.name.clone(),
            folder: question.folder.clone(),
            server: question.server.map(|server| FileFacts {
                size: format_size(server.size),
                modified: time_text(server.modified, local_times),
            }),
            copy: FileFacts {
                size: format_size(question.copy_size),
                modified: time_text(question.copy_modified, local_times),
            },
            renamed: question.free_name.clone(),
        }
    }
}

/// What the user chose for a save of an opened file that changed on the server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EditChoice {
    /// Replace the server's file with the edited copy.
    Overwrite,
    /// Upload the copy under a free name.
    #[default]
    KeepBoth,
    /// Leave this save out.
    DontUpload,
}

impl EditChoice {
    /// The answer core takes.
    ///
    /// @return the answer.
    pub fn answer(self) -> EditAnswer {
        match self {
            EditChoice::Overwrite => EditAnswer::Overwrite,
            EditChoice::KeepBoth => EditAnswer::KeepBoth,
            EditChoice::DontUpload => EditAnswer::DontUpload,
        }
    }
}

/// Draws the "changed on the server" dialog (screen 2.2b). Keep both is the default (Enter);
/// Escape is Don't upload this save.
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param info the file it asks about.
/// @param choice the chosen option; starts as `EditChoice::KeepBoth`.
/// @return the answer once the user gives one, or None while the dialog stays open.
pub fn edit_changed_dialog(
    ctx: &egui::Context,
    id: egui::Id,
    info: &EditChangedInfo,
    choice: &mut EditChoice,
) -> Option<EditChoice> {
    let theme = theme();
    let mut answer = None;
    let mut current = *choice;
    let mut confirmed = false;
    let title = format!("{} changed on the server", info.name);
    let subtitle = [
        ("in ", theme.body(13.0), theme.muted),
        (info.folder.as_str(), theme.mono(12.0), theme.muted),
    ];
    let head = Head {
        badge: Badge::Icon(Icon::Warn, theme.warn_text, theme.warn_box),
        title: &title,
        subtitle: &subtitle,
    };
    let sentence = if info.server.is_some() {
        "Someone changed this file on the server after you opened it. Uploading your copy would \
         replace their change."
    } else {
        "This file was deleted on the server after you opened it. Uploading your copy would \
         create it again."
    };
    let escape = dialog::show(
        ctx,
        id,
        460.0,
        &head,
        |ui| {
            pen::wrapped(ui, sentence, theme.body(13.0), theme.ink);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let width = (ui.available_width() - 10.0) / 2.0;
                match &info.server {
                    Some(server) => {
                        file_card(
                            ui,
                            width,
                            "On the server now",
                            &server.size,
                            &server.modified,
                            false,
                        );
                    }
                    None => file_card(
                        ui,
                        width,
                        "On the server now",
                        "Deleted on the server",
                        "",
                        false,
                    ),
                }
                file_card(
                    ui,
                    width,
                    "Your edited copy",
                    &info.copy.size,
                    &info.copy.modified,
                    true,
                );
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let keep_both = format!("(upload as {})", info.renamed);
                let overwrite = [("Overwrite the server's file", theme.body(13.0), theme.ink)];
                let keep = [
                    ("Keep both ", theme.body(13.0), theme.ink),
                    (keep_both.as_str(), theme.body(13.0), theme.muted),
                ];
                let skip = [("Don't upload this save", theme.body(13.0), theme.ink)];
                if pen::radio(ui, current == EditChoice::Overwrite, &overwrite).clicked() {
                    current = EditChoice::Overwrite;
                }
                if pen::radio(ui, current == EditChoice::KeepBoth, &keep).clicked() {
                    current = EditChoice::KeepBoth;
                }
                if pen::radio(ui, current == EditChoice::DontUpload, &skip).clicked() {
                    current = EditChoice::DontUpload;
                }
            });
        },
        |ui| {
            dialog::right_side(ui, |ui| {
                if Button::primary("Continue").show(ui).clicked() {
                    confirmed = true;
                }
            });
        },
    );
    *choice = current;
    if confirmed || ctx.input(|input| input.key_pressed(Key::Enter)) {
        answer = Some(current);
    }
    if escape {
        answer = Some(EditChoice::DontUpload);
    }
    answer
}

/// The work an SFTP window still has, as the close dialog shows it.
#[derive(Debug, Clone, Default)]
pub struct CloseBusyInfo {
    /// The profile or host name: "web-01".
    pub title: String,
    /// Transfers that are running.
    pub running: usize,
    /// Transfers that are checking, waiting, asking or paused.
    pub waiting: usize,
    /// Compress and extract jobs that are not Done or Failed.
    pub archives: usize,
    /// The names of the files open for editing.
    pub editing: Vec<String>,
}

/// What the user chose when closing a window with work left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAnswer {
    /// Stop the work and close the window.
    Close,
    /// Keep the window open.
    Cancel,
}

/// Draws the dialog for closing an SFTP window with work left (screen 2.10). Cancel is the
/// default: Enter and Escape give it.
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param info the work left.
/// @return the answer once the user gives one, or None while the dialog stays open.
pub fn close_busy_dialog(
    ctx: &egui::Context,
    id: egui::Id,
    info: &CloseBusyInfo,
) -> Option<CloseAnswer> {
    let theme = theme();
    let mut answer = None;
    let title = format!("Close {}?", info.title);
    let head = Head {
        badge: Badge::Icon(Icon::Warn, theme.error_dot, theme.error_box),
        title: &title,
        subtitle: &[],
    };
    let transfers = transfers_text(info.running, info.waiting, &info.title);
    let archives = archives_text(info.archives);
    let editing = editing_text(&info.editing);
    let escape = dialog::show(
        ctx,
        id,
        440.0,
        &head,
        |ui| {
            if let Some(text) = &transfers {
                pen::wrapped(ui, text, theme.body(13.0), theme.ink);
            }
            if let Some(text) = &archives {
                pen::wrapped(ui, text, theme.body(13.0), theme.ink);
            }
            if let Some(text) = &editing {
                pen::note(
                    ui,
                    Some((Icon::Eye, theme.warn_text)),
                    theme.warn_box,
                    None,
                    |ui| {
                        pen::wrapped(ui, text, theme.body(13.0), theme.warn_text);
                    },
                );
            }
        },
        |ui| {
            if Button::new("Close window")
                .kind(ButtonKind::DangerSolid)
                .show(ui)
                .clicked()
            {
                answer = Some(CloseAnswer::Close);
            }
            dialog::right_side(ui, |ui| {
                if Button::primary("Cancel").show(ui).clicked() {
                    answer = Some(CloseAnswer::Cancel);
                }
            });
        },
    );
    if answer.is_none() && (escape || ctx.input(|input| input.key_pressed(Key::Enter))) {
        answer = Some(CloseAnswer::Cancel);
    }
    answer
}

/// Writes "1 transfer" or "12 transfers".
///
/// @param count the count.
/// @return the text.
fn transfers_word(count: usize) -> String {
    if count == 1 {
        "1 transfer".to_owned()
    } else {
        format!("{} transfers", group_thousands(count))
    }
}

/// Picks "is" or "are" for a count.
///
/// @param count the count.
/// @return "is" for 1, else "are".
fn verb(count: usize) -> &'static str {
    if count == 1 { "is" } else { "are" }
}

/// Writes the sentence about transfers of the close dialog; a part with 0 is left out. Closing
/// pauses the transfers: the next time the host's window opens they can go on.
///
/// @param running transfers that are running.
/// @param waiting transfers that are waiting (checking, asking and paused ones too).
/// @param title the host's name, as the window shows it.
/// @return the paragraph, or None when no transfer is left.
pub fn transfers_text(running: usize, waiting: usize, title: &str) -> Option<String> {
    let status = match (running, waiting) {
        (0, 0) => return None,
        (running, 0) => format!("{} {} running.", transfers_word(running), verb(running)),
        (0, waiting) => format!("{} {} waiting.", transfers_word(waiting), verb(waiting)),
        (running, waiting) => format!(
            "{} {} running and {} {} waiting.",
            transfers_word(running),
            verb(running),
            group_thousands(waiting),
            verb(waiting)
        ),
    };
    let (them, they) = if running + waiting == 1 {
        ("it", "it")
    } else {
        ("them", "they")
    };
    Some(format!(
        "{status} Closing pauses {them}: the next time you open {title} you can resume {them} where {they} stopped."
    ))
}

/// Writes the sentence about compress, extract, copy, move and delete jobs in the close dialog (screen 2.10):
/// closing the window stops them.
///
/// @param count the jobs that are not finished.
/// @return the paragraph, or None when no job is left.
pub fn archives_text(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("Closing stops 1 compress, extract, copy, move or delete job.".to_owned()),
        _ => Some(format!(
            "Closing stops {} compress, extract, copy, move or delete jobs.",
            group_thousands(count)
        )),
    }
}

/// Writes the warning about files open for editing in the close dialog.
///
/// @param names the names of the files.
/// @return the note, or None when no file is open.
pub fn editing_text(names: &[String]) -> Option<String> {
    let tail = "Saves after the window closes are not uploaded.";
    match names {
        [] => None,
        [name] => Some(format!("{name} is open for editing. {tail}")),
        _ => Some(format!(
            "{} files are open for editing. {tail}",
            group_thousands(names.len())
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{archives_text, editing_text, transfers_text};

    const THEM: &str = " Closing pauses them: the next time you open web-01 you can resume them where they stopped.";
    const IT: &str =
        " Closing pauses it: the next time you open web-01 you can resume it where it stopped.";

    #[test]
    fn transfers_text_leaves_out_a_part_with_zero() {
        assert_eq!(transfers_text(0, 0, "web-01"), None);
        assert_eq!(
            transfers_text(2, 1, "web-01").as_deref(),
            Some(format!("2 transfers are running and 1 is waiting.{THEM}").as_str())
        );
        assert_eq!(
            transfers_text(1, 3, "web-01").as_deref(),
            Some(format!("1 transfer is running and 3 are waiting.{THEM}").as_str())
        );
        assert_eq!(
            transfers_text(4, 0, "web-01").as_deref(),
            Some(format!("4 transfers are running.{THEM}").as_str())
        );
        assert_eq!(
            transfers_text(0, 2, "web-01").as_deref(),
            Some(format!("2 transfers are waiting.{THEM}").as_str())
        );
    }

    #[test]
    fn transfers_text_uses_the_singular_for_one_transfer() {
        assert_eq!(
            transfers_text(1, 0, "web-01").as_deref(),
            Some(format!("1 transfer is running.{IT}").as_str())
        );
        assert_eq!(
            transfers_text(0, 1, "web-01").as_deref(),
            Some(format!("1 transfer is waiting.{IT}").as_str())
        );
    }

    #[test]
    fn transfers_text_no_longer_says_files_are_removed() {
        let text = transfers_text(2, 1, "web-01").unwrap_or_default();
        assert!(!text.contains("removed"), "{text}");
        assert!(!text.contains("stops"), "{text}");
    }

    #[test]
    fn archives_text_counts_the_jobs_and_leaves_out_zero() {
        assert_eq!(archives_text(0), None);
        assert_eq!(
            archives_text(1).as_deref(),
            Some("Closing stops 1 compress, extract, copy, move or delete job.")
        );
        assert_eq!(
            archives_text(2).as_deref(),
            Some("Closing stops 2 compress, extract, copy, move or delete jobs.")
        );
    }

    #[test]
    fn editing_text_names_one_file_and_counts_more() {
        assert_eq!(editing_text(&[]), None);
        assert_eq!(
            editing_text(&["config.php".to_owned()]).as_deref(),
            Some("config.php is open for editing. Saves after the window closes are not uploaded.")
        );
        assert_eq!(
            editing_text(&["a.txt".to_owned(), "b.txt".to_owned()]).as_deref(),
            Some("2 files are open for editing. Saves after the window closes are not uploaded.")
        );
    }
}
