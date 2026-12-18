//! The methods of a queue row: its label, counts, speed and the files it still has to send.

use super::tally::thousandths;
use super::{
    Cleanup, Direction, Duration, Folder, HashSet, Instant, Item, ItemState, JobId, Ordering,
    Phase, Route, Row, RowLabel, RunningBatch, SentFile, SharedReport, Step, StreamFolder, TarStep,
    files_text, files_text_grouped, group_thousands, saturating_sum, tar_stream,
};

impl Row {
    /// The name shown and logged: "IMG_1.jpg", "Holiday/ (128 files)", "412 files". With
    /// `counting` it shows the files done so far while the row is in progress: "Holiday/ (37 of 128
    /// files)", "412 files (37 of 412, tar stream)". A single file has no count.
    ///
    /// @param counting true to show "<done> of" in the brackets.
    /// @return the name.
    pub(super) fn label(&self, counting: bool) -> String {
        let tar = if self.tar { ", tar stream" } else { "" };
        let done = self.files_done();
        match &self.request.label {
            RowLabel::One {
                name,
                folder: false,
            } => name.clone(),
            RowLabel::One { name, folder: true } => match self.file_count {
                Some(count) if counting => {
                    format!(
                        "{name}/ ({} of {}{tar})",
                        group_thousands(done),
                        files_text_grouped(count)
                    )
                }
                Some(count) => format!("{name}/ ({}{tar})", files_text_grouped(count)),
                None => format!("{name}/"),
            },
            RowLabel::Files(count) => {
                if counting {
                    format!(
                        "{} ({} of {}{tar})",
                        files_text_grouped(*count),
                        group_thousands(done),
                        group_thousands(*count)
                    )
                } else if self.tar {
                    format!("{} (tar stream)", files_text_grouped(*count))
                } else {
                    files_text_grouped(*count)
                }
            }
        }
    }

    /// The files of the row that are done (finished or skipped). A file of a tar batch counts
    /// when its batch has unpacked.
    ///
    /// @return the number of files done.
    pub(super) fn files_done(&self) -> usize {
        self.tally.done
    }

    /// The number of files of the row and whether it is known: after Checking, also for a
    /// single file, so that the batch counts again while it is checked (a Retry).
    ///
    /// @return (files, known).
    pub(super) fn files_total(&self) -> (usize, bool) {
        let known = self.phase == Phase::Ready;
        match &self.request.label {
            RowLabel::One { folder: false, .. } => (1, known),
            _ => (self.items.len(), known),
        }
    }

    /// The short name for Log lines: "Holiday/", "IMG_1.jpg", "412 files".
    ///
    /// @return the name.
    pub(super) fn short_label(&self) -> String {
        match &self.request.label {
            RowLabel::One {
                name,
                folder: false,
            } => name.clone(),
            RowLabel::One { name, folder: true } => format!("{name}/"),
            RowLabel::Files(count) => files_text(*count),
        }
    }

    /// Tells whether all the row's work is over.
    ///
    /// @return true when every file is finished and the folder steps are done.
    pub(super) fn finished(&self) -> bool {
        self.phase == Phase::Ready
            && self.all_files_finished()
            && self.folders_step == Step::Done
            && self.times_step == Step::Done
            && self.tar_cleanups.is_empty()
            && self.batches.is_empty()
    }

    /// Tells whether any of the row's work runs.
    ///
    /// @return true while a file, folder, time, tar batch or clean-up job runs.
    pub(super) fn running(&self) -> bool {
        matches!(self.folders_step, Step::Running(_))
            || matches!(self.times_step, Step::Running(_))
            || !self.batches.is_empty()
            || self
                .tar_cleanups
                .iter()
                .any(|cleanup| matches!(cleanup, Cleanup::Running(..)))
            || !self.tally.running.is_empty()
    }

    /// The file bytes the running tar batches uploaded so far.
    ///
    /// @return the bytes, 0 without a batch.
    pub(super) fn stream_bytes(&self) -> u64 {
        saturating_sum(
            self.batches
                .iter()
                .map(|batch| batch.progress.load(Ordering::Relaxed)),
        )
    }

    /// Bytes moved so far, restarts included.
    ///
    /// @return the bytes.
    pub(super) fn moved(&self) -> u64 {
        self.moved_finished
            .saturating_add(self.stream_bytes())
            .saturating_add(saturating_sum(
                self.running_items().map(Item::running_bytes),
            ))
    }

    /// The bytes done and in all, for the bar. A file that went on from its part file counts
    /// the bytes that were already there as done.
    ///
    /// @return (done, total).
    pub(super) fn bytes(&self) -> (u64, u64) {
        let mut done = u128::from(self.stream_bytes()) + self.tally.done_bytes;
        for item in self.running_items() {
            let running = item
                .resumed_at()
                .saturating_add(item.running_bytes())
                .min(item.size);
            done += u128::from(running);
        }
        // The sums stop at u64::MAX, as sizes from a server near it may add up past it.
        let total = u64::try_from(self.tally.total_bytes).unwrap_or(u64::MAX);
        let done = u64::try_from(done).unwrap_or(u64::MAX);
        (done.min(total), total)
    }

    /// Thousandths of the row's files that are finished (done, skipped or failed), plus the
    /// parts of running files, of files that wait with a part file, and of running tar batches
    /// (their uploaded share of their files).
    ///
    /// @return the thousandths.
    pub(super) fn files_progress(&self) -> u64 {
        let finished = self.tally.done.saturating_add(self.tally.failed.len());
        let mut progress = u64::try_from(finished)
            .unwrap_or(u64::MAX)
            .saturating_mul(1000)
            .saturating_add(self.tally.parked_thousandths);
        let batch_jobs: HashSet<JobId> = self.batches.iter().map(|batch| batch.job).collect();
        for item in self.running_items() {
            if matches!(item.state, ItemState::Running(job) if batch_jobs.contains(&job)) {
                continue;
            }
            // Until the job has looked at its part file, `resumed_at` is 0: the bytes written by
            // the try that stopped hold the percent up meanwhile.
            let bytes = item
                .resumed_at()
                .saturating_add(item.running_bytes())
                .max(item.written);
            progress = progress.saturating_add(thousandths(bytes, item.size));
        }
        for batch in &self.batches {
            let share = thousandths(batch.progress.load(Ordering::Relaxed), batch.bytes);
            let files = u64::try_from(batch.items.len()).unwrap_or(u64::MAX);
            progress = progress.saturating_add(share.saturating_mul(files));
        }
        progress
    }

    /// The bytes the running files of the row found already there when they went on.
    ///
    /// @return the bytes, 0 when no running file went on from a part file.
    pub(super) fn running_resumed(&self) -> u64 {
        saturating_sum(self.running_items().map(Item::resumed_at))
    }

    /// Tells whether the user can pause the row now.
    ///
    /// @return true while the row is not finished and not paused by the user.
    pub(super) fn can_pause(&self) -> bool {
        !self.finished() && !self.user_paused
    }

    /// Stops the row's running files (they go on from their part files next time) and its
    /// tar batches. A batch whose upload was cut changed nothing in the destination; one cut
    /// while tar unpacked may have left half copies of the files tar named, deleted before the
    /// row goes on (a file tar never named is never touched). A stopped batch's files go again
    /// as a batch (the same-size-and-time rule finds the whole ones).
    ///
    /// @param everything a lost connection: also batches that unpack, folder and time steps
    ///   and clean-ups stop; otherwise (Pause) those finish.
    /// @return the stopped jobs.
    pub(super) fn stop_work(&mut self, everything: bool) -> Vec<JobId> {
        let mut stopped = Vec::new();
        let (cut, kept): (Vec<RunningBatch>, Vec<RunningBatch>) = std::mem::take(&mut self.batches)
            .into_iter()
            .partition(|batch| everything || !batch.unpacking.load(Ordering::Relaxed));
        self.batches = kept;
        for batch in cut {
            stopped.push(batch.job);
            self.moved_finished = self
                .moved_finished
                .saturating_add(batch.progress.load(Ordering::Relaxed));
            let written = self.written_items(&batch.items, &batch.report);
            if batch.unpacking.load(Ordering::Relaxed) && !written.is_empty() {
                let files = self.stream_files(&written);
                self.tar_cleanups.push(Cleanup::Todo(files));
            }
            if self.extra_folders == Step::Running(batch.job) {
                self.extra_folders = Step::Todo;
            }
        }
        if everything {
            if let Step::Running(_) = self.extra_folders {
                self.extra_folders = Step::Todo;
            }
            for cleanup in &mut self.tar_cleanups {
                if let Cleanup::Running(job, files) = cleanup {
                    stopped.push(*job);
                    *cleanup = Cleanup::Todo(std::mem::take(files));
                }
            }
            if let Step::Running(job) = self.folders_step {
                stopped.push(job);
                self.folders_step = Step::Todo;
            }
            if let Step::Running(job) = self.times_step {
                stopped.push(job);
                self.times_step = Step::Todo;
            }
        }
        let unpacking: HashSet<JobId> = self.batches.iter().map(|batch| batch.job).collect();
        let running: Vec<usize> = self.tally.running.iter().copied().collect();
        for item_index in running {
            let job = match self.items.get(item_index).map(|item| &item.state) {
                Some(ItemState::Running(job)) if !unpacking.contains(job) => *job,
                _ => continue,
            };
            if !stopped.contains(&job) {
                stopped.push(job);
            }
            let moved = self.update_item(item_index, stop_item).unwrap_or(0);
            self.moved_finished = self.moved_finished.saturating_add(moved);
        }
        self.samples.clear();
        stopped
    }

    /// The items of a batch tar may have written (named on its output and not refused).
    ///
    /// @param indexes the batch's item indexes.
    /// @param report what tar printed.
    /// @return the item indexes tar may have written, in order.
    pub(super) fn written_items(&self, indexes: &[usize], report: &SharedReport) -> Vec<usize> {
        let written = tar_stream::written_names(report);
        indexes
            .iter()
            .copied()
            .filter(|index| {
                self.items
                    .get(*index)
                    .is_some_and(|item| written.contains(&tar_stream::archive_path(&item.relative)))
            })
            .collect()
    }

    /// The files of a batch on the server, for a clean-up.
    ///
    /// @param indexes the item indexes.
    /// @return one per item: its full remote path, the source size and, for an overwrite, the
    ///   replaced file's size and time.
    pub(super) fn stream_files(&self, indexes: &[usize]) -> Vec<SentFile> {
        indexes
            .iter()
            .filter_map(|index| self.items.get(*index))
            .map(|item| SentFile {
                path: self.folder_of(&item.relative).path_of(&item.name),
                size: item.size,
                modified: item.modified,
                original: if item.overwrite {
                    item.existing
                        .as_ref()
                        .map(|existing| (existing.size, existing.modified))
                } else {
                    None
                },
            })
            .collect()
    }

    /// The new folders some files need (their parents and the parents' parents), in the row's
    /// order, parents first.
    ///
    /// @param indexes the item indexes.
    /// @return the folders.
    pub(super) fn new_folders_of(&self, indexes: &[usize]) -> Vec<StreamFolder> {
        let mut needed: HashSet<&[String]> = HashSet::new();
        for item in indexes.iter().filter_map(|index| self.items.get(*index)) {
            let parent_length = item.relative.len().saturating_sub(1);
            for length in 1..=parent_length {
                if let Some(prefix) = item.relative.get(..length) {
                    needed.insert(prefix);
                }
            }
        }
        self.folders
            .iter()
            .filter(|(relative, _, create)| *create && needed.contains(relative.as_slice()))
            .map(|(relative, modified, _)| StreamFolder {
                relative: relative.clone(),
                modified: *modified,
            })
            .collect()
    }

    /// The new folders a plain batch makes: those its files need, and for the row's first
    /// batch also those no file needs (that batch takes over the row's extra folder step).
    ///
    /// @param items the item indexes of the batch's files.
    /// @param job the batch's job.
    /// @return the folders, in the row's order, parents first.
    pub(super) fn plain_batch_folders(&mut self, items: &[usize], job: JobId) -> Vec<StreamFolder> {
        let needed = self.new_folders_of(items);
        if self.extra_folders != Step::Todo {
            return needed;
        }
        let extra = self.extra_new_folders();
        let chosen: HashSet<&[String]> = needed
            .iter()
            .chain(&extra)
            .map(|folder| folder.relative.as_slice())
            .collect();
        let folders = self
            .folders
            .iter()
            .filter(|(relative, _, _)| chosen.contains(relative.as_slice()))
            .map(|(relative, modified, _)| StreamFolder {
                relative: relative.clone(),
                modified: *modified,
            })
            .collect();
        self.extra_folders = Step::Running(job);
        folders
    }

    /// The new folders no file of the row needs (empty ones, and folders with only such
    /// folders inside), parents first.
    ///
    /// @return the folders.
    pub(super) fn extra_new_folders(&self) -> Vec<StreamFolder> {
        let all: Vec<usize> = (0..self.items.len()).collect();
        let needed: HashSet<Vec<String>> = self
            .new_folders_of(&all)
            .into_iter()
            .map(|folder| folder.relative)
            .collect();
        self.folders
            .iter()
            .filter(|(relative, _, create)| *create && !needed.contains(relative))
            .map(|(relative, modified, _)| StreamFolder {
                relative: relative.clone(),
                modified: *modified,
            })
            .collect()
    }

    /// The new folders the folder step makes over SFTP: all of them for a row without plain
    /// batches, otherwise only those the one-by-one files need (the batches make the rest).
    ///
    /// @return the relative paths, parents first.
    pub(super) fn one_by_one_folders(&self) -> Vec<Vec<String>> {
        if self.tar_step != TarStep::On {
            return self
                .folders
                .iter()
                .filter(|(_, _, create)| *create)
                .map(|(relative, _, _)| relative.clone())
                .collect();
        }
        let one_by_one: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.route == Route::OneByOne)
            .map(|(item_index, _)| item_index)
            .collect();
        self.new_folders_of(&one_by_one)
            .into_iter()
            .map(|folder| folder.relative)
            .collect()
    }

    /// The average speed over the last 3 s.
    ///
    /// @param now the time.
    /// @return bytes per second, 0 without enough samples.
    pub(super) fn speed(&self, now: Instant) -> u64 {
        let Some(&(since, moved_then)) = self.samples.front() else {
            return 0;
        };
        let span = now.saturating_duration_since(since);
        if span < Duration::from_millis(200) {
            return 0;
        }
        let moved = self.moved().saturating_sub(moved_then);
        let millis = u64::try_from(span.as_millis()).unwrap_or(u64::MAX).max(1);
        moved.saturating_mul(1000) / millis
    }

    /// The destination folder of a relative path's parent.
    ///
    /// @param relative the path parts; the last one is left out.
    /// @return the folder.
    pub(super) fn folder_of(&self, relative: &[String]) -> Folder {
        let mut folder = self.request.destination.clone();
        if let Some((_, parents)) = relative.split_last() {
            folder.parts.extend(parents.iter().cloned());
        }
        folder
    }

    /// The compared form of a name in the destination (any case on Windows).
    ///
    /// @param name the name.
    /// @return the key.
    pub(super) fn key(&self, name: &str) -> String {
        match self.request.direction {
            Direction::Upload => name.to_owned(),
            Direction::Download => name.to_lowercase(),
        }
    }
}

/// Stops a running file: it waits again and goes on from its part file next time.
///
/// @param item the file.
/// @return the bytes its try moved (for the speed).
fn stop_item(item: &mut Item) -> u64 {
    let moved = item.running_bytes();
    item.written = item.resumed_at().saturating_add(moved);
    item.state = ItemState::Pending;
    item.recheck = true;
    item.progress = None;
    moved
}
