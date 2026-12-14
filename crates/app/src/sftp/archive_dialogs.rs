// Design screens: 2.17, 2.17b, 2.18 (the Compress and Extract to… dialogs).

//! The two dialogs of milestone 12: Compress (a name and a format for the new archive) and
//! Extract to… (the folder the archives are unpacked into). Both are drawing functions over a
//! plain state; the window turns their answer into `SftpCommand::Compress` and `Extract`.
//!
//! The checks that need no server (names, endings, tools) come from core
//! (`penssh_core::archive`); only the typed folder is read like the address bar, by the pane.

use eframe::egui::{self, Key};
use penssh_core::archive::names::{
    Selection, archive_name_problem, default_archive_name, free_archive_name, line_break_problem,
    stem,
};
use penssh_core::archive::{ArchiveKind, ArchiveTools};
use penssh_core::sftp::{Folder, Side};

use crate::sftp::pane::{Pane, group_thousands};
use crate::sftp::pane_view;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::pen::{self, Button, InputStyle, Segment};
use crate::ui::theme::theme;

/// The formats of the Compress dialog, in the order of its segmented control.
const FORMATS: [ArchiveKind; 2] = [ArchiveKind::Zip, ArchiveKind::TarGz];

/// The hint under the Into folder field.
const EXTRACT_HINT: &str = "The folder is made when it does not exist. Files that already exist there are kept, never replaced.";

/// The sentence added to [`EXTRACT_HINT`] when several archives are extracted.
const EXTRACT_MANY_HINT: &str = "Each archive goes into a folder named after it.";

/// What the user did in an archive dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The dialog stays open.
    Open,
    /// Cancel or Escape.
    Cancelled,
    /// Compress or Extract (the button or Enter) with a name or folder that passed its checks.
    Confirmed,
}

/// The archive dialog that is open.
#[derive(Debug, Clone)]
pub enum ArchiveDialog {
    /// Screens 2.17 and 2.17b.
    Compress(CompressDialog),
    /// Screen 2.18.
    Extract(ExtractDialog),
}

/// The Compress dialog: what is packed, where, and the name and format typed so far.
#[derive(Debug, Clone)]
pub struct CompressDialog {
    /// The pane the entries are in.
    pub side: Side,
    /// The pane's folder when the dialog opened; the archive is made there.
    pub folder: Folder,
    /// The selected names.
    pub names: Vec<String>,
    /// "Compress 3 files".
    title: String,
    /// The pane's folder as the path box shows it.
    path: String,
    /// The chosen format.
    format: ArchiveKind,
    /// The archive name as typed.
    text: String,
    /// Characters selected when the dialog opens: the name without its ending.
    stem: usize,
    /// The dialog just opened: select the stem and give the box the keyboard.
    fresh: bool,
    /// A format was just chosen: give the name box the keyboard back.
    refocus: bool,
    /// The remote problem with the selected names, if any.
    line_break: Option<String>,
}

impl CompressDialog {
    /// Opens the dialog for the selection of a pane: the default name made free against the
    /// listing, and the default format of the side (.zip here, .tar.gz on the server, or the
    /// other one when the server cannot make it).
    ///
    /// @param side the pane.
    /// @param pane the pane's state; its selection is compressed.
    /// @param described the selection in words for several entries: "3 files".
    /// @param tools what the server has.
    /// @return the dialog, or None when nothing is selected.
    pub fn open(
        side: Side,
        pane: &Pane,
        described: &str,
        tools: ArchiveTools,
    ) -> Option<CompressDialog> {
        let entries = pane.selected_entries();
        let first = entries.first()?;
        let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
        let (title, selection) = if let [only] = entries.as_slice() {
            let selection = if only.opens_as_folder() {
                Selection::OneFolder(&only.name)
            } else {
                Selection::OneFile(&only.name)
            };
            (format!("Compress {}", first.name), selection)
        } else {
            (format!("Compress {described}"), Selection::Several)
        };
        let wanted = if side.is_local() {
            ArchiveKind::Zip
        } else {
            ArchiveKind::TarGz
        };
        let format = if tools.format_off(side, wanted) {
            FORMATS
                .into_iter()
                .find(|kind| !tools.format_off(side, *kind))
                .unwrap_or(wanted)
        } else {
            wanted
        };
        let folder_name = pane.path.last().map(String::as_str);
        let default = default_archive_name(selection, folder_name, format);
        let text = free_archive_name(&default, &|name| pane.has_name_ignoring_case(name));
        let stem_length = stem(&text).chars().count();
        let line_break = if side.is_local() {
            None
        } else {
            line_break_problem(&names)
        };
        Some(CompressDialog {
            side,
            folder: pane.folder(),
            names,
            title,
            path: pane.path_text(),
            format,
            text,
            stem: stem_length,
            fresh: true,
            refocus: false,
            line_break,
        })
    }

    /// The archive name to make.
    ///
    /// @return the typed name, trimmed.
    pub fn archive_name(&self) -> &str {
        self.text.trim()
    }

    /// Types a name as if the user had, with nothing selected (design preview and tests).
    ///
    /// @param text the new text of the name box.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn type_name(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        self.stem = 0;
    }

    /// The chosen format.
    ///
    /// @return `Zip` or `TarGz`.
    pub fn format(&self) -> ArchiveKind {
        self.format
    }

    /// Chooses a format. The name's ending changes when it is the other format's.
    ///
    /// @param format the new format.
    pub fn set_format(&mut self, format: ArchiveKind) {
        let old = self.format.extension();
        let lower = self.text.to_ascii_lowercase();
        if format != self.format && lower.ends_with(old) {
            let keep = self.text.len() - old.len();
            self.text.truncate(keep);
            self.text.push_str(format.extension());
        }
        self.format = format;
    }

    /// The red hint under the name: the checks of Rename (screen 2.8), then the ending and the
    /// "already exists" check of core.
    ///
    /// @param pane the pane whose listing the name is checked against.
    /// @return the hint, or None when the name can be used.
    pub fn name_problem(&self, pane: &Pane) -> Option<String> {
        let name = self.archive_name();
        if let Some(problem) = pane.name_problem(name) {
            return Some(problem);
        }
        archive_name_problem(name, self.format, &|taken| {
            pane.has_name_ignoring_case(taken)
        })
    }

    /// Tells whether Compress can be pressed.
    ///
    /// @param pane the pane whose listing the name is checked against.
    /// @return true when the name and the names to pack pass their checks.
    pub fn can_confirm(&self, pane: &Pane) -> bool {
        self.name_problem(pane).is_none() && self.line_break.is_none()
    }
}

/// The Extract to… dialog.
#[derive(Debug, Clone)]
pub struct ExtractDialog {
    /// The pane the archives are in.
    pub side: Side,
    /// The pane's folder when the dialog opened.
    pub folder: Folder,
    /// The selected archives.
    pub names: Vec<String>,
    /// "Extract site.zip" or "Extract 3 archives".
    title: String,
    /// The pane's folder as the path box shows it.
    path: String,
    /// The Into folder field.
    text: String,
    /// The characters selected when the dialog opens.
    selection: (usize, usize),
    /// The dialog just opened: select the text and give the box the keyboard.
    fresh: bool,
}

impl ExtractDialog {
    /// Opens the dialog for the selected archives of a pane. One archive starts as
    /// `<pane folder>/<stem>` with the stem selected; several start as the pane's folder.
    ///
    /// @param side the pane.
    /// @param pane the pane's state; its selection is extracted.
    /// @return the dialog, or None when nothing is selected.
    pub fn open(side: Side, pane: &Pane) -> Option<ExtractDialog> {
        let entries = pane.selected_entries();
        let first = entries.first()?;
        let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
        let (title, text, selection) = if entries.len() == 1 {
            let archive_stem = stem(&first.name);
            let full = pane.path_of(archive_stem);
            let end = full.chars().count();
            let start = end - archive_stem.chars().count();
            (format!("Extract {}", first.name), full, (start, end))
        } else {
            let text = pane.path_text();
            let end = text.chars().count();
            (
                format!("Extract {} archives", group_thousands(entries.len())),
                text,
                (end, end),
            )
        };
        Some(ExtractDialog {
            side,
            folder: pane.folder(),
            names,
            title,
            path: pane.path_text(),
            text,
            selection,
            fresh: true,
        })
    }

    /// The Into folder field as typed (tests).
    ///
    /// @return the text.
    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Tells whether several archives are extracted (each goes into a folder of its name).
    ///
    /// @return true for more than one archive.
    pub fn is_many(&self) -> bool {
        self.names.len() > 1
    }

    /// Reads the field like the address bar.
    ///
    /// @param pane the pane whose folder and listing the text is read against.
    /// @return the folder to extract into, or the red hint: "Type a folder." for an empty text
    ///   or a path the pane cannot use, "<name> is a file." for a file of the listing.
    pub fn target(&self, pane: &Pane) -> Result<Folder, String> {
        let typed = self.text.trim();
        let Some(folder) = pane.typed_target(typed) else {
            return Err("Type a folder.".to_owned());
        };
        let here = pane.folder();
        if folder.drive == here.drive
            && folder.parts.len() == here.parts.len() + 1
            && folder.parts.starts_with(&here.parts)
            && let Some(name) = folder.parts.last()
            && let Some(entry) = pane.entry_named(name)
            && !entry.opens_as_folder()
        {
            return Err(format!("{name} is a file."));
        }
        Ok(folder)
    }
}

/// Draws the Compress dialog (screens 2.17 and 2.17b).
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param dialog the state.
/// @param tools what the server has.
/// @param pane the pane the archive is made in, for the name checks.
/// @return what the user did.
pub fn show_compress(
    ctx: &egui::Context,
    id: egui::Id,
    dialog: &mut CompressDialog,
    tools: ArchiveTools,
    pane: &Pane,
) -> Outcome {
    let theme = theme();
    let problem = dialog.name_problem(pane);
    let can_confirm = dialog.can_confirm(pane);
    let mut outcome = Outcome::Open;
    let title = dialog.title.clone();
    let path = dialog.path.clone();
    let side = dialog.side;
    let subtitle = subtitle_parts(side, &path);
    let head = Head {
        badge: Badge::Icon(Icon::Archive, theme.primary, theme.primary_tint),
        title: &title,
        subtitle: &subtitle,
    };
    let fresh = std::mem::take(&mut dialog.fresh);
    let refocus = std::mem::take(&mut dialog.refocus);
    let stem_length = dialog.stem;
    let off: Vec<usize> = FORMATS
        .iter()
        .enumerate()
        .filter(|(_, kind)| tools.format_off(side, **kind))
        .map(|(index, _)| index)
        .collect();
    let hint = tools.format_hint(side, dialog.format());
    let line_break = dialog.line_break.clone();
    let mut chosen = None;
    let escape = dialog::show(
        ctx,
        id,
        440.0,
        &head,
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                pen::field_label(ui, "Archive name");
                let width = ui.available_width();
                let style = InputStyle {
                    error: problem.is_some(),
                    ..InputStyle::default()
                };
                let response =
                    pen::text_input(ui, "archive-name", &mut dialog.text, "", width, style);
                if fresh || refocus {
                    response.request_focus();
                }
                if fresh {
                    pane_view::select_text(ui.ctx(), response.id, 0, stem_length);
                }
                if let Some(text) = &problem {
                    pen::wrapped(ui, text, theme.body(12.0), theme.error_text);
                }
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                pen::field_label(ui, "Format");
                let segments = FORMATS.map(|kind| Segment {
                    label: kind.extension(),
                    count: "",
                });
                let selected = FORMATS
                    .iter()
                    .position(|kind| *kind == dialog.format())
                    .unwrap_or(0);
                chosen = pen::segmented_with_off(ui, &segments, selected, 28.0, None, &off);
                pen::wrapped(ui, &hint, theme.body(12.0), theme.muted);
                if let Some(text) = &line_break {
                    pen::wrapped(ui, text, theme.body(12.0), theme.error_text);
                }
            });
        },
        |ui| {
            dialog::right_side(ui, |ui| {
                if Button::primary("Compress")
                    .enabled(can_confirm)
                    .show(ui)
                    .clicked()
                {
                    outcome = Outcome::Confirmed;
                }
                if Button::new("Cancel").show(ui).clicked() {
                    outcome = Outcome::Cancelled;
                }
            });
        },
    );
    if let Some(kind) = chosen.and_then(|index| FORMATS.get(index)) {
        dialog.set_format(*kind);
        dialog.refocus = true;
    }
    settle(ctx, escape, can_confirm, outcome)
}

/// Draws the Extract to… dialog (screen 2.18).
///
/// @param ctx the egui context.
/// @param id the dialog id.
/// @param dialog the state.
/// @param pane the pane the archives are in, to read the typed folder.
/// @return what the user did.
pub fn show_extract(
    ctx: &egui::Context,
    id: egui::Id,
    dialog: &mut ExtractDialog,
    pane: &Pane,
) -> Outcome {
    let theme = theme();
    let problem = dialog.target(pane).err();
    let can_confirm = problem.is_none();
    let mut outcome = Outcome::Open;
    let title = dialog.title.clone();
    let subtitle = subtitle_parts(dialog.side, &dialog.path);
    let head = Head {
        badge: Badge::Icon(Icon::Archive, theme.primary, theme.primary_tint),
        title: &title,
        subtitle: &subtitle,
    };
    let fresh = std::mem::take(&mut dialog.fresh);
    let (start, end) = dialog.selection;
    let hint = if dialog.is_many() {
        format!("{EXTRACT_HINT} {EXTRACT_MANY_HINT}")
    } else {
        EXTRACT_HINT.to_owned()
    };
    let escape = dialog::show(
        ctx,
        id,
        460.0,
        &head,
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                pen::field_label(ui, "Into folder");
                let width = ui.available_width();
                let style = InputStyle {
                    mono: true,
                    error: problem.is_some(),
                    ..InputStyle::default()
                };
                let response =
                    pen::text_input(ui, "extract-into", &mut dialog.text, "", width, style);
                if fresh {
                    response.request_focus();
                    pane_view::select_text(ui.ctx(), response.id, start, end);
                }
                match &problem {
                    Some(text) => {
                        pen::wrapped(ui, text, theme.body(12.0), theme.error_text);
                    }
                    None => {
                        pen::wrapped(ui, &hint, theme.body(12.0), theme.muted);
                    }
                }
            });
        },
        |ui| {
            dialog::right_side(ui, |ui| {
                if Button::primary("Extract")
                    .enabled(can_confirm)
                    .show(ui)
                    .clicked()
                {
                    outcome = Outcome::Confirmed;
                }
                if Button::new("Cancel").show(ui).clicked() {
                    outcome = Outcome::Cancelled;
                }
            });
        },
    );
    settle(ctx, escape, can_confirm, outcome)
}

/// The subtitle of both dialogs: "in D:\Photos\2026", with a server path in the mono font.
///
/// @param side the pane.
/// @param path the pane's folder.
/// @return the parts for the dialog head.
fn subtitle_parts(side: Side, path: &str) -> Vec<(&str, egui::FontId, egui::Color32)> {
    let theme = theme();
    let font = if side.is_local() {
        theme.body(13.0)
    } else {
        theme.mono(12.0)
    };
    vec![
        ("in ", theme.body(13.0), theme.muted),
        (path, font, theme.muted),
    ]
}

/// Decides the outcome of a frame: Escape cancels, Enter confirms when the dialog may.
///
/// @param ctx the egui context.
/// @param escape true when Escape was pressed.
/// @param can_confirm true when the checks of the dialog pass.
/// @param clicked what a button said this frame.
/// @return the outcome.
fn settle(ctx: &egui::Context, escape: bool, can_confirm: bool, clicked: Outcome) -> Outcome {
    if clicked != Outcome::Open {
        return clicked;
    }
    if escape {
        return Outcome::Cancelled;
    }
    if can_confirm && ctx.input(|input| input.key_pressed(Key::Enter)) {
        return Outcome::Confirmed;
    }
    Outcome::Open
}
