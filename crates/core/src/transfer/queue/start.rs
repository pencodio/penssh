//! How the queue starts work: choosing the next file, filling a row, the tar decision and
//! starting a batch or a row.

use super::tally::waits_one_by_one;
use super::{
    Arc, AtomicBool, AtomicU64, AtomicUsize, Cleanup, Direction, FileJob, FileTrack, HashSet,
    Instant, Item, ItemState, LogLevel, Phase, Queue, Route, RowId, RowLabel, RunningBatch,
    SharedReport, Step, StreamFile, TarJob, TarStep, Work, batches_text, files_text, format_size,
    saturating_sum, tar_stream,
};

impl Queue {
    /// Says what to start now: the next check (one row at a time, outside the slots), and
    /// files in row order while slots are free, once their batch is counted. Also opens the
    /// next file-exists question.
    ///
    /// @param now the time.
    /// @return the work to start.
    pub fn next_work(&mut self, now: Instant) -> Vec<Work> {
        let mut work = Vec::new();
        if !self.online {
            return work;
        }
        if self.checking.is_none()
            && let Some(row) = self
                .rows
                .iter_mut()
                .find(|row| row.phase == Phase::NeedsCheck && !row.user_paused)
        {
            row.phase = Phase::Checking;
            row.found = Arc::new(AtomicUsize::new(0));
            self.checking = Some(row.id);
            work.push(Work::Check {
                row: row.id,
                request: row.request.clone(),
                found: row.found.clone(),
            });
        }
        self.release_counted();
        let mut free = if self.ready {
            self.parallel.saturating_sub(self.jobs.len())
        } else {
            0
        };
        let mut index = 0;
        while index < self.rows.len() && free > 0 {
            free = self.fill_row(index, free, now, &mut work);
            index += 1;
        }
        self.open_question();
        work
    }

    /// Lets the counted rows start once no row waits for its count (docs/spec.md, "Batches and
    /// the summary"): every row that is not paused by the user has been checked. The tar choice
    /// is made for each of them first, and none starts while a choice waits for the tar probe.
    /// Rows that started before stay started.
    fn release_counted(&mut self) {
        let counting = self
            .rows
            .iter()
            .any(|row| row.phase != Phase::Ready && !row.user_paused);
        if counting {
            return;
        }
        let counted: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.phase == Phase::Ready && !row.released)
            .map(|(index, _)| index)
            .collect();
        let mut decided = true;
        for index in &counted {
            decided &= self.decide_tar(*index);
        }
        if !decided {
            return;
        }
        for index in counted {
            if let Some(row) = self.rows.get_mut(index) {
                row.released = true;
            }
        }
    }

    /// Starts the work of one row while slots are free.
    ///
    /// @param index the row's index.
    /// @param free the free slots.
    /// @param now the time.
    /// @param work where started work goes.
    /// @return the slots still free.
    pub(super) fn fill_row(
        &mut self,
        index: usize,
        mut free: usize,
        now: Instant,
        work: &mut Vec<Work>,
    ) -> usize {
        let Some(row) = self.rows.get(index) else {
            return free;
        };
        if row.phase != Phase::Ready || !row.released || row.ended || row.user_paused {
            return free;
        }
        let row_id = row.id;
        // The half copies of a cut unpack go before anything else of the row.
        if !row.tar_cleanups.is_empty() {
            return self.start_cleanups(index, free, work);
        }
        if !self.decide_tar(index) {
            return free;
        }
        free = self.start_batches(index, free, now, work);
        if free == 0 {
            return 0;
        }
        let Some(row) = self.rows.get(index) else {
            return free;
        };
        if row.folders_step == Step::Todo {
            let folders: Vec<(Vec<String>, String)> = row
                .one_by_one_folders()
                .into_iter()
                .map(|relative| {
                    let mut folder = row.request.destination.clone();
                    folder.parts.extend(relative.iter().cloned());
                    (relative, folder.text())
                })
                .collect();
            let direction = row.request.direction;
            if folders.is_empty() {
                self.set_folders_step(index, Step::Done);
            } else {
                let job = self.new_id();
                self.set_folders_step(index, Step::Running(job));
                self.start_row(index, now);
                self.jobs.insert(job, row_id);
                work.push(Work::Folders {
                    job,
                    row: row_id,
                    direction,
                    folders,
                });
                return free - 1;
            }
        }
        if matches!(
            self.rows.get(index).map(|row| row.folders_step),
            Some(Step::Running(_))
        ) {
            return free;
        }
        let item_count = self.rows.get(index).map_or(0, |row| row.items.len());
        let first = self.rows.get(index).map_or(0, |row| row.first_waiting);
        for item_index in first..item_count {
            if free == 0 {
                return 0;
            }
            let one_by_one = self
                .rows
                .get(index)
                .and_then(|row| row.items.get(item_index))
                .is_some_and(|item| item.route == Route::OneByOne);
            let start = one_by_one && self.prepare_item(index, item_index);
            if start && let Some(file) = self.start_file(index, item_index, row_id) {
                work.push(Work::File(file));
                self.start_row(index, now);
                free -= 1;
            }
            // Nothing before the next item waits to start one by one any more.
            if let Some(row) = self.rows.get_mut(index)
                && row.first_waiting == item_index
                && !row.items.get(item_index).is_some_and(waits_one_by_one)
            {
                row.first_waiting = item_index + 1;
            }
        }
        let Some(row) = self.rows.get(index) else {
            return free;
        };
        // Batches change the times tar gave the folders, so every new folder gets its time at
        // the very end, deepest first.
        if free > 0
            && row.times_step == Step::Todo
            && row.batches.is_empty()
            && row.all_files_finished()
        {
            let times: Vec<(String, i64)> = row
                .folders
                .iter()
                .rev()
                .filter(|(_, modified, create)| *create && modified.is_some_and(|time| time >= 0))
                .filter_map(|(relative, modified, _)| {
                    let mut folder = row.request.destination.clone();
                    folder.parts.extend(relative.iter().cloned());
                    modified.map(|time| (folder.text(), time))
                })
                .collect();
            let direction = row.request.direction;
            if times.is_empty() {
                self.set_times_step(index, Step::Done);
                self.end_row(index, now);
            } else {
                let job = self.new_id();
                self.set_times_step(index, Step::Running(job));
                self.jobs.insert(job, row_id);
                work.push(Work::FolderTimes {
                    job,
                    row: row_id,
                    direction,
                    times,
                });
                free -= 1;
            }
        }
        free
    }

    /// Starts one file of a row on its own.
    ///
    /// @param index the row's index.
    /// @param item_index the file's index.
    /// @param row_id the row's id.
    /// @return the file's job, or None when the file is gone.
    fn start_file(&mut self, index: usize, item_index: usize, row_id: RowId) -> Option<FileJob> {
        let job = self.new_id();
        let row = self.rows.get_mut(index)?;
        let direction = row.request.direction;
        let folder = row.folder_of(&row.items.get(item_index)?.relative).text();
        let progress = Arc::new(AtomicU64::new(0));
        let track = Arc::new(FileTrack::default());
        let (item_progress, item_track) = (progress.clone(), track.clone());
        let start = |item: &mut Item| {
            item.settle_part();
            item.state = ItemState::Running(job);
            item.progress = Some(item_progress);
            item.track = Some(item_track);
            let agreed = if item.overwrite {
                item.existing
                    .as_ref()
                    .map(|existing| (existing.size, existing.modified))
            } else {
                None
            };
            FileJob {
                job,
                row: row_id,
                direction,
                source: item.source.clone(),
                folder,
                name: item.name.clone(),
                size: item.size,
                modified: item.modified,
                overwrite: item.overwrite,
                recheck: item.recheck,
                agreed,
                resume: item.part.clone(),
                progress,
                track,
            }
        };
        let file = row.update_item(item_index, start)?;
        self.jobs.insert(job, row_id);
        self.file_jobs.insert(job, item_index);
        Some(file)
    }

    /// Starts the clean-ups of a row's cut unpacks while slots are free.
    ///
    /// @param index the row's index.
    /// @param free the free slots.
    /// @param work where started work goes.
    /// @return the slots still free.
    pub(super) fn start_cleanups(
        &mut self,
        index: usize,
        mut free: usize,
        work: &mut Vec<Work>,
    ) -> usize {
        let count = self.rows.get(index).map_or(0, |row| row.tar_cleanups.len());
        for position in 0..count {
            if free == 0 {
                break;
            }
            let todo = self
                .rows
                .get(index)
                .and_then(|row| row.tar_cleanups.get(position))
                .is_some_and(|cleanup| matches!(cleanup, Cleanup::Todo(_)));
            if !todo {
                continue;
            }
            let job = self.new_id();
            let Some(row) = self.rows.get_mut(index) else {
                break;
            };
            let row_id = row.id;
            let Some(cleanup) = row.tar_cleanups.get_mut(position) else {
                break;
            };
            let files = match cleanup {
                Cleanup::Todo(files) => std::mem::take(files),
                Cleanup::Running(..) => continue,
            };
            *cleanup = Cleanup::Running(job, files.clone());
            self.jobs.insert(job, row_id);
            work.push(Work::TarCleanup {
                job,
                row: row_id,
                files,
            });
            free -= 1;
        }
        free
    }

    /// Decides once (after each Checking) whether a row's small files go in plain tar batches:
    /// an upload of a folder or of many files with at least [`tar_stream::MIN_FILES`] files of
    /// at most 1 MiB that do not clash, to a server that has tar. A row that used tar before
    /// (a Retry) uses it again for any number of such files. Clashing and big files go one by
    /// one.
    ///
    /// @param index the row's index.
    /// @return false while the row waits for the probe's answer.
    pub(super) fn decide_tar(&mut self, index: usize) -> bool {
        let tar_found = self.tar_found;
        let Some(row) = self.rows.get_mut(index) else {
            return true;
        };
        if row.tar_step != TarStep::Undecided {
            return true;
        }
        let many = matches!(
            row.request.label,
            RowLabel::One { folder: true, .. } | RowLabel::Files(_)
        );
        let candidates: Vec<usize> = row
            .tar_order
            .iter()
            .copied()
            .filter(|item_index| {
                row.items.get(*item_index).is_some_and(|item| {
                    item.state == ItemState::Pending
                        && item.existing.is_none()
                        && !item.recheck
                        && tar_stream::is_small(item.size)
                })
            })
            .collect();
        let enough = tar_stream::enough(candidates.len()) || (row.tar && !candidates.is_empty());
        if row.request.direction != Direction::Upload || !many || !enough {
            row.tar_step = TarStep::Off;
            return true;
        }
        match tar_found {
            None => return false,
            Some(false) => {
                row.tar_step = TarStep::Off;
                return true;
            }
            Some(true) => {}
        }
        for item_index in &candidates {
            if let Some(item) = row.items.get_mut(*item_index) {
                item.route = Route::Batch;
            }
        }
        row.tar = true;
        row.tar_step = TarStep::On;
        row.extra_folders = if row.extra_new_folders().is_empty() {
            Step::Done
        } else {
            Step::Todo
        };
        let sizes: Vec<u64> = candidates
            .iter()
            .filter_map(|item_index| row.items.get(*item_index))
            .map(|item| item.size)
            .collect();
        let line = format!(
            "Upload {} in {} ({}, {})",
            row.short_label(),
            batches_text(tar_stream::count_batches(&sizes)),
            files_text(sizes.len()),
            format_size(saturating_sum(sizes.iter().copied()))
        );
        self.logs.push((LogLevel::Info, line));
        true
    }

    /// Starts a row's tar batches while slots are free: plain ones first, then overwrite
    /// ones, each cut from the waiting files in folder order.
    ///
    /// @param index the row's index.
    /// @param free the free slots.
    /// @param now the time.
    /// @param work where started work goes.
    /// @return the slots still free.
    pub(super) fn start_batches(
        &mut self,
        index: usize,
        mut free: usize,
        now: Instant,
        work: &mut Vec<Work>,
    ) -> usize {
        while free > 0 {
            let Some((items, overwrite)) = self.next_batch(index) else {
                break;
            };
            work.push(self.start_batch(index, &items, overwrite, now));
            free -= 1;
        }
        free
    }

    /// Cuts the next batch of a row: at most [`tar_stream::BATCH_FILES`] waiting files or
    /// [`tar_stream::BATCH_BYTES`], in folder order. When no plain file waits but the empty
    /// folders were not made yet, a batch of only folders.
    ///
    /// @param index the row's index.
    /// @return the item indexes and whether it is an overwrite batch, or None.
    pub(super) fn next_batch(&self, index: usize) -> Option<(Vec<usize>, bool)> {
        let row = self.rows.get(index)?;
        for (route, overwrite) in [(Route::Batch, false), (Route::OverwriteBatch, true)] {
            let mut items = Vec::new();
            let mut bytes: u64 = 0;
            for item_index in &row.tar_order {
                let Some(item) = row.items.get(*item_index) else {
                    continue;
                };
                if item.route != route || item.state != ItemState::Pending {
                    continue;
                }
                if !tar_stream::fits(items.len(), bytes, item.size) {
                    break;
                }
                items.push(*item_index);
                bytes = bytes.saturating_add(item.size);
            }
            if !items.is_empty() {
                return Some((items, overwrite));
            }
        }
        if row.tar_step == TarStep::On && row.extra_folders == Step::Todo {
            return Some((Vec::new(), false));
        }
        None
    }

    /// Starts one tar batch of a row. A plain batch makes the new folders its files need, and
    /// the row's first one also the new folders no file needs.
    ///
    /// @param index the row's index.
    /// @param items the item indexes of the batch's files.
    /// @param overwrite an overwrite batch.
    /// @param now the time.
    /// @return the work.
    pub(super) fn start_batch(
        &mut self,
        index: usize,
        items: &[usize],
        overwrite: bool,
        now: Instant,
    ) -> Work {
        let job = self.new_id();
        let progress = Arc::new(AtomicU64::new(0));
        let unpacking = Arc::new(AtomicBool::new(false));
        let report = SharedReport::default();
        let mut tar_job = TarJob {
            job,
            row: 0,
            destination: String::new(),
            folders: Vec::new(),
            files: Vec::new(),
            sent: Vec::new(),
            existing_folders: Vec::new(),
            overwrite,
            recheck: false,
            progress: progress.clone(),
            unpacking: unpacking.clone(),
            report: report.clone(),
        };
        if let Some(row) = self.rows.get_mut(index) {
            tar_job.row = row.id;
            tar_job.destination = row.request.destination.text();
            if !overwrite {
                tar_job.folders = row.plain_batch_folders(items, job);
            }
            let new_folders: HashSet<Vec<String>> = tar_job
                .folders
                .iter()
                .map(|folder| folder.relative.clone())
                .collect();
            tar_job.recheck = items
                .iter()
                .filter_map(|item_index| row.items.get(*item_index))
                .any(|item| item.recheck);
            let mut existing_folders: Vec<String> = Vec::new();
            for item in items
                .iter()
                .filter_map(|item_index| row.items.get(*item_index))
            {
                tar_job.files.push(StreamFile {
                    relative: item.relative.clone(),
                    source: item.source.clone(),
                    size: item.size,
                    modified: item.modified,
                    mode: if overwrite {
                        item.existing.as_ref().and_then(|entry| entry.permissions)
                    } else {
                        None
                    },
                });
                let parent: Vec<String> = item
                    .relative
                    .split_last()
                    .map(|(_, parent)| parent.to_vec())
                    .unwrap_or_default();
                // A new folder needs no listing, unless a cut unpack may have filled it.
                let list = tar_job.recheck || (!overwrite && !new_folders.contains(&parent));
                if list {
                    let folder = row.folder_of(&item.relative).text();
                    if !existing_folders.contains(&folder) {
                        existing_folders.push(folder);
                    }
                }
            }
            tar_job.existing_folders = existing_folders;
            tar_job.sent = row.stream_files(items);
            for item_index in items {
                row.update_item(*item_index, |item| {
                    item.state = ItemState::Running(job);
                    item.progress = None;
                });
            }
            row.tar = true;
            let bytes = saturating_sum(tar_job.files.iter().map(|file| file.size));
            row.batches.push(RunningBatch {
                job,
                items: items.to_vec(),
                bytes,
                progress,
                unpacking,
                report,
            });
            self.jobs.insert(job, row.id);
        }
        self.start_row(index, now);
        Work::Tar(tar_job)
    }

    /// The index of a row.
    ///
    /// @param row the row's id.
    /// @return the index, or None when the row is gone.
    pub(super) fn index_of(&self, row: RowId) -> Option<usize> {
        // Rows keep the order of their ids: a new row always gets the next id at the end.
        self.rows
            .binary_search_by_key(&row, |candidate| candidate.id)
            .ok()
    }

    /// Sets a row's folder step.
    ///
    /// @param index the row's index.
    /// @param step the step.
    pub(super) fn set_folders_step(&mut self, index: usize, step: Step) {
        if let Some(row) = self.rows.get_mut(index) {
            row.folders_step = step;
        }
    }

    /// Sets a row's folder-times step.
    ///
    /// @param index the row's index.
    /// @param step the step.
    pub(super) fn set_times_step(&mut self, index: usize, step: Step) {
        if let Some(row) = self.rows.get_mut(index) {
            row.times_step = step;
        }
    }

    /// Notes when a row's first work started.
    ///
    /// @param index the row's index.
    /// @param now the time.
    pub(super) fn start_row(&mut self, index: usize, now: Instant) {
        if let Some(row) = self.rows.get_mut(index)
            && row.started.is_none()
        {
            row.started = Some(now);
        }
    }
}
