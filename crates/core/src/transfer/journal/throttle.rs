//! When a window's journal is written ([`Throttle`]): at once when its rows change, at most
//! every 2 s while only bytes move.

use std::sync::Arc;
use std::time::Instant;

use super::{Journal, JournalFile, JournalRow, THROTTLE, Write};

/// Decides when a window's journal is written: at once when a row was added, paused, resumed,
/// finished or cancelled (anything but written bytes changed), at most every [`THROTTLE`] while
/// only bytes move, and never when nothing changed. It keeps the journal it sent, so it never
/// reads its own text back.
#[derive(Debug, Default)]
pub struct Throttle {
    /// The journal on disk; None while there is no file.
    written: Option<Arc<Journal>>,
    /// The write handed to the writer and not confirmed yet.
    in_flight: Option<Write>,
    last_write: Option<Instant>,
    /// The last look found a change it held back because a write was in flight.
    held_back: bool,
}

impl Throttle {
    /// Looks at the journal as it is now. A write counts once [`Throttle::confirm`] says it
    /// reached the disk; a failed one ([`Throttle::failed`]) is tried again 2 s later.
    ///
    /// @param journal the window's journal now.
    /// @param now the time.
    /// @param force write any change now (the connection dropped, the window closes).
    /// @return what to do with the file, or None.
    pub fn decide(&mut self, journal: &Journal, now: Instant, force: bool) -> Option<Write> {
        self.held_back = false;
        let waited = self
            .last_write
            .is_none_or(|last| now.saturating_duration_since(last) >= THROTTLE);
        let write = if journal.rows.is_empty() {
            if self.written.is_none() && !matches!(self.in_flight, Some(Write::Save(_))) {
                return None;
            }
            Write::Delete
        } else {
            if self.written.as_deref() == Some(journal) {
                return None;
            }
            let changed = !self
                .written
                .as_deref()
                .is_some_and(|written| same_but_bytes(written, journal));
            if !(changed || force || waited) {
                return None;
            }
            if matches!(&self.in_flight, Some(Write::Save(flying)) if **flying == *journal) {
                return None;
            }
            Write::Save(Arc::new(journal.clone()))
        };
        if self.in_flight.as_ref() == Some(&write) {
            return None;
        }
        if self.in_flight.is_some() && !force && !waited {
            self.held_back = true;
            return None;
        }
        self.last_write = Some(now);
        self.in_flight = Some(write.clone());
        Some(write)
    }

    /// Tells whether the last look held a change back because a write was in flight: the
    /// window looks again at its next tick instead of waiting for the next change.
    ///
    /// @return true when a change waits.
    pub fn held_back(&self) -> bool {
        self.held_back
    }

    /// A write reached the disk.
    ///
    /// @param write the write.
    pub fn confirm(&mut self, write: &Write) {
        if self.in_flight.as_ref() == Some(write) {
            self.in_flight = None;
        }
        self.written = match write {
            Write::Save(journal) => Some(journal.clone()),
            Write::Delete => None,
        };
    }

    /// A write failed: it is tried again at the next look 2 s later.
    ///
    /// @param write the write.
    pub fn failed(&mut self, write: &Write) {
        if self.in_flight.as_ref() == Some(write) {
            self.in_flight = None;
        }
    }

    /// Tells whether the file on disk holds the rows as they are: nothing to write and nothing
    /// in flight.
    ///
    /// @param journal the window's journal now.
    /// @return true when the disk is up to date.
    pub fn settled(&self, journal: &Journal) -> bool {
        if self.in_flight.is_some() {
            return false;
        }
        if journal.rows.is_empty() {
            return self.written.is_none();
        }
        self.written
            .as_deref()
            .is_some_and(|written| same_but_bytes(written, journal))
    }
}

/// Tells whether two journals hold the same rows, their byte counts left out, to tell a change
/// of rows from moving bytes.
///
/// @param first one journal.
/// @param second the other.
/// @return true when only bytes differ.
fn same_but_bytes(first: &Journal, second: &Journal) -> bool {
    first.version == second.version
        && first.host == second.host
        && first.title == second.title
        && first.rows.len() == second.rows.len()
        && first
            .rows
            .iter()
            .zip(&second.rows)
            .all(|(one, other)| same_row_but_bytes(one, other))
}

/// Tells whether two journal rows are the same, their files' byte counts left out.
///
/// @param first one row.
/// @param second the other.
/// @return true when only bytes differ.
fn same_row_but_bytes(first: &JournalRow, second: &JournalRow) -> bool {
    // Written out field by field, so a new field is compared once it is added here.
    let JournalRow {
        upload,
        sources,
        drive,
        folder,
        kind,
        name,
        count,
        paused,
        remove_sources,
        files,
    } = first;
    *upload == second.upload
        && *sources == second.sources
        && *drive == second.drive
        && *folder == second.folder
        && *kind == second.kind
        && *name == second.name
        && *count == second.count
        && *paused == second.paused
        && *remove_sources == second.remove_sources
        && files.len() == second.files.len()
        && files
            .iter()
            .zip(&second.files)
            .all(|(one, other)| same_file_but_bytes(one, other))
}

/// Tells whether two journal files are the same, their byte counts left out.
///
/// @param first one file.
/// @param second the other.
/// @return true when only the bytes written differ.
fn same_file_but_bytes(first: &JournalFile, second: &JournalFile) -> bool {
    let JournalFile {
        relative,
        source,
        destination,
        size,
        modified,
        part,
        written: _,
        answer,
        skipped,
    } = first;
    *relative == second.relative
        && *source == second.source
        && *destination == second.destination
        && *size == second.size
        && *modified == second.modified
        && *part == second.part
        && *answer == second.answer
        && *skipped == second.skipped
}
