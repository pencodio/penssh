//! The counts a queue row keeps of its files, so the Queue tab, the speed samples and the next
//! file to start never walk every file of the row: files done and failed, the running ones, the
//! clashes still unanswered and the bytes. Every change of a file goes through
//! [`Row::update_item`], which takes the file out of the counts and puts it back.

use std::collections::BTreeSet;

use super::{Item, ItemState, Route, Row};

/// The counts of a row's files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Tally {
    /// Done or skipped.
    pub(super) done: usize,
    /// Skipped (also in `done`).
    pub(super) skipped: usize,
    /// The item indexes of the failed files, in row order.
    pub(super) failed: BTreeSet<usize>,
    /// The item indexes of the running files (one by one or in a tar batch).
    pub(super) running: BTreeSet<usize>,
    /// Files waiting for the file-exists dialog.
    pub(super) needs_answer: usize,
    /// Clashing files without an answer that wait or are about to ask (the "others" of the
    /// file-exists question).
    pub(super) unanswered: usize,
    /// The sizes of the done and skipped files (u128, so it never overflows).
    pub(super) done_bytes: u128,
    /// The sizes of all files.
    pub(super) total_bytes: u128,
    /// Thousandths of files waiting with a part file from a try that stopped (Pause, a lost
    /// connection): what they already hold, so the summary's percent does not drop.
    pub(super) parked_thousandths: u64,
}

impl Tally {
    /// Counts files from scratch.
    ///
    /// @param items the row's files.
    /// @return the counts.
    pub(super) fn count(items: &[Item]) -> Tally {
        let mut tally = Tally::default();
        for (index, item) in items.iter().enumerate() {
            tally.enter(item, index);
        }
        tally
    }

    /// Adds a file to the counts.
    ///
    /// @param item the file.
    /// @param index its item index.
    pub(super) fn enter(&mut self, item: &Item, index: usize) {
        self.total_bytes += u128::from(item.size);
        self.parked_thousandths = self
            .parked_thousandths
            .saturating_add(parked_thousandths(item));
        match &item.state {
            ItemState::Done | ItemState::Skipped => {
                self.done += 1;
                self.done_bytes += u128::from(item.size);
                if item.state == ItemState::Skipped {
                    self.skipped += 1;
                }
            }
            ItemState::Failed(_) => {
                self.failed.insert(index);
            }
            ItemState::Running(_) => {
                self.running.insert(index);
            }
            ItemState::NeedsAnswer => self.needs_answer += 1,
            ItemState::Pending => {}
        }
        if unanswered(item) {
            self.unanswered += 1;
        }
    }

    /// Takes a file out of the counts (before it changes).
    ///
    /// @param item the file as it was counted.
    /// @param index its item index.
    pub(super) fn leave(&mut self, item: &Item, index: usize) {
        self.total_bytes = self.total_bytes.saturating_sub(u128::from(item.size));
        self.parked_thousandths = self
            .parked_thousandths
            .saturating_sub(parked_thousandths(item));
        match &item.state {
            ItemState::Done | ItemState::Skipped => {
                self.done = self.done.saturating_sub(1);
                self.done_bytes = self.done_bytes.saturating_sub(u128::from(item.size));
                if item.state == ItemState::Skipped {
                    self.skipped = self.skipped.saturating_sub(1);
                }
            }
            ItemState::Failed(_) => {
                self.failed.remove(&index);
            }
            ItemState::Running(_) => {
                self.running.remove(&index);
            }
            ItemState::NeedsAnswer => self.needs_answer = self.needs_answer.saturating_sub(1),
            ItemState::Pending => {}
        }
        if unanswered(item) {
            self.unanswered = self.unanswered.saturating_sub(1);
        }
    }
}

/// What a waiting file's part file already holds, in thousandths of the file.
///
/// @param item the file.
/// @return the thousandths; 0 unless it waits with bytes written by a try that stopped.
fn parked_thousandths(item: &Item) -> u64 {
    if item.state == ItemState::Pending {
        thousandths(item.written, item.size)
    } else {
        0
    }
}

/// A part of a whole in thousandths.
///
/// @param part the part (more than the whole counts as the whole).
/// @param whole the whole.
/// @return from 0 to 1000; 0 for an empty whole.
pub(super) fn thousandths(part: u64, whole: u64) -> u64 {
    let scaled = (u128::from(part.min(whole)) * 1000).checked_div(u128::from(whole));
    scaled.map_or(0, |value| u64::try_from(value).unwrap_or(1000))
}

/// Tells whether a file is a clash without an answer that waits or is about to ask.
///
/// @param item the file.
/// @return true when it is.
pub(super) fn unanswered(item: &Item) -> bool {
    item.existing.is_some()
        && !item.resolved
        && matches!(item.state, ItemState::Pending | ItemState::NeedsAnswer)
}

/// Tells whether a file is one the row starts on its own (one by one) and has not started.
///
/// @param item the file.
/// @return true when it waits to start one by one.
pub(super) fn waits_one_by_one(item: &Item) -> bool {
    item.state == ItemState::Pending && item.route == Route::OneByOne
}

impl Row {
    /// Changes one file and keeps the counts, the next-file mark, the journal's version and
    /// the kept view in step.
    ///
    /// @param index the item index.
    /// @param change what to do to the file; it gets the file and gives back a result.
    /// @return the change's result; None when there is no such file.
    pub(super) fn update_item<T>(
        &mut self,
        index: usize,
        change: impl FnOnce(&mut Item) -> T,
    ) -> Option<T> {
        let item = self.items.get_mut(index)?;
        self.tally.leave(item, index);
        let before = item.journal_facts();
        let result = change(item);
        if item.journal_facts() != before {
            self.journal_changes += 1;
        }
        self.tally.enter(item, index);
        if waits_one_by_one(item) {
            self.first_waiting = self.first_waiting.min(index);
        }
        self.kept_view.take();
        Some(result)
    }

    /// Puts new files in the row and counts them.
    ///
    /// @param items the files.
    pub(super) fn set_items(&mut self, items: Vec<Item>) {
        self.tally = Tally::count(&items);
        self.items = items;
        self.first_waiting = 0;
        self.kept_view.take();
    }

    /// Tells whether every file of the row is finished (done, skipped or failed).
    ///
    /// @return true when none is left.
    pub(super) fn all_files_finished(&self) -> bool {
        self.tally.done + self.tally.failed.len() == self.items.len()
    }

    /// The running files.
    ///
    /// @return them, in row order.
    pub(super) fn running_items(&self) -> impl Iterator<Item = &Item> {
        self.tally
            .running
            .iter()
            .filter_map(|index| self.items.get(*index))
    }
}
