//! A file of a queue row: what became of it, how it is sent, and what it keeps for the next
//! check.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::JobId;
use super::conflict::DestEntry;
use super::resume::{FileTrack, PartFile};

/// What became of a file of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ItemState {
    Pending,
    /// Waits for the file-exists dialog.
    NeedsAnswer,
    Running(JobId),
    Done,
    /// Skipped by an answer; counts as done.
    Skipped,
    Failed(String),
}

/// A file of a row.
#[derive(Debug, Clone)]
pub(super) struct Item {
    pub(super) relative: Vec<String>,
    pub(super) source: String,
    pub(super) size: u64,
    pub(super) modified: Option<i64>,
    pub(super) existing: Option<DestEntry>,
    /// The clash has an answer (or there is none).
    pub(super) resolved: bool,
    pub(super) overwrite: bool,
    /// The destination name (another one after Keep both).
    pub(super) name: String,
    pub(super) recheck: bool,
    pub(super) state: ItemState,
    pub(super) progress: Option<Arc<AtomicU64>>,
    pub(super) route: Route,
    /// The part file an earlier try left (see [`Item::recorded_part`]).
    pub(super) part: Option<PartFile>,
    /// What the last try found out; kept after it stops, since a stopping job may still make
    /// its part file.
    pub(super) track: Option<Arc<FileTrack>>,
    /// The bytes known to be in the part file, from the last try that stopped.
    pub(super) written: u64,
    /// The destination changed since the answer: the dialog asks again, also with "do the
    /// same" on.
    pub(super) ask_again: bool,
}

/// How a file of a row is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Route {
    /// Alone over SFTP (pipelined).
    OneByOne,
    /// In a plain tar batch (unpacked with `-k`).
    Batch,
    /// In an overwrite tar batch (unpacked with `-p`).
    OverwriteBatch,
}

impl Item {
    /// Tells whether the item needs nothing more.
    ///
    /// @return true when done, skipped or failed.
    pub(super) fn finished(&self) -> bool {
        matches!(
            self.state,
            ItemState::Done | ItemState::Skipped | ItemState::Failed(_)
        )
    }

    /// The bytes the running job wrote so far itself (for the speed).
    ///
    /// @return the bytes.
    pub(super) fn running_bytes(&self) -> u64 {
        self.progress
            .as_ref()
            .map_or(0, |progress| progress.load(Ordering::Relaxed))
    }

    /// Where the running job went on from (0 when it started from the beginning).
    ///
    /// @return the bytes that were already there.
    pub(super) fn resumed_at(&self) -> u64 {
        match (&self.state, &self.track) {
            (ItemState::Running(_), Some(track)) => track.resumed_at(),
            _ => 0,
        }
    }

    /// The bytes the try that stopped had written, held while the running job has not looked
    /// at its part file yet (0 once it has: it went on from `resumed_at`, or from 0).
    ///
    /// @return the bytes to hold the percent at.
    pub(super) fn written_until_started(&self) -> u64 {
        match (&self.state, &self.track) {
            (ItemState::Running(_), Some(track)) if track.started() => 0,
            _ => self.written,
        }
    }

    /// The part file the next try goes on from: the one the last try wrote, or the one
    /// recorded before it.
    ///
    /// @return the part file, or None.
    pub(super) fn recorded_part(&self) -> Option<PartFile> {
        self.track
            .as_ref()
            .and_then(|track| track.part())
            .or_else(|| self.part.clone())
    }

    /// Moves what the last try found out into the record, before a new try starts or the
    /// part file is handed over.
    pub(super) fn settle_part(&mut self) {
        self.part = self.recorded_part();
        self.track = None;
    }

    /// What the item keeps for the next check: its end (done or skipped), its part file and the
    /// answer given for it.
    ///
    /// @return the kept facts.
    pub(super) fn carried(&self) -> Carried {
        let finished =
            matches!(self.state, ItemState::Done | ItemState::Skipped).then(|| self.state.clone());
        let answer = self
            .existing
            .as_ref()
            .filter(|_| self.resolved)
            .map(|existing| Answered {
                existing: existing.clone(),
                overwrite: self.overwrite,
                name: self.name.clone(),
            });
        let written = match &self.state {
            ItemState::Running(_) => self.resumed_at().saturating_add(self.running_bytes()),
            _ => self.written,
        };
        Carried {
            finished,
            part: self.recorded_part(),
            written,
            answer,
            facts: (self.size, self.modified),
        }
    }

    /// Tells whether the journal lists the item: it has a part file, an answer, or was
    /// skipped. Cheaper than [`Item::carried`], which copies what it keeps.
    ///
    /// @return true when listed.
    pub(super) fn journaled(&self) -> bool {
        self.part.is_some()
            || self
                .track
                .as_ref()
                .is_some_and(|track| track.part().is_some())
            || (self.existing.is_some() && self.resolved)
            || self.state == ItemState::Skipped
    }

    /// What the journal keeps of the item, its bytes left out (a running file's new part file
    /// is left out too: the journal finds it at its next 2 s look).
    ///
    /// @return the facts, to compare before and after a change.
    pub(super) fn journal_facts(&self) -> JournalFacts {
        JournalFacts {
            part: self.part.clone(),
            answer: self
                .existing
                .as_ref()
                .filter(|_| self.resolved)
                .map(|existing| (existing.size, existing.modified, self.overwrite)),
            name: self.name.clone(),
            skipped: self.state == ItemState::Skipped,
        }
    }
}

/// What the journal keeps of a file, bytes left out (see [`Item::journal_facts`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct JournalFacts {
    part: Option<PartFile>,
    /// The answer: the destination's size and time it was given for, and overwrite.
    answer: Option<(u64, Option<i64>, bool)>,
    /// The destination name.
    name: String,
    skipped: bool,
}

/// What a file of a row keeps when the row is checked again (Retry, or a row taken back from a
/// journal): its end, its part file and the answer given for it.
#[derive(Debug, Clone)]
pub(super) struct Carried {
    /// Done or Skipped.
    pub(super) finished: Option<ItemState>,
    pub(super) part: Option<PartFile>,
    /// The bytes known to be in the part file.
    pub(super) written: u64,
    pub(super) answer: Option<Answered>,
    /// The source's size and modified time (for the journal).
    pub(super) facts: (u64, Option<i64>),
}

/// A file-exists answer given for a file.
#[derive(Debug, Clone)]
pub(super) struct Answered {
    /// The destination file the answer was given for.
    pub(super) existing: DestEntry,
    pub(super) overwrite: bool,
    /// The destination name (another one after Keep both).
    pub(super) name: String,
}
