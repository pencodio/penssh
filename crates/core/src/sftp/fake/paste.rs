//! The fake window's paste (docs/spec.md, Milestone 13, "Core API for the UI"), answered at once
//! in memory with the fixture folders: a cut in one pane moves the entries (no row, like a
//! rename), a copy adds them under their names or free names with a Done copy row, and a paste
//! into the other pane adds the upload or download rows. Nothing is read or written on the
//! disk.

use super::queue::set_rows;
use super::{Fake, Source};
use crate::entry::Entry;
use crate::jobs::job_buttons_for;
use crate::paste::{
    self, ClashChoice, INTO_ITSELF, PasteEntry, PasteItems, PasteKind, renamed_note, what_text,
};
use crate::sftp::{Folder, ListKind, SftpSnapshot, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::{self, QueueRow, RowIcon, RowState};

impl Fake {
    /// Handles a Paste: a paste into the other pane becomes its upload or download; a paste in
    /// the same pane copies or moves fixture entries.
    ///
    /// @param snapshot the window's snapshot.
    /// @param side the pane pasted into.
    /// @param to the folder it shows.
    /// @param items what was cut or copied.
    /// @param cut the items were cut.
    /// @param clash Keep both or Skip.
    pub(super) fn paste(
        &mut self,
        snapshot: &mut SftpSnapshot,
        side: Side,
        to: Folder,
        items: PasteItems,
        cut: bool,
        clash: ClashChoice,
    ) {
        if self.source != Source::Fixtures || items.is_empty() {
            return;
        }
        if items.side() != side {
            let command = paste::paste_command(side, to, items, cut, clash);
            self.handle_queue(snapshot, command);
            return;
        }
        if paste::pasted_into_itself(&items, &to) {
            snapshot.show_error(&format!("Could not paste into {}.", to.text()), INTO_ITSELF);
            return;
        }
        let from = match &items {
            PasteItems::Local(paths) => paths
                .first()
                .and_then(|path| path.parent())
                .and_then(Folder::from_local_path),
            PasteItems::Remote { folder, .. } => Some(folder.clone()),
        };
        let Some(from) = from else {
            return;
        };
        let sources = self.listed(side, &from);
        let existing: Vec<String> = self
            .listed(side, &to)
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        let here = paste::same_folder(side, &from, &to);
        let kind = PasteKind::of(cut);
        let entries: Vec<PasteEntry> = items
            .names()
            .into_iter()
            .filter(|_| !(cut && here))
            .map(|name| PasteEntry {
                source: from.path_of(&name),
                folder: sources
                    .iter()
                    .any(|entry| entry.name == name && entry.opens_as_folder()),
                name: name.clone(),
                original: name,
                here,
            })
            .collect();
        let (planned, _) = paste::plan(side, entries, &existing, clash);
        if planned.is_empty() {
            return;
        }
        let copies: Vec<Entry> = planned
            .iter()
            .filter_map(|entry| {
                let found = sources
                    .iter()
                    .find(|source| source.name == entry.original)?;
                let mut copy = found.clone();
                copy.name.clone_from(&entry.name);
                Some(copy)
            })
            .collect();
        let bytes: u64 = copies.iter().map(|entry| entry.size).sum();
        let _ = self.change(side, &to, |listed| {
            listed.extend(copies);
            Ok(())
        });
        let what = what_text(&planned);
        if kind == PasteKind::Move {
            let _ = self.change(side, &from, |listed| {
                listed.retain(|entry| !planned.iter().any(|moved| moved.original == entry.name));
                Ok(())
            });
            snapshot.add_log(LogLevel::Info, &format!("Moved {what} to {}", to.text()));
        } else {
            snapshot.add_log(LogLevel::Info, &format!("Copy {what} to {}", to.text()));
            let mut rows = (*snapshot.queue).clone();
            let id = rows.iter().map(|row| row.id).max().unwrap_or(0) + 1;
            rows.push(copy_row(id, &what, &to, &planned, bytes));
            set_rows(snapshot, rows);
        }
        let shown = snapshot
            .pane(side)
            .listing
            .as_ref()
            .map(|listing| listing.folder.clone());
        if let Some(shown) = shown
            && (shown == to || shown == from)
        {
            let select = match planned.as_slice() {
                [one] if shown == to => Some(one.name.clone()),
                _ => None,
            };
            self.list(snapshot, side, &shown, ListKind::Refresh, select);
        }
    }
}

/// The Done row of a fake copy.
///
/// @param id the row id.
/// @param what the items' text.
/// @param to the destination folder.
/// @param entries the pasted items with their names.
/// @param bytes their size.
/// @return the row.
fn copy_row(id: u64, what: &str, to: &Folder, entries: &[PasteEntry], bytes: u64) -> QueueRow {
    let files = entries.len();
    QueueRow {
        id,
        icon: RowIcon::Copy,
        name: format!("Copy {what} to {}", to.text()),
        note: renamed_note(entries).unwrap_or_default(),
        state: RowState::Done,
        status: "Done".to_owned(),
        progress: 1.0,
        size: queue::format_size(bytes),
        speed: String::new(),
        buttons: job_buttons_for(RowState::Done),
        bytes_done: bytes,
        bytes_total: bytes,
        speed_bytes: 0,
        files_done: files,
        files_total: files,
        files_known: true,
        files_skipped: 0,
        files_failed: 0,
        files_progress: 0,
        files_found: 0,
        in_batch: false,
        waiting_for_connection: false,
        hatched: false,
    }
}
