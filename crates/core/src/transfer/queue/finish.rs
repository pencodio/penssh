//! How the queue ends a step: the answers of the file check, a finished file, folder or tar
//! batch, and the clean-up that follows.

use super::{
    Cleanup, DestEntry, Direction, Duration, FileOutcome, HashMap, HashSet, Instant, Item,
    ItemState, JobId, LogLevel, Ordering, Phase, Planned, Queue, Route, RowId, RowLabel, Step,
    StreamEnd, TarOutcome, TarStep, conflict, failure_note, folder_order, format_duration,
    format_size, format_speed, resume, same_size_and_time, tar_stream,
};

impl Queue {
    /// Logs the end of a row once all its work is over.
    ///
    /// @param index the row's index.
    /// @param now the time.
    pub(super) fn end_row(&mut self, index: usize, now: Instant) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if !row.finished() || row.ended {
            return;
        }
        row.ended = true;
        row.samples.clear();
        let name = row.short_label();
        if let Some(note) = failure_note(row) {
            self.logs
                .push((LogLevel::Warning, format!("Failed {name}: {note}")));
            return;
        }
        let elapsed = row.started.map_or(Duration::ZERO, |started| {
            now.saturating_duration_since(started)
        });
        let (_, total) = row.bytes();
        let millis = u64::try_from(elapsed.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        // Bytes that were already there before a file went on are not counted in the speed.
        let sent = total.saturating_sub(row.resumed_bytes);
        let speed = sent.saturating_mul(1000) / millis;
        let resumed = if row.resumed_bytes > 0 {
            format!(" (resumed at {})", format_size(row.resumed_bytes))
        } else {
            String::new()
        };
        self.logs.push((
            LogLevel::Info,
            format!(
                "Done {name} in {} ({}){resumed}",
                format_duration(elapsed),
                format_speed(speed)
            ),
        ));
    }

    /// The Checking of a row ended.
    ///
    /// @param row the row.
    /// @param planned its files and folders, or why the whole source could not be read.
    /// @param skipped Log lines for skipped links.
    /// @param folder whether the picked entry turned out to be a folder (None: unknown).
    /// @param now the time.
    pub fn checked(
        &mut self,
        row: RowId,
        planned: Planned,
        skipped: Vec<String>,
        folder: Option<bool>,
        now: Instant,
    ) {
        if self.checking == Some(row) {
            self.checking = None;
        }
        for line in skipped {
            self.logs.push((LogLevel::Info, line));
        }
        let Some(index) = self.index_of(row) else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if row.phase != Phase::Checking {
            return;
        }
        if let (Some(is_folder), RowLabel::One { folder, .. }) = (folder, &mut row.request.label) {
            *folder = is_folder;
        }
        let again = !row.items.is_empty() || row.restored;
        let mut before = std::mem::take(&mut row.carried);
        before.extend(
            row.items
                .iter()
                .map(|item| (item.relative.clone(), item.carried())),
        );
        let direction = row.request.direction;
        let key = |name: &str| match direction {
            Direction::Upload => name.to_owned(),
            Direction::Download => name.to_lowercase(),
        };
        row.taken = planned
            .taken
            .iter()
            .map(|(folder, names)| (folder.clone(), names.iter().map(|name| key(name)).collect()))
            .collect();
        row.folders = planned
            .folders
            .iter()
            .map(|folder| (folder.relative.clone(), folder.modified, folder.create))
            .collect();
        let mut dropped = Vec::new();
        row.items = planned
            .files
            .into_iter()
            .map(|file| {
                let name = file.relative.last().cloned().unwrap_or_default();
                let mut state = match &file.failed {
                    Some(reason) => ItemState::Failed(reason.clone()),
                    None => ItemState::Pending,
                };
                let carried = before.get(&file.relative);
                if let Some(finished) = carried.and_then(|carried| carried.finished.clone()) {
                    state = finished;
                } else if again
                    && state == ItemState::Pending
                    && file.existing.as_ref().is_some_and(|existing| {
                        same_size_and_time(file.size, file.modified, existing)
                    })
                {
                    state = ItemState::Done;
                }
                let mut item = Item {
                    resolved: file.existing.is_none(),
                    relative: file.relative,
                    source: file.source,
                    size: file.size,
                    modified: file.modified,
                    existing: file.existing,
                    overwrite: false,
                    name,
                    recheck: false,
                    state,
                    progress: None,
                    route: Route::OneByOne,
                    part: carried.and_then(|carried| carried.part.clone()),
                    written: carried.map_or(0, |carried| carried.written),
                    track: None,
                    ask_again: false,
                };
                // An answer given before holds while the destination is as it was then.
                if let Some(answer) = carried.and_then(|carried| carried.answer.as_ref())
                    && let Some(now) = &item.existing
                    && same_size_and_time(answer.existing.size, answer.existing.modified, now)
                {
                    item.resolved = true;
                    item.overwrite = answer.overwrite;
                    if item.name != answer.name {
                        // Keep both: the row claims its other name again.
                        let parent: Vec<String> = item
                            .relative
                            .split_last()
                            .map(|(_, parent)| parent.to_vec())
                            .unwrap_or_default();
                        row.taken
                            .entry(parent)
                            .or_default()
                            .insert(key(&answer.name));
                        item.name = answer.name.clone();
                    }
                }
                if item.finished()
                    && let Some(part) = item.part.take()
                {
                    dropped.push((direction, part));
                }
                item
            })
            .collect();
        self.dropped_parts.extend(dropped);
        row.file_count = Some(row.items.len());
        row.phase = Phase::Ready;
        row.folders_step = Step::Todo;
        row.times_step = Step::Todo;
        row.tar_step = TarStep::Undecided;
        row.tar_order = folder_order(&row.items);
        row.extra_folders = Step::Done;
        let failures: Vec<String> = row
            .items
            .iter()
            .filter_map(|item| match &item.state {
                ItemState::Failed(reason) => Some(format!(
                    "{}: {reason}",
                    if item.source.is_empty() {
                        row.folder_of(&item.relative).path_of(&item.name)
                    } else {
                        item.source.clone()
                    }
                )),
                _ => None,
            })
            .collect();
        for line in failures {
            self.logs.push((LogLevel::Error, line));
        }
        self.end_row(index, now);
    }

    /// The Checking of a row failed as a whole.
    ///
    /// @param row the row.
    /// @param reason why.
    /// @param now the time.
    pub fn check_failed(&mut self, row: RowId, reason: &str, now: Instant) {
        let Some(found) = self.rows.iter().find(|candidate| candidate.id == row) else {
            return;
        };
        let planned = Planned {
            files: vec![conflict::PlannedFile {
                relative: vec![found.short_label()],
                source: found.request.destination.text(),
                size: 0,
                modified: None,
                existing: None,
                failed: Some(reason.to_owned()),
            }],
            ..Planned::default()
        };
        self.checked(row, planned, Vec::new(), None, now);
    }

    /// A file job ended.
    ///
    /// @param job the job.
    /// @param outcome how it ended.
    /// @param now the time.
    pub fn file_finished(&mut self, job: JobId, outcome: FileOutcome, now: Instant) {
        let Some(row_id) = self.jobs.remove(&job) else {
            return;
        };
        let Some(index) = self.index_of(row_id) else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        let Some(item) = row
            .items
            .iter_mut()
            .find(|item| item.state == ItemState::Running(job))
        else {
            return;
        };
        let moved = item.running_bytes();
        let resumed_at = item.resumed_at();
        let mismatch = item
            .track
            .as_ref()
            .is_some_and(|track| track.take_mismatch());
        item.progress = None;
        let mut failure = None;
        let mismatch_name = mismatch.then(|| item.name.clone());
        match outcome {
            FileOutcome::Done | FileOutcome::AlreadyThere => {
                item.state = ItemState::Done;
                // The part file got the real name, or an earlier one was deleted.
                item.track = None;
                item.part = None;
                item.written = 0;
                row.resumed_bytes = row.resumed_bytes.saturating_add(resumed_at);
            }
            FileOutcome::Exists(entry) => {
                // An answer given for another file there is asked again.
                item.ask_again = item.resolved && item.existing.is_some();
                item.existing = Some(entry);
                item.resolved = false;
                item.overwrite = false;
                item.recheck = false;
                item.state = ItemState::Pending;
            }
            FileOutcome::Failed(reason) => {
                item.written = resumed_at.saturating_add(moved);
                // The part file stays for Retry.
                failure = Some(format!("{}: {reason}", item.source));
                item.state = ItemState::Failed(reason);
            }
            FileOutcome::Cancelled => {
                item.written = resumed_at.saturating_add(moved);
                item.state = ItemState::Pending;
                item.recheck = true;
            }
        }
        row.moved_finished = row.moved_finished.saturating_add(moved);
        if let Some(name) = mismatch_name {
            self.logs
                .push((LogLevel::Warning, resume::mismatch_line(&name)));
        }
        if let Some(line) = failure {
            self.logs.push((LogLevel::Error, line));
        }
        self.end_row(index, now);
    }

    /// A folder job ended: files under folders that could not be made fail.
    ///
    /// @param job the job.
    /// @param failures (relative path, reason) of the folders that could not be made.
    /// @param now the time.
    pub fn folders_made(&mut self, job: JobId, failures: Vec<(Vec<String>, String)>, now: Instant) {
        let Some(row_id) = self.jobs.remove(&job) else {
            return;
        };
        let Some(index) = self.index_of(row_id) else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        row.folders_step = Step::Done;
        let mut lines = Vec::new();
        for (folder, reason) in &failures {
            lines.push(format!(
                "{}: {reason}",
                row.folder_of(&[folder.clone(), vec![String::new()]].concat())
                    .text()
            ));
            for item in &mut row.items {
                if item.relative.starts_with(folder) && !item.finished() {
                    item.state = ItemState::Failed(reason.clone());
                }
            }
        }
        for line in lines {
            self.logs.push((LogLevel::Error, line));
        }
        self.end_row(index, now);
    }

    /// A folder-times job ended (a time that could not be set is only logged).
    ///
    /// @param job the job.
    /// @param now the time.
    pub fn times_set(&mut self, job: JobId, now: Instant) {
        let Some(row_id) = self.jobs.remove(&job) else {
            return;
        };
        let Some(index) = self.index_of(row_id) else {
            return;
        };
        self.set_times_step(index, Step::Done);
        self.end_row(index, now);
    }

    /// A tar batch ended. Its files are done when tar exited with 0; when the batch failed,
    /// the whole files are done and the others fail with the batch's reason (Retry sends them
    /// again as batches), or wait for the clean-up when it could not run. Files that appeared
    /// since Checking go through the dialog.
    ///
    /// @param job the batch's job.
    /// @param outcome how it ended.
    /// @param now the time.
    /// @return false when the job or its row is gone (cancelled, or stopped by a disconnect).
    pub fn tar_finished(&mut self, job: JobId, outcome: TarOutcome, now: Instant) -> bool {
        let Some(row_id) = self.jobs.remove(&job) else {
            return false;
        };
        let Some(index) = self.index_of(row_id) else {
            return false;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return false;
        };
        let Some(position) = row.batches.iter().position(|batch| batch.job == job) else {
            return false;
        };
        let batch = row.batches.remove(position);
        let moved = batch.progress.load(Ordering::Relaxed);
        row.moved_finished = row.moved_finished.saturating_add(moved);
        let clashes: HashMap<usize, DestEntry> = outcome.clashes.into_iter().collect();
        let already: HashSet<usize> = outcome.already.into_iter().collect();
        let unreadable: HashMap<usize, String> = outcome.unreadable.into_iter().collect();
        let reason = match &outcome.end {
            StreamEnd::Finished => None,
            StreamEnd::Failed(reason) => Some(reason.clone()),
            StreamEnd::Stopped => Some(tar_stream::stopped_text("it was stopped")),
        };
        if row.extra_folders == Step::Running(job) {
            // Not tried again after a failure: the row fails, and Retry checks it again.
            row.extra_folders = Step::Done;
        }
        let mut lines = Vec::new();
        let mut not_cleaned = Vec::new();
        for (position, item_index) in batch.items.iter().enumerate() {
            let Some(item) = row.items.get_mut(*item_index) else {
                continue;
            };
            if item.state != ItemState::Running(job) {
                continue;
            }
            if already.contains(&position) {
                item.state = ItemState::Done;
                continue;
            }
            if let Some(entry) = clashes.get(&position) {
                if entry.folder {
                    lines.push(format!("{}: {}", item.source, conflict::FOLDER_EXISTS));
                    item.state = ItemState::Failed(conflict::FOLDER_EXISTS.to_owned());
                } else {
                    item.existing = Some(entry.clone());
                    item.resolved = false;
                    item.overwrite = false;
                    item.recheck = false;
                    item.route = Route::OneByOne;
                    item.state = ItemState::Pending;
                }
                continue;
            }
            if let Some(failure) = unreadable.get(&position) {
                lines.push(format!("{}: {failure}", item.source));
                item.state = ItemState::Failed(failure.clone());
                continue;
            }
            item.state = match (&reason, &outcome.whole) {
                (None, _) => ItemState::Done,
                (Some(_), Some(whole)) if whole.contains(&position) => ItemState::Done,
                (Some(reason), Some(_)) => ItemState::Failed(reason.clone()),
                (Some(_), None) => {
                    item.recheck = true;
                    not_cleaned.push(*item_index);
                    ItemState::Pending
                }
            };
        }
        let not_cleaned = row.written_items(&not_cleaned, &batch.report);
        if !not_cleaned.is_empty() {
            let files = row.stream_files(&not_cleaned);
            row.tar_cleanups.push(Cleanup::Todo(files));
        }
        if let Some(reason) = reason {
            let name = row.short_label();
            self.logs.push((
                LogLevel::Error,
                format!("Failed a tar batch of {name}: {reason}"),
            ));
        }
        for line in lines {
            self.logs.push((LogLevel::Error, line));
        }
        self.end_row(index, now);
        true
    }

    /// The clean-up of a cut unpack ended.
    ///
    /// @param job the clean-up's job.
    /// @param done false when the server could not be reached (it runs again).
    /// @param now the time.
    pub fn tar_cleaned(&mut self, job: JobId, done: bool, now: Instant) {
        let Some(row_id) = self.jobs.remove(&job) else {
            return;
        };
        let Some(index) = self.index_of(row_id) else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if let Some(position) = row
            .tar_cleanups
            .iter()
            .position(|cleanup| matches!(cleanup, Cleanup::Running(running, _) if *running == job))
        {
            if done {
                row.tar_cleanups.remove(position);
            } else if let Some(cleanup) = row.tar_cleanups.get_mut(position)
                && let Cleanup::Running(_, files) = cleanup
            {
                *cleanup = Cleanup::Todo(std::mem::take(files));
            }
        }
        self.end_row(index, now);
    }
}
