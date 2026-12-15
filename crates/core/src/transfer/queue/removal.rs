//! The sources of a pasted cut (docs/spec.md, Milestone 13, "Cross pane"): a row with
//! `remove_sources` asks the window to remove its sources once it ended Done with no file
//! failed or skipped; otherwise they stay, with a Log line and a row note.

use super::{Direction, ItemState, LogLevel, Queue, Removal, Row, RowId, RowLabel, SourceRemoval};
use crate::paste::{kept_reason, not_removed_line, not_removed_note};

impl Queue {
    /// A row of a pasted cut ended: its sources are handed to the window to remove when it
    /// arrived whole, otherwise they stay and the Log says why.
    ///
    /// @param index the row's index.
    pub(super) fn ask_removal(&mut self, index: usize) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if !row.request.remove_sources || row.removal != Removal::NotAsked {
            return;
        }
        let failed_files = row
            .items
            .iter()
            .filter(|item| matches!(item.state, ItemState::Failed(_)))
            .count();
        let skipped = row
            .items
            .iter()
            .filter(|item| item.state == ItemState::Skipped)
            .count();
        match kept_reason(failed_files, row.folders_failed, skipped, row.links_skipped) {
            Some(why) => {
                row.removal = Removal::Kept;
                let line = not_removed_line(&row.short_label(), &why);
                self.logs.push((LogLevel::Warning, line));
            }
            None => {
                row.removal = Removal::Asked;
                self.removals.push(SourceRemoval {
                    row: row.id,
                    direction: row.request.direction,
                    sources: row.request.sources.clone(),
                    name: match &row.request.label {
                        RowLabel::One { name, .. } => Some(name.clone()),
                        RowLabel::Files(_) => None,
                    },
                });
            }
        }
    }

    /// Takes the sources of pasted cuts that arrived, for the window to remove.
    ///
    /// @return the removals in the order the rows ended.
    pub fn take_removals(&mut self) -> Vec<SourceRemoval> {
        std::mem::take(&mut self.removals)
    }

    /// The window removed the sources of a row, or could not.
    ///
    /// @param row the row.
    /// @param result Ok, or the reason as a sentence.
    pub fn sources_removed(&mut self, row: RowId, result: Result<(), String>) {
        let Some(found) = self.rows.iter_mut().find(|candidate| candidate.id == row) else {
            return;
        };
        if found.removal != Removal::Asked {
            return;
        }
        let name = found.short_label();
        let line = match result {
            Ok(()) => {
                found.removal = Removal::Removed;
                let place = match found.request.direction {
                    Direction::Upload => "this PC",
                    Direction::Download => "the server",
                };
                (LogLevel::Info, format!("Removed {name} from {place}"))
            }
            Err(reason) => {
                found.removal = Removal::Kept;
                (LogLevel::Warning, not_removed_line(&name, &reason))
            }
        };
        found.kept_view.take();
        self.logs.push(line);
    }
}

/// The note parts of a pasted cut: "moved: removed from this PC when done" while the row runs,
/// "<name> was not removed" once its sources stayed.
///
/// @param row the row.
/// @return the note part, or None for a row that is no cut or whose sources went.
pub(super) fn removal_note(row: &Row) -> Option<String> {
    if !row.request.remove_sources {
        return None;
    }
    if !row.finished() {
        let place = match row.request.direction {
            Direction::Upload => "this PC",
            Direction::Download => "the server",
        };
        return Some(format!("moved: removed from {place} when done"));
    }
    if row.removal == Removal::Kept {
        return not_removed_note(&[row.short_label()]);
    }
    None
}
