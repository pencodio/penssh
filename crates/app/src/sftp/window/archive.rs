// Design screens: 2.6, 2.6d, 2.16, 2.17, 2.17b, 2.18 (the Compress and Extract menu lines and
// what they do).

//! The compress and extract side of the SFTP window: the three menu lines with their off states
//! and tooltips, the two dialogs (drawn in `archive_dialogs.rs`) and the commands they send.
//! The jobs themselves run in core and show as rows of the Queue tab.

use penssh_core::archive::names::archive_kind;
use penssh_core::sftp::Side;

use super::{
    BottomTab, Icon, MenuAction, MenuItem, SftpCommand, SftpDialog, SftpWindow, describe, egui,
};
use crate::sftp::archive_dialogs::{self, ArchiveDialog, CompressDialog, ExtractDialog, Outcome};

impl SftpWindow {
    /// The selected names of a pane when every one is an archive PenSSH extracts: a file (or a
    /// link to a file) ending in `.zip`, `.tar`, `.tar.gz` or `.tgz`.
    ///
    /// @param side the pane.
    /// @return the names, or None when nothing is selected or some entry is not an archive.
    fn selected_archives(&self, side: Side) -> Option<Vec<String>> {
        let entries = self.pane_of(side).selected_entries();
        let all_archives = !entries.is_empty()
            && entries
                .iter()
                .all(|entry| !entry.opens_as_folder() && archive_kind(&entry.name).is_some());
        all_archives.then(|| entries.iter().map(|entry| entry.name.clone()).collect())
    }

    /// The menu lines of the archive group (screens 2.6, 2.6d and 2.16): Compress… always, and
    /// Extract here and Extract to… when every selected entry is an archive. They are off like
    /// Rename while the pane is not ready; in the remote pane also, with a tooltip, while the
    /// server's tools are unknown or missing.
    ///
    /// @param local the pane the menu belongs to.
    /// @return the lines and what each does.
    pub(super) fn archive_menu_lines(&self, side: Side) -> (Vec<MenuItem>, Vec<MenuAction>) {
        let tools = self.snapshot.archive_tools;
        let not_ready = !self.pane_ready(side);
        let compress_reason = if side.is_local() {
            None
        } else {
            tools.compress_off_reason()
        };
        let mut items = vec![
            MenuItem::new("Compress…", "", Some(Icon::Archive)).off_when(
                not_ready || compress_reason.is_some(),
                compress_reason.unwrap_or(""),
            ),
        ];
        let mut actions = vec![MenuAction::Compress];
        if let Some(names) = self.selected_archives(side) {
            let extract_reason = if side.is_local() {
                None
            } else {
                tools.extract_off_reason(&names)
            };
            let off = not_ready || extract_reason.is_some();
            let tooltip = extract_reason.unwrap_or("");
            items.push(
                MenuItem::new("Extract here", "", Some(Icon::Archive)).off_when(off, tooltip),
            );
            items
                .push(MenuItem::new("Extract to…", "", Some(Icon::Archive)).off_when(off, tooltip));
            actions.extend([MenuAction::ExtractHere, MenuAction::ExtractTo]);
        }
        (items, actions)
    }

    /// Whether the remote tools allow Compress… in a pane; the local pane always does.
    ///
    /// @param side the pane.
    /// @return true when the line may run.
    fn can_compress(&self, side: Side) -> bool {
        self.pane_ready(side)
            && (side.is_local() || self.snapshot.archive_tools.compress_off_reason().is_none())
    }

    /// Opens the Compress dialog for the selection of a pane (screens 2.17 and 2.17b).
    ///
    /// @param side the pane.
    pub(super) fn show_compress(&mut self, side: Side) {
        if !self.can_compress(side) {
            return;
        }
        let described = describe(&self.pane_of(side).selected_entries());
        let tools = self.snapshot.archive_tools;
        let Some(dialog) = CompressDialog::open(side, self.pane_of(side), &described, tools) else {
            return;
        };
        self.archive = Some(ArchiveDialog::Compress(dialog));
        self.dialog = Some(SftpDialog::Archive);
    }

    /// The archives a pane may extract now: selected, all of a kind PenSSH reads, the pane ready
    /// and, on the server, the tools found.
    ///
    /// @param side the pane.
    /// @return the names, or None when Extract is off.
    fn extractable(&self, side: Side) -> Option<Vec<String>> {
        if !self.pane_ready(side) {
            return None;
        }
        let names = self.selected_archives(side)?;
        if side == Side::Remote
            && self
                .snapshot
                .archive_tools
                .extract_off_reason(&names)
                .is_some()
        {
            return None;
        }
        Some(names)
    }

    /// Extract here: unpacks each selected archive into the pane's folder, with no dialog, and
    /// shows the Queue tab.
    ///
    /// @param side the pane.
    pub(super) fn extract_here(&mut self, side: Side) {
        let Some(names) = self.extractable(side) else {
            return;
        };
        self.handle.send(SftpCommand::Extract {
            side,
            folder: self.pane_of(side).folder(),
            names,
            into: None,
        });
        self.bottom_tab = BottomTab::Queue;
    }

    /// Opens the Extract to… dialog for the selected archives of a pane (screen 2.18).
    ///
    /// @param side the pane.
    pub(super) fn show_extract_to(&mut self, side: Side) {
        if self.extractable(side).is_none() {
            return;
        }
        let Some(dialog) = ExtractDialog::open(side, self.pane_of(side)) else {
            return;
        };
        self.archive = Some(ArchiveDialog::Extract(dialog));
        self.dialog = Some(SftpDialog::Archive);
    }

    /// Draws the open archive dialog and sends its command when it is confirmed.
    ///
    /// @param ctx the egui context.
    /// @param id the dialog id.
    /// @return true when it closes.
    pub(super) fn archive_dialog(&mut self, ctx: &egui::Context, id: egui::Id) -> bool {
        let Some(mut open) = self.archive.take() else {
            return true;
        };
        let tools = self.snapshot.archive_tools;
        let outcome = match &mut open {
            ArchiveDialog::Compress(dialog) => {
                let pane = self.pane_of(dialog.side);
                archive_dialogs::show_compress(ctx, id, dialog, tools, pane)
            }
            ArchiveDialog::Extract(dialog) => {
                let pane = self.pane_of(dialog.side);
                archive_dialogs::show_extract(ctx, id, dialog, pane)
            }
        };
        match outcome {
            Outcome::Open => {
                self.archive = Some(open);
                false
            }
            Outcome::Cancelled => true,
            Outcome::Confirmed => {
                self.send_archive_command(&open);
                true
            }
        }
    }

    /// Sends the command of a confirmed archive dialog and shows the Queue tab.
    ///
    /// @param open the confirmed dialog.
    fn send_archive_command(&mut self, open: &ArchiveDialog) {
        let command = match open {
            ArchiveDialog::Compress(dialog) => Some(SftpCommand::Compress {
                side: dialog.side,
                folder: dialog.folder.clone(),
                names: dialog.names.clone(),
                archive: dialog.archive_name().to_owned(),
            }),
            ArchiveDialog::Extract(dialog) => {
                let pane = self.pane_of(dialog.side);
                dialog.target(pane).ok().map(|into| SftpCommand::Extract {
                    side: dialog.side,
                    folder: dialog.folder.clone(),
                    names: dialog.names.clone(),
                    into: Some(into),
                })
            }
        };
        if let Some(command) = command {
            self.handle.send(command);
            self.bottom_tab = BottomTab::Queue;
        }
    }
}
