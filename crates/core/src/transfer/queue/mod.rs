//! The transfer queue of one SFTP window (docs/spec.md, Milestone 7, "Queue rows"): rows in the
//! order the user picked them, their files, the parallel limit, Checking one row at a time,
//! the file-exists question, pause on disconnect, pause and resume by the user (Milestone 9),
//! Cancel, Retry and Clear finished, and the text the Queue tab shows.
//!
//! A file that stops for any reason but Cancel keeps its part file: the queue records it on the
//! file (from the try's [`FileTrack`]) and hands it to the next try, which goes on from it when
//! it still matches (`transfer::resume`). Cancel and a Skip answer hand the recorded part files
//! to the window to delete ([`Queue::take_dropped_parts`]).
//!
//! The queue does no I/O. [`Queue::next_work`] says what to start; the window's task runs it and
//! reports back with [`Queue::checked`], [`Queue::file_finished`], [`Queue::folders_made`] and
//! [`Queue::times_set`]. Times come in as arguments, so tests use a fake clock.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::Direction;
use super::conflict::{self, ClashAnswer, DestEntry, Planned, same_size_and_time};
use super::journal::{self, JournalAnswer, JournalFile, JournalRow};
use super::resume::{self, FileTrack, PartFile};
use super::tar_stream::{self, SentFile, SharedReport, StreamEnd, StreamFile, StreamFolder};
use crate::sftp::Folder;
use crate::ssh::LogLevel;

mod clash;
mod finish;
mod journal_side;
mod row;
mod start;
mod view;
pub use types::*;
pub use view::*;
mod types;

/// The speed is the average over this long.
const SPEED_WINDOW: Duration = Duration::from_secs(3);

/// What became of a file of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ItemState {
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
struct Item {
    relative: Vec<String>,
    source: String,
    size: u64,
    modified: Option<i64>,
    existing: Option<DestEntry>,
    /// The clash has an answer (or there is none).
    resolved: bool,
    overwrite: bool,
    /// The destination name (another one after Keep both).
    name: String,
    recheck: bool,
    state: ItemState,
    progress: Option<Arc<AtomicU64>>,
    route: Route,
    /// The part file an earlier try left (see [`Item::recorded_part`]).
    part: Option<PartFile>,
    /// What the last try found out; kept after it stops, since a stopping job may still make
    /// its part file.
    track: Option<Arc<FileTrack>>,
    /// The bytes known to be in the part file, from the last try that stopped.
    written: u64,
    /// The destination changed since the answer: the dialog asks again, also with "do the
    /// same" on.
    ask_again: bool,
}

/// How a file of a row is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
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
    fn finished(&self) -> bool {
        matches!(
            self.state,
            ItemState::Done | ItemState::Skipped | ItemState::Failed(_)
        )
    }

    /// The bytes the running job wrote so far itself (for the speed).
    ///
    /// @return the bytes.
    fn running_bytes(&self) -> u64 {
        self.progress
            .as_ref()
            .map_or(0, |progress| progress.load(Ordering::Relaxed))
    }

    /// Where the running job went on from (0 when it started from the beginning).
    ///
    /// @return the bytes that were already there.
    fn resumed_at(&self) -> u64 {
        match (&self.state, &self.track) {
            (ItemState::Running(_), Some(track)) => track.resumed_at(),
            _ => 0,
        }
    }

    /// The part file the next try goes on from: the one the last try wrote, or the one
    /// recorded before it.
    ///
    /// @return the part file, or None.
    fn recorded_part(&self) -> Option<PartFile> {
        self.track
            .as_ref()
            .and_then(|track| track.part())
            .or_else(|| self.part.clone())
    }

    /// Moves what the last try found out into the record, before a new try starts or the
    /// part file is handed over.
    fn settle_part(&mut self) {
        self.part = self.recorded_part();
        self.track = None;
    }

    /// What the item keeps for the next check: its end (done or skipped), its part file and the
    /// answer given for it.
    ///
    /// @return the kept facts.
    fn carried(&self) -> Carried {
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
}

/// What a file of a row keeps when the row is checked again (Retry, or a row taken back from a
/// journal): its end, its part file and the answer given for it.
#[derive(Debug, Clone)]
struct Carried {
    /// Done or Skipped.
    finished: Option<ItemState>,
    part: Option<PartFile>,
    /// The bytes known to be in the part file.
    written: u64,
    answer: Option<Answered>,
    /// The source's size and modified time (for the journal).
    facts: (u64, Option<i64>),
}

/// A file-exists answer given for a file.
#[derive(Debug, Clone)]
struct Answered {
    /// The destination file the answer was given for.
    existing: DestEntry,
    overwrite: bool,
    /// The destination name (another one after Keep both).
    name: String,
}

/// Where a row is before its files go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waits for its turn to be checked.
    NeedsCheck,
    Checking,
    /// Checked: its files go.
    Ready,
}

/// A step of a row that runs once (folders, folder times).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Todo,
    Running(JobId),
    Done,
}

/// Whether a row's small files go in tar batches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TarStep {
    /// Decided when the row's files are first started.
    Undecided,
    /// No plain batches: the files go one by one (an overwrite batch may still come).
    Off,
    /// The small files without a clash go in plain batches.
    On,
}

/// A tar batch that runs.
#[derive(Debug, Clone)]
struct RunningBatch {
    job: JobId,
    /// The item indexes of its files, in the job's order.
    items: Vec<usize>,
    /// The file bytes uploaded so far.
    progress: Arc<AtomicU64>,
    /// tar unpacks it now.
    unpacking: Arc<AtomicBool>,
    /// What tar prints while it unpacks.
    report: SharedReport,
}

/// Deleting the half copies of a batch whose unpack was cut by a lost connection.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Cleanup {
    Todo(Vec<SentFile>),
    Running(JobId, Vec<SentFile>),
}

/// A row of the queue.
#[derive(Debug, Clone)]
struct Row {
    id: RowId,
    request: RowRequest,
    phase: Phase,
    /// Was checking or running when the connection was lost.
    paused: bool,
    /// Paused by the user (Pause, Pause all, or the window closing): nothing of the row
    /// starts until Resume, also after a reconnect.
    user_paused: bool,
    /// The bytes that were already there when the row's finished files went on from their
    /// part files, for the row's Log line.
    resumed_bytes: u64,
    /// Taken back from a journal: the check counts files already in place as done.
    restored: bool,
    /// Taken back and not resumed yet: the bytes its part files hold (the note "interrupted").
    interrupted: Option<u64>,
    /// What its files keep for the next check (a row taken back from a journal).
    carried: HashMap<Vec<String>, Carried>,
    items: Vec<Item>,
    /// (relative path, modified time, create) of the row's folders.
    folders: Vec<(Vec<String>, Option<i64>, bool)>,
    folders_step: Step,
    times_step: Step,
    /// The names in each destination folder (compared form), with those this row claimed.
    taken: HashMap<Vec<String>, HashSet<String>>,
    /// "Do the same for the other files".
    same_answer: Option<ClashAnswer>,
    /// Known after Checking.
    file_count: Option<usize>,
    /// Sent with tar batches (the name says "tar stream").
    tar: bool,
    tar_step: TarStep,
    /// The item indexes with the files of one folder together, in folder order: the order
    /// batches take them in.
    tar_order: Vec<usize>,
    batches: Vec<RunningBatch>,
    tar_cleanups: Vec<Cleanup>,
    /// The new folders no file needs (empty ones), made by the row's first plain batch.
    extra_folders: Step,
    /// Bytes moved by finished jobs (for the speed; restarts count again).
    moved_finished: u64,
    samples: VecDeque<(Instant, u64)>,
    started: Option<Instant>,
    ended: bool,
}

/// The transfer queue of one window.
#[derive(Debug)]
pub struct Queue {
    parallel: usize,
    rows: Vec<Row>,
    next_id: u64,
    online: bool,
    /// The row being checked.
    checking: Option<RowId>,
    /// The open question: (serial, row, item index).
    question: Option<(u64, RowId, usize)>,
    question_serial: u64,
    /// The last answer, suggested in the next question.
    last_answer: ClashAnswer,
    /// Running jobs and their rows.
    jobs: HashMap<JobId, RowId>,
    logs: Vec<(LogLevel, String)>,
    /// Whether the server has tar: None until the probe answers.
    tar_found: Option<bool>,
    /// Half copies of cancelled rows' tar batches that still need their clean-up.
    cleanups: Vec<Vec<SentFile>>,
    /// Part files no try goes on from any more (Cancel, a Skip answer), for the window to
    /// delete.
    dropped_parts: Vec<(Direction, PartFile)>,
    /// The server is ready for transfers (its temp folder was looked at); until then only
    /// Checking runs.
    ready: bool,
}

impl Queue {
    /// An empty queue.
    ///
    /// @param parallel at most this many files run at once (1 to 8).
    /// @return the queue, offline until [`Queue::set_online`].
    pub fn new(parallel: usize) -> Queue {
        Queue {
            parallel: parallel.max(1),
            rows: Vec::new(),
            next_id: 0,
            online: false,
            checking: None,
            question: None,
            question_serial: 0,
            last_answer: ClashAnswer::OverwriteIfNewer,
            jobs: HashMap::new(),
            logs: Vec::new(),
            tar_found: None,
            cleanups: Vec::new(),
            dropped_parts: Vec::new(),
            ready: true,
        }
    }

    /// The probe of the connection answered (or a new connection has not probed yet).
    ///
    /// @param found whether the server has tar; None while the probe runs.
    pub fn set_tar_found(&mut self, found: Option<bool>) {
        self.tar_found = found;
    }

    /// Holds transfers back until the server is ready (Checking still runs).
    ///
    /// @param ready false right after connecting, true once the server temp folder was looked
    ///   at.
    pub fn set_ready(&mut self, ready: bool) {
        self.ready = ready;
    }

    /// Takes the half copies of cancelled rows' tar batches that the window must still delete
    /// (see [`tar_stream::clean_up`]).
    ///
    /// @return the files per batch.
    pub fn take_cleanups(&mut self) -> Vec<Vec<SentFile>> {
        std::mem::take(&mut self.cleanups)
    }

    /// Tells whether a row is still in the queue.
    ///
    /// @param row the row.
    /// @return true when it is.
    pub fn has_row(&self, row: RowId) -> bool {
        self.index_of(row).is_some()
    }

    /// Takes a new id.
    ///
    /// @return the id.
    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Takes a new id for a row the queue does not hold (a file opened for editing), so all
    /// rows of the Queue tab keep the order they were picked in.
    ///
    /// @return the id.
    pub fn new_row_id(&mut self) -> RowId {
        self.new_id()
    }

    /// The number of rows.
    ///
    /// @return the count.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Tells whether the queue has no rows.
    ///
    /// @return true when empty.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The number of jobs that run (files, folders, times).
    ///
    /// @return the count.
    pub fn running_jobs(&self) -> usize {
        self.jobs.len()
    }

    /// Tells whether anything is left to do or runs.
    ///
    /// @return true while a row is not finished.
    pub fn active(&self) -> bool {
        self.rows.iter().any(|row| !row.finished())
    }

    /// Takes the Log lines written since the last call.
    ///
    /// @return the lines.
    pub fn take_logs(&mut self) -> Vec<(LogLevel, String)> {
        std::mem::take(&mut self.logs)
    }

    /// Adds a row at the end.
    ///
    /// @param request what the user picked.
    /// @return the row's id.
    pub fn add(&mut self, request: RowRequest) -> RowId {
        let id = self.new_id();
        let file_count = match request.label {
            RowLabel::Files(count) => Some(count),
            RowLabel::One { .. } => None,
        };
        self.rows.push(Row {
            id,
            request,
            phase: Phase::NeedsCheck,
            paused: false,
            user_paused: false,
            resumed_bytes: 0,
            restored: false,
            interrupted: None,
            carried: HashMap::new(),
            items: Vec::new(),
            folders: Vec::new(),
            folders_step: Step::Todo,
            times_step: Step::Todo,
            taken: HashMap::new(),
            same_answer: None,
            file_count,
            tar: false,
            tar_step: TarStep::Undecided,
            tar_order: Vec::new(),
            batches: Vec::new(),
            tar_cleanups: Vec::new(),
            extra_folders: Step::Done,
            moved_finished: 0,
            samples: VecDeque::new(),
            started: None,
            ended: false,
        });
        id
    }

    /// The connection came up or went down. Going down pauses Checking and Running rows and
    /// stops all their work; running files go on from their part files later. Rows the user
    /// paused stay paused after the connection comes back.
    ///
    /// @param online true when connected.
    /// @return the jobs to stop, and whether the check that runs must stop.
    pub fn set_online(&mut self, online: bool) -> (Vec<JobId>, bool) {
        self.online = online;
        if online {
            for row in &mut self.rows {
                row.paused = false;
            }
            return (Vec::new(), false);
        }
        let stopped: Vec<JobId> = self.jobs.keys().copied().collect();
        self.jobs.clear();
        let stop_check = self.checking.take().is_some();
        for row in &mut self.rows {
            if row.running() {
                row.paused = true;
            }
            row.stop_work(true);
            if row.phase == Phase::Checking {
                row.phase = Phase::NeedsCheck;
                row.paused = true;
            }
        }
        (stopped, stop_check)
    }

    /// Pause on a row: its files stop and keep their part files, a tar batch that uploads
    /// stops (it is sent again whole), one that unpacks finishes; a check stops and runs again
    /// on Resume; an open question closes and comes back on Resume. Its slots go to the next
    /// rows.
    ///
    /// @param row the row.
    /// @return the jobs to stop and whether the check that runs must stop; None when the row
    ///   is gone, finished or paused already.
    pub fn pause(&mut self, row: RowId) -> Option<(Vec<JobId>, bool)> {
        let index = self.index_of(row)?;
        let found = self.rows.get_mut(index)?;
        if !found.can_pause() {
            return None;
        }
        found.user_paused = true;
        let stopped = found.stop_work(false);
        let mut stop_check = false;
        if found.phase == Phase::Checking {
            found.phase = Phase::NeedsCheck;
            stop_check = self.checking == Some(row);
        }
        for item in &mut found.items {
            if item.state == ItemState::NeedsAnswer {
                item.state = ItemState::Pending;
            }
        }
        let name = found.short_label();
        for job in &stopped {
            self.jobs.remove(job);
        }
        if stop_check {
            self.checking = None;
        }
        if self.question.is_some_and(|(_, owner, _)| owner == row) {
            self.question = None;
        }
        self.logs.push((LogLevel::Info, format!("Paused {name}")));
        Some((stopped, stop_check))
    }

    /// Resume on a row the user paused: it goes back to Waiting at its place in the queue.
    ///
    /// @param row the row.
    /// @return true when the row was paused by the user.
    pub fn resume(&mut self, row: RowId) -> bool {
        let Some(found) = self.rows.iter_mut().find(|candidate| candidate.id == row) else {
            return false;
        };
        if !found.user_paused {
            return false;
        }
        found.user_paused = false;
        found.interrupted = None;
        let line = format!("Resumed {}", found.short_label());
        self.logs.push((LogLevel::Info, line));
        true
    }

    /// Pause all: pauses every row that can be paused (also when the window closes, so the
    /// rows can be resumed later).
    ///
    /// @return the jobs to stop, and whether the check that runs must stop.
    pub fn pause_all(&mut self) -> (Vec<JobId>, bool) {
        let rows: Vec<RowId> = self
            .rows
            .iter()
            .filter(|row| row.can_pause())
            .map(|row| row.id)
            .collect();
        let mut stopped = Vec::new();
        let mut stop_check = false;
        for row in rows {
            if let Some((jobs, check)) = self.pause(row) {
                stopped.extend(jobs);
                stop_check |= check;
            }
        }
        (stopped, stop_check)
    }

    /// Resume all: every row the user paused goes back to Waiting.
    pub fn resume_all(&mut self) {
        let rows: Vec<RowId> = self
            .rows
            .iter()
            .filter(|row| row.user_paused)
            .map(|row| row.id)
            .collect();
        for row in rows {
            self.resume(row);
        }
    }

    /// The part files the queue's unfinished files would go on from (for the journal, and for
    /// Discard).
    ///
    /// @return (row, direction, part file) in row order.
    pub fn recorded_parts(&self) -> Vec<(RowId, Direction, PartFile)> {
        let mut parts = Vec::new();
        for row in &self.rows {
            for item in &row.items {
                if let Some(part) = item.recorded_part() {
                    parts.push((row.id, row.request.direction, part));
                }
            }
        }
        parts
    }

    /// Takes the part files no try goes on from any more (Cancel, a Skip answer); the window
    /// deletes them (a remote one when connected).
    ///
    /// @return (direction, part file).
    pub fn take_dropped_parts(&mut self) -> Vec<(Direction, PartFile)> {
        std::mem::take(&mut self.dropped_parts)
    }

    /// Changes the parallel limit (it applies to the next files started).
    ///
    /// @param parallel 1 to 8.
    pub fn set_parallel(&mut self, parallel: usize) {
        self.parallel = parallel.max(1);
    }

    /// Cancel: stops the row's work and removes it; its part files go. Finished files stay.
    ///
    /// @param row the row.
    /// @return the jobs to stop, and whether the check that runs must stop; None when the row
    ///   is gone.
    pub fn cancel(&mut self, row: RowId) -> Option<(Vec<JobId>, bool)> {
        let index = self.index_of(row)?;
        let removed = self.rows.remove(index);
        // Part files go: a running file deletes its own when it stops, the window deletes the
        // ones stopped files left.
        for item in &removed.items {
            if let Some(part) = item.recorded_part() {
                self.dropped_parts.push((removed.request.direction, part));
            }
        }
        // A running batch deletes its own archive (or half copies) when it stops; the half
        // copies of a cut unpack are left to the window.
        for cleanup in &removed.tar_cleanups {
            match cleanup {
                Cleanup::Todo(files) | Cleanup::Running(_, files) => {
                    self.cleanups.push(files.clone());
                }
            }
        }
        let jobs: Vec<JobId> = self
            .jobs
            .iter()
            .filter(|(_, owner)| **owner == row)
            .map(|(job, _)| *job)
            .collect();
        for job in &jobs {
            self.jobs.remove(job);
        }
        let stop_check = self.checking == Some(row);
        if stop_check {
            self.checking = None;
        }
        if self.question.is_some_and(|(_, owner, _)| owner == row) {
            self.question = None;
        }
        self.logs.push((
            LogLevel::Info,
            format!("Cancelled {}", removed.short_label()),
        ));
        Some((jobs, stop_check))
    }

    /// Retry: a failed row goes back to Waiting; it is checked again and only its failed and
    /// unsent files go (a destination file with the same size and time counts as done).
    ///
    /// @param row the row.
    pub fn retry(&mut self, row: RowId) {
        let Some(index) = self.index_of(row) else {
            return;
        };
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };
        if !row.finished() || failure_note(row).is_none() {
            return;
        }
        row.phase = Phase::NeedsCheck;
        row.ended = false;
        row.same_answer = None;
        row.started = None;
        row.moved_finished = 0;
        row.resumed_bytes = 0;
        row.samples.clear();
    }

    /// Retry failed: every failed row goes back to Waiting.
    pub fn retry_failed(&mut self) {
        let failed: Vec<RowId> = self
            .rows
            .iter()
            .filter(|row| row.finished() && failure_note(row).is_some())
            .map(|row| row.id)
            .collect();
        for row in failed {
            self.retry(row);
        }
    }

    /// Clear finished: removes the Done rows.
    pub fn clear_finished(&mut self) {
        self.rows
            .retain(|row| !(row.finished() && failure_note(row).is_none()));
    }

    /// Takes a speed sample of every running row; call it a few times a second.
    ///
    /// @param now the time.
    pub fn sample(&mut self, now: Instant) {
        for row in &mut self.rows {
            for item in &row.items {
                let mismatch = matches!(item.state, ItemState::Running(_))
                    && item
                        .track
                        .as_ref()
                        .is_some_and(|track| track.take_mismatch());
                if mismatch {
                    self.logs
                        .push((LogLevel::Warning, resume::mismatch_line(&item.name)));
                }
            }
            if !row.running() {
                row.samples.clear();
                continue;
            }
            let moved = row.moved();
            row.samples.push_back((now, moved));
            while row.samples.len() > 1
                && row
                    .samples
                    .get(1)
                    .is_some_and(|(time, _)| now.saturating_duration_since(*time) >= SPEED_WINDOW)
            {
                row.samples.pop_front();
            }
        }
    }

    /// The rows as the Queue tab shows them.
    ///
    /// @param now the time.
    /// @return the rows in order.
    pub fn rows(&self, now: Instant) -> Vec<QueueRow> {
        self.rows.iter().map(|row| self.view(row, now)).collect()
    }
}

/// The order tar batches take a row's files in: the files of one folder together, folders in
/// the order their first file comes.
///
/// @param items the row's files.
/// @return the item indexes.
fn folder_order(items: &[Item]) -> Vec<usize> {
    let mut rank: HashMap<&[String], usize> = HashMap::new();
    for item in items {
        let parent = item
            .relative
            .split_last()
            .map_or(&[][..], |(_, parent)| parent);
        let next = rank.len();
        rank.entry(parent).or_insert(next);
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|item_index| {
        items.get(*item_index).map_or(usize::MAX, |item| {
            let parent = item
                .relative
                .split_last()
                .map_or(&[][..], |(_, parent)| parent);
            rank.get(parent).copied().unwrap_or(usize::MAX)
        })
    });
    order
}

#[cfg(test)]
mod tests;
