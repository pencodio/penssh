//! The file-exists question of the transfer queue (docs/spec.md, Milestone 7, "File exists"):
//! applying the row's "do the same" answer, opening the next question, answering it and putting
//! the overwritten small files in overwrite batches.

use super::super::Direction;
use super::super::conflict::{self, ClashAnswer, FileExistsQuestion, Resolution};
use super::super::tar_stream;
use super::{
    ItemState, Queue, Route, RowLabel, batches_text, files_text, format_size, saturating_sum,
};
use crate::ssh::LogLevel;

impl Queue {
    /// Readies a pending file to start: applies the row's "do the same" answer to a clash, or
    /// marks it as waiting for the dialog.
    ///
    /// @param index the row's index.
    /// @param item_index the file's index.
    /// @return true when the file can start now.
    pub(super) fn prepare_item(&mut self, index: usize, item_index: usize) -> bool {
        let Some(row) = self.rows.get(index) else {
            return false;
        };
        let Some(item) = row.items.get(item_index) else {
            return false;
        };
        if item.state != ItemState::Pending {
            return false;
        }
        if item.resolved || item.existing.is_none() {
            return true;
        }
        // A destination that changed since the answer is asked about again, whatever the row
        // said for the others.
        match row.same_answer.filter(|_| !item.ask_again) {
            Some(answer) => {
                self.apply_answer(index, item_index, answer);
                self.rows
                    .get(index)
                    .and_then(|row| row.items.get(item_index))
                    .is_some_and(|item| item.state == ItemState::Pending)
            }
            None => {
                if let Some(item) = self
                    .rows
                    .get_mut(index)
                    .and_then(|row| row.items.get_mut(item_index))
                {
                    item.state = ItemState::NeedsAnswer;
                }
                false
            }
        }
    }

    /// Applies an answer to one clashing file.
    ///
    /// @param index the row's index.
    /// @param item_index the file's index.
    /// @param answer the answer.
    fn apply_answer(&mut self, index: usize, item_index: usize, answer: ClashAnswer) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        let direction = row.request.direction;
        let Some(item) = row.items.get(item_index) else {
            return;
        };
        let existing_modified = item.existing.as_ref().and_then(|entry| entry.modified);
        let relative = item.relative.clone();
        let modified = item.modified;
        let name = item.name.clone();
        let parent: Vec<String> = relative
            .split_last()
            .map(|(_, parent)| parent.to_vec())
            .unwrap_or_default();
        let resolution = conflict::resolve(answer, modified, existing_modified);
        let free = if resolution == Resolution::KeepBoth {
            let taken = row.taken.get(&parent).cloned().unwrap_or_default();
            let direction_key = |candidate: &str| match direction {
                Direction::Upload => candidate.to_owned(),
                Direction::Download => candidate.to_lowercase(),
            };
            let free = conflict::free_name(&name, &|candidate| {
                taken.contains(&direction_key(candidate))
            });
            let key = row.key(&free);
            row.taken.entry(parent).or_default().insert(key);
            Some(free)
        } else {
            None
        };
        let Some(item) = row.items.get_mut(item_index) else {
            return;
        };
        item.resolved = true;
        item.state = ItemState::Pending;
        match resolution {
            Resolution::Overwrite => item.overwrite = true,
            Resolution::Skip => item.state = ItemState::Skipped,
            Resolution::SkipNotNewer => {
                item.state = ItemState::Skipped;
                self.logs.push((
                    LogLevel::Info,
                    format!(
                        "Skipped {name}: not newer than the copy {}",
                        direction.destination_place()
                    ),
                ));
            }
            Resolution::KeepBoth => {
                if let Some(free) = free {
                    item.name = free;
                }
                item.overwrite = false;
            }
        }
        item.ask_again = false;
        if item.state == ItemState::Skipped {
            // A skipped file is never sent: the part an earlier try left goes.
            item.settle_part();
            if let Some(part) = item.part.take() {
                self.dropped_parts.push((direction, part));
            }
        }
    }

    /// Opens the next file-exists question when none is open: the first waiting clash in row
    /// order.
    pub(super) fn open_question(&mut self) {
        if self.question.is_some() {
            return;
        }
        for row in self.rows.iter().filter(|row| !row.user_paused) {
            if let Some(item_index) = row
                .items
                .iter()
                .position(|item| item.state == ItemState::NeedsAnswer)
            {
                self.question_serial += 1;
                self.question = Some((self.question_serial, row.id, item_index));
                return;
            }
        }
    }

    /// The open file-exists question.
    ///
    /// @return the question, or None.
    pub fn question(&self) -> Option<FileExistsQuestion> {
        let (serial, row_id, item_index) = self.question?;
        let row = self.rows.iter().find(|row| row.id == row_id)?;
        let item = row.items.get(item_index)?;
        let existing = item.existing.as_ref()?;
        let parent: Vec<String> = item
            .relative
            .split_last()
            .map(|(_, parent)| parent.to_vec())
            .unwrap_or_default();
        let taken = row.taken.get(&parent).cloned().unwrap_or_default();
        let direction = row.request.direction;
        let free_name = conflict::free_name(&item.name, &|candidate| {
            taken.contains(&match direction {
                Direction::Upload => candidate.to_owned(),
                Direction::Download => candidate.to_lowercase(),
            })
        });
        let others = row
            .items
            .iter()
            .enumerate()
            .filter(|(index, other)| {
                *index != item_index
                    && other.existing.is_some()
                    && !other.resolved
                    && matches!(other.state, ItemState::Pending | ItemState::NeedsAnswer)
            })
            .count();
        Some(FileExistsQuestion {
            serial,
            row: row_id,
            direction,
            name: item.name.clone(),
            folder: row.folder_of(&item.relative).text(),
            existing_size: existing.size,
            existing_modified: existing.modified,
            incoming_size: item.size,
            incoming_modified: item.modified,
            incoming_newer: conflict::is_newer(item.modified, existing.modified),
            free_name,
            others,
            suggested: self.last_answer,
        })
    }

    /// Answers the open file-exists question.
    ///
    /// @param serial the question's serial; an older one is ignored.
    /// @param answer the answer.
    /// @param same_for_others "Do the same for the other files that already exist".
    pub fn answer(&mut self, serial: u64, answer: ClashAnswer, same_for_others: bool) {
        let Some((open, row_id, item_index)) = self.question else {
            return;
        };
        if open != serial {
            return;
        }
        self.question = None;
        self.last_answer = answer;
        let Some(index) = self.index_of(row_id) else {
            return;
        };
        self.apply_answer(index, item_index, answer);
        if same_for_others {
            if let Some(row) = self.rows.get_mut(index) {
                row.same_answer = Some(answer);
            }
            let count = self.rows.get(index).map_or(0, |row| row.items.len());
            for other in 0..count {
                let waiting = self
                    .rows
                    .get(index)
                    .and_then(|row| row.items.get(other))
                    .is_some_and(|item| item.state == ItemState::NeedsAnswer);
                if waiting {
                    self.apply_answer(index, other, answer);
                }
            }
            if matches!(
                answer,
                ClashAnswer::Overwrite | ClashAnswer::OverwriteIfNewer
            ) {
                self.batch_overwrites(index, item_index, answer);
            }
        }
    }

    /// After Overwrite or Overwrite if newer with "Do the same…": answers the row's other
    /// clashes now and puts the small files the answer overwrites in overwrite batches, when
    /// there are at least [`tar_stream::MIN_FILES`] of them and the server has tar. The asked
    /// file itself goes one by one.
    ///
    /// @param index the row's index.
    /// @param asked the item index of the file the dialog asked about.
    /// @param answer the answer.
    fn batch_overwrites(&mut self, index: usize, asked: usize, answer: ClashAnswer) {
        let count = self.rows.get(index).map_or(0, |row| row.items.len());
        for other in 0..count {
            let unanswered = self
                .rows
                .get(index)
                .and_then(|row| row.items.get(other))
                .is_some_and(|item| {
                    item.state == ItemState::Pending && item.existing.is_some() && !item.resolved
                });
            if unanswered {
                self.apply_answer(index, other, answer);
            }
        }
        let tar_found = self.tar_found;
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        let many = matches!(
            row.request.label,
            RowLabel::One { folder: true, .. } | RowLabel::Files(_)
        );
        if row.request.direction != Direction::Upload || !many || tar_found != Some(true) {
            return;
        }
        let overwritten: Vec<usize> = row
            .tar_order
            .iter()
            .copied()
            .filter(|item_index| {
                *item_index != asked
                    && row.items.get(*item_index).is_some_and(|item| {
                        item.state == ItemState::Pending
                            && item.overwrite
                            && item.route == Route::OneByOne
                            && !item.recheck
                            && tar_stream::is_small(item.size)
                    })
            })
            .collect();
        if !tar_stream::enough(overwritten.len()) {
            return;
        }
        let mut sizes = Vec::new();
        for item_index in &overwritten {
            if let Some(item) = row.items.get_mut(*item_index) {
                item.route = Route::OverwriteBatch;
                sizes.push(item.size);
            }
        }
        row.tar = true;
        let line = format!(
            "Overwrite {} of {} in {} ({})",
            files_text(sizes.len()),
            row.short_label(),
            batches_text(tar_stream::count_batches(&sizes)),
            format_size(saturating_sum(sizes.iter().copied()))
        );
        self.logs.push((LogLevel::Info, line));
    }
}
