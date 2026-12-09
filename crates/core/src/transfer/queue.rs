//! The transfer queue of one SFTP window (docs/spec.md, Milestone 7, "Queue rows"): rows in the
//! order the user picked them, their files, the parallel limit, Checking one row at a time,
//! the file-exists question, pause on disconnect and restart, Cancel, Retry and Clear finished,
//! and the text the Queue tab shows.
//!
//! The queue does no I/O. [`Queue::next_work`] says what to start; the window's task runs it and
//! reports back with [`Queue::checked`], [`Queue::file_finished`], [`Queue::folders_made`] and
//! [`Queue::times_set`]. Times come in as arguments, so tests use a fake clock.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::Direction;
use super::conflict::{
    self, ClashAnswer, DestEntry, FileExistsQuestion, Planned, Resolution, same_size_and_time,
};
use super::tar_stream::{self, StreamEnd, StreamFile, StreamFolder};
use crate::sftp::Folder;
use crate::ssh::LogLevel;

/// A queue row's id, unique in its window.
pub type RowId = u64;
/// A started piece of work's id, unique in its window.
pub type JobId = u64;

/// The speed is the average over this long.
const SPEED_WINDOW: Duration = Duration::from_secs(3);

/// The state of a queue row (the status column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    /// The source is walked and the destination listed.
    Checking,
    /// Waiting for a free slot (or for its turn to be checked).
    Waiting,
    /// Files are sent.
    Running,
    /// A file of the row waits for the file-exists dialog.
    Asking,
    /// The connection is lost.
    Paused,
    Done,
    Failed,
    /// A remote file opened for editing (its saves are uploaded).
    Editing,
}

/// The icon of a queue row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowIcon {
    Upload,
    Download,
    /// An opened file (the eye).
    Edit,
}

/// The button at the end of a queue row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowButton {
    /// Checking, Waiting, Asking, Running, Paused.
    Cancel,
    /// Failed.
    Retry,
    /// Editing.
    Stop,
}

/// One row of the Queue tab, ready to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct QueueRow {
    pub id: RowId,
    pub icon: RowIcon,
    /// "IMG_1.jpg", "Holiday/ (128 files)", "412 files (tar stream)".
    pub name: String,
    /// After the name: the failure reason (red) or "open for editing, saves are uploaded".
    pub note: String,
    pub state: RowState,
    /// "Checking…", "Waiting", "37 s", "Asking…", "Paused", "Done", "Failed", "Saved 12:47".
    pub status: String,
    /// The bar, from 0 to 1.
    pub progress: f32,
    /// "612.0 MB"; empty while unknown.
    pub size: String,
    /// "11.4 MB/s" while Running, else empty.
    pub speed: String,
    pub button: Option<RowButton>,
    /// Bytes of the row that are done (finished, skipped or written so far).
    pub bytes_done: u64,
    /// Bytes of the row in all.
    pub bytes_total: u64,
    /// Bytes per second over the last 3 s while Running, else 0.
    pub speed_bytes: u64,
}

/// The summary next to the Queue tab: "1 of 5 done · 1 failed", a bar, "38 % · 14.6 MB/s · about
/// 1 min left".
#[derive(Debug, Clone, PartialEq)]
pub struct QueueSummary {
    /// "1 of 5 done · 1 failed · 1 open for editing" (zero parts left out).
    pub counts: String,
    /// The bar, from 0 to 1, over the bytes of all transfers.
    pub progress: f32,
    /// "38 % · 14.6 MB/s · about 1 min left", "38 % · paused", or "38 %" before any speed.
    pub rate: String,
}

/// What closing the window would stop (screens 2.10 and 1.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BusyCounts {
    /// Rows that are Running.
    pub running: usize,
    /// Rows that are Checking, Waiting, Asking or Paused.
    pub waiting: usize,
    /// The names of the files open for editing.
    pub editing: Vec<String>,
}

impl BusyCounts {
    /// Tells whether closing the window must ask first.
    ///
    /// @return true with any transfer or opened file.
    pub fn any(&self) -> bool {
        self.running + self.waiting > 0 || !self.editing.is_empty()
    }

    /// The number of transfers (running and waiting).
    ///
    /// @return the count.
    pub fn transfers(&self) -> usize {
        self.running + self.waiting
    }
}

/// What a row shows as its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowLabel {
    /// One picked file or folder.
    One { name: String, folder: bool },
    /// Many plain files picked from one folder: "412 files".
    Files(usize),
}

/// What the user picked for one row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowRequest {
    pub direction: Direction,
    /// Full source paths (local or remote).
    pub sources: Vec<String>,
    /// The folder the row's files go to.
    pub destination: Folder,
    pub label: RowLabel,
}

/// One file up or down, as the window's task runs it.
#[derive(Debug, Clone)]
pub struct FileJob {
    pub job: JobId,
    pub row: RowId,
    pub direction: Direction,
    /// The full source path.
    pub source: String,
    /// The destination folder's full path.
    pub folder: String,
    /// The name the file gets in the destination.
    pub name: String,
    pub size: u64,
    /// The source's modified time, kept on the copy.
    pub modified: Option<i64>,
    /// The user agreed to replace the destination file.
    pub overwrite: bool,
    /// A restart or retry: look at the destination first (the same-size-and-time rule).
    pub recheck: bool,
    /// Bytes written so far; the job adds to it.
    pub progress: Arc<AtomicU64>,
}

/// What the window's task is asked to start.
#[derive(Debug, Clone)]
pub enum Work {
    /// Walk the row's sources and list the destination folders (one row at a time).
    Check { row: RowId, request: RowRequest },
    /// Create the row's new folders, parents first.
    Folders {
        job: JobId,
        row: RowId,
        direction: Direction,
        /// (relative path, full destination path).
        folders: Vec<(Vec<String>, String)>,
    },
    /// Send one file.
    File(FileJob),
    /// Give the row's new folders their source times, deepest first.
    FolderTimes {
        job: JobId,
        row: RowId,
        direction: Direction,
        times: Vec<(String, i64)>,
    },
    /// Send many files of an upload row as one tar stream (one slot).
    Tar(TarJob),
    /// Delete the half copies a stopped tar stream left, before the row's files go one by one.
    TarCleanup {
        job: JobId,
        row: RowId,
        /// (full remote path, size of the source) of the stream's files.
        files: Vec<(String, u64)>,
    },
}

/// Many files of an upload row as one tar stream, as the window's task runs it.
#[derive(Debug, Clone)]
pub struct TarJob {
    pub job: JobId,
    pub row: RowId,
    /// The remote folder the archive's paths are below.
    pub destination: String,
    /// The row's new folders, parents first (empty ones included).
    pub folders: Vec<StreamFolder>,
    pub files: Vec<StreamFile>,
    /// The folders of the files that existed at Checking (full paths): listed again before the
    /// stream, so a file that appeared since then goes through the dialog instead.
    pub existing_folders: Vec<String>,
    /// File bytes written into the channel so far; the job sets it.
    pub progress: Arc<AtomicU64>,
}

impl TarJob {
    /// The full remote path of one of the stream's files.
    ///
    /// @param file the file.
    /// @return the path.
    pub fn remote_path(&self, file: &StreamFile) -> String {
        let mut path = self.destination.trim_end_matches('/').to_owned();
        for part in &file.relative {
            path.push('/');
            path.push_str(part);
        }
        path
    }
}

/// How a tar stream ended, as the window's task reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TarOutcome {
    pub end: StreamEnd,
    /// Files that the destination had before the stream started (index in the job's files and
    /// what is there): they go one by one through the dialog.
    pub clashes: Vec<(usize, DestEntry)>,
    /// Files that could not be opened (index in the job's files, reason).
    pub unreadable: Vec<(usize, String)>,
    /// After an early stop, the files that arrived whole (indexes in the job's files); the
    /// others were deleted. None when the clean-up could not run (it runs again later).
    pub whole: Option<HashSet<usize>>,
}

/// How one file ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOutcome {
    /// Sent, timed and renamed.
    Done,
    /// A restart or retry found the same size and time at the destination.
    AlreadyThere,
    /// A restart or retry found a different file at the destination: the dialog asks.
    Exists(DestEntry),
    Failed(String),
    /// Stopped by Cancel or a disconnect.
    Cancelled,
}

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

    /// The bytes written so far by the running job.
    ///
    /// @return the bytes, at most the size.
    fn running_bytes(&self) -> u64 {
        self.progress
            .as_ref()
            .map_or(0, |progress| progress.load(Ordering::Relaxed))
    }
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

/// Whether a row goes as a tar stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TarStep {
    /// Decided when the row's files are first started.
    Undecided,
    /// Every file goes one by one.
    Off,
    Running(JobId),
    /// The stream ended; the rest goes one by one.
    Over,
}

/// Deleting the half copies of a tar stream that stopped early.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Cleanup {
    Nothing,
    /// (full remote path, size of the source) of the stream's files.
    Todo(Vec<(String, u64)>),
    Running(JobId, Vec<(String, u64)>),
}

/// A row of the queue.
#[derive(Debug, Clone)]
struct Row {
    id: RowId,
    request: RowRequest,
    phase: Phase,
    /// Was checking or running when the connection was lost.
    paused: bool,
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
    /// Sent as a tar stream (the name says so).
    tar: bool,
    tar_step: TarStep,
    /// The item indexes of the running stream's files.
    tar_items: Vec<usize>,
    /// The file bytes the running stream wrote into the channel.
    tar_progress: Option<Arc<AtomicU64>>,
    /// When the stream started, for its end line.
    tar_started: Option<Instant>,
    tar_cleanup: Cleanup,
    /// Bytes moved by finished jobs (for the speed; restarts count again).
    moved_finished: u64,
    samples: VecDeque<(Instant, u64)>,
    started: Option<Instant>,
    ended: bool,
}

impl Row {
    /// The name shown and logged: "IMG_1.jpg", "Holiday/ (128 files)", "412 files".
    ///
    /// @return the name.
    fn label(&self) -> String {
        let tar = if self.tar { ", tar stream" } else { "" };
        match &self.request.label {
            RowLabel::One {
                name,
                folder: false,
            } => name.clone(),
            RowLabel::One { name, folder: true } => match self.file_count {
                Some(count) => format!("{name}/ ({}{tar})", files_text(count)),
                None => format!("{name}/"),
            },
            RowLabel::Files(count) => {
                if self.tar {
                    format!("{} (tar stream)", files_text(*count))
                } else {
                    files_text(*count)
                }
            }
        }
    }

    /// The short name for Log lines: "Holiday/", "IMG_1.jpg", "412 files".
    ///
    /// @return the name.
    fn short_label(&self) -> String {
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
    fn finished(&self) -> bool {
        self.phase == Phase::Ready
            && self.items.iter().all(Item::finished)
            && self.folders_step == Step::Done
            && self.times_step == Step::Done
            && self.tar_cleanup == Cleanup::Nothing
            && !matches!(self.tar_step, TarStep::Running(_))
    }

    /// Tells whether any of the row's work runs.
    ///
    /// @return true while a file, folder, time, tar stream or clean-up job runs.
    fn running(&self) -> bool {
        matches!(self.folders_step, Step::Running(_))
            || matches!(self.times_step, Step::Running(_))
            || matches!(self.tar_cleanup, Cleanup::Running(..))
            || self
                .items
                .iter()
                .any(|item| matches!(item.state, ItemState::Running(_)))
    }

    /// The file bytes the running tar stream wrote so far.
    ///
    /// @return the bytes, 0 without a stream.
    fn stream_bytes(&self) -> u64 {
        self.tar_progress
            .as_ref()
            .map_or(0, |progress| progress.load(Ordering::Relaxed))
    }

    /// Bytes moved so far, restarts included.
    ///
    /// @return the bytes.
    fn moved(&self) -> u64 {
        self.moved_finished
            .saturating_add(self.stream_bytes())
            .saturating_add(saturating_sum(
                self.items
                    .iter()
                    .filter(|item| matches!(item.state, ItemState::Running(_)))
                    .map(Item::running_bytes),
            ))
    }

    /// The bytes done and in all, for the bar.
    ///
    /// @return (done, total).
    fn bytes(&self) -> (u64, u64) {
        let mut done: u64 = self.stream_bytes();
        let mut total = 0;
        for item in &self.items {
            total = item.size.saturating_add(total);
            done = done.saturating_add(match item.state {
                ItemState::Done | ItemState::Skipped => item.size,
                ItemState::Running(_) => item.running_bytes().min(item.size),
                _ => 0,
            });
        }
        (done.min(total), total)
    }

    /// The full remote path and source size of each of the given items, for a clean-up.
    ///
    /// @param indexes the item indexes.
    /// @return (path, size) per item.
    fn stream_files(&self, indexes: &[usize]) -> Vec<(String, u64)> {
        indexes
            .iter()
            .filter_map(|index| self.items.get(*index))
            .map(|item| {
                (
                    self.folder_of(&item.relative).path_of(&item.name),
                    item.size,
                )
            })
            .collect()
    }

    /// The average speed over the last 3 s.
    ///
    /// @param now the time.
    /// @return bytes per second, 0 without enough samples.
    fn speed(&self, now: Instant) -> u64 {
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
    fn folder_of(&self, relative: &[String]) -> Folder {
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
    fn key(&self, name: &str) -> String {
        match self.request.direction {
            Direction::Upload => name.to_owned(),
            Direction::Download => name.to_lowercase(),
        }
    }
}

/// What a row's tar stream needs now.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TarPlan {
    /// The files go one by one.
    OneByOne,
    /// The stream runs, or the probe has not answered yet: the row's files wait.
    Wait,
    /// Start the stream with these items.
    Start(Vec<usize>),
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
    /// Half copies of cancelled rows' tar streams that still need their clean-up.
    cleanups: Vec<Vec<(String, u64)>>,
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
        }
    }

    /// The probe of the connection answered (or a new connection has not probed yet).
    ///
    /// @param found whether the server has tar; None while the probe runs.
    pub fn set_tar_found(&mut self, found: Option<bool>) {
        self.tar_found = found;
    }

    /// Takes the half copies of cancelled rows' tar streams that the window must still delete
    /// (see [`tar_stream::clean_up`]).
    ///
    /// @return (full remote path, size of the source) per stream.
    pub fn take_cleanups(&mut self) -> Vec<Vec<(String, u64)>> {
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
            items: Vec::new(),
            folders: Vec::new(),
            folders_step: Step::Todo,
            times_step: Step::Todo,
            taken: HashMap::new(),
            same_answer: None,
            file_count,
            tar: false,
            tar_step: TarStep::Undecided,
            tar_items: Vec::new(),
            tar_progress: None,
            tar_started: None,
            tar_cleanup: Cleanup::Nothing,
            moved_finished: 0,
            samples: VecDeque::new(),
            started: None,
            ended: false,
        });
        id
    }

    /// The connection came up or went down. Going down pauses Checking and Running rows and
    /// stops their work; running files start again from their beginning later.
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
            if let TarStep::Running(_) = row.tar_step {
                // The stream's half copies are deleted after reconnecting; then its files go
                // one by one (the same-size-and-time rule finds the whole ones).
                let items = std::mem::take(&mut row.tar_items);
                let moved = row
                    .tar_progress
                    .take()
                    .map_or(0, |progress| progress.load(Ordering::Relaxed));
                row.moved_finished = row.moved_finished.saturating_add(moved);
                row.tar_step = TarStep::Over;
                row.tar_cleanup = Cleanup::Todo(row.stream_files(&items));
                if row.folders_step == Step::Done {
                    row.folders_step = Step::Todo;
                }
                self.logs.push((
                    LogLevel::Warning,
                    format!(
                        "Stopped the tar stream of {}: the rest goes one by one after reconnecting.",
                        row.short_label()
                    ),
                ));
            }
            if let Cleanup::Running(_, files) = &row.tar_cleanup {
                row.tar_cleanup = Cleanup::Todo(files.clone());
                row.paused = true;
            }
            if row.phase == Phase::Checking {
                row.phase = Phase::NeedsCheck;
                row.paused = true;
            }
            if row.running() {
                row.paused = true;
            }
            if let Step::Running(_) = row.folders_step {
                row.folders_step = Step::Todo;
            }
            if let Step::Running(_) = row.times_step {
                row.times_step = Step::Todo;
            }
            for item in &mut row.items {
                if let ItemState::Running(_) = item.state {
                    row.moved_finished = row.moved_finished.saturating_add(item.running_bytes());
                    item.state = ItemState::Pending;
                    item.recheck = true;
                    item.progress = None;
                }
            }
            row.samples.clear();
        }
        (stopped, stop_check)
    }

    /// Changes the parallel limit (it applies to the next files started).
    ///
    /// @param parallel 1 to 8.
    pub fn set_parallel(&mut self, parallel: usize) {
        self.parallel = parallel.max(1);
    }

    /// Says what to start now: the next check (one row at a time, ahead of the slots), and
    /// files in row order while slots are free. Also opens the next file-exists question.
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
                .find(|row| row.phase == Phase::NeedsCheck)
        {
            row.phase = Phase::Checking;
            self.checking = Some(row.id);
            work.push(Work::Check {
                row: row.id,
                request: row.request.clone(),
            });
        }
        let mut free = self.parallel.saturating_sub(self.jobs.len());
        let mut index = 0;
        while index < self.rows.len() && free > 0 {
            free = self.fill_row(index, free, now, &mut work);
            index += 1;
        }
        self.open_question();
        work
    }

    /// Starts the work of one row while slots are free.
    ///
    /// @param index the row's index.
    /// @param free the free slots.
    /// @param now the time.
    /// @param work where started work goes.
    /// @return the slots still free.
    fn fill_row(
        &mut self,
        index: usize,
        mut free: usize,
        now: Instant,
        work: &mut Vec<Work>,
    ) -> usize {
        let Some(row) = self.rows.get(index) else {
            return free;
        };
        if row.phase != Phase::Ready || row.ended {
            return free;
        }
        let row_id = row.id;
        // A stopped stream's half copies go before anything else of the row.
        match &row.tar_cleanup {
            Cleanup::Running(..) => return free,
            Cleanup::Todo(files) => {
                let files = files.clone();
                let job = self.new_id();
                if let Some(row) = self.rows.get_mut(index) {
                    row.tar_cleanup = Cleanup::Running(job, files.clone());
                }
                self.jobs.insert(job, row_id);
                work.push(Work::TarCleanup {
                    job,
                    row: row_id,
                    files,
                });
                return free - 1;
            }
            Cleanup::Nothing => {}
        }
        match self.tar_plan(index) {
            TarPlan::Wait => return free,
            TarPlan::Start(items) => {
                work.push(self.start_tar(index, &items, now));
                return free - 1;
            }
            TarPlan::OneByOne => {}
        }
        let Some(row) = self.rows.get(index) else {
            return free;
        };
        if row.folders_step == Step::Todo {
            let folders: Vec<(Vec<String>, String)> = row
                .folders
                .iter()
                .filter(|(_, _, create)| *create)
                .map(|(relative, _, _)| {
                    let mut folder = row.request.destination.clone();
                    folder.parts.extend(relative.iter().cloned());
                    (relative.clone(), folder.text())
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
        for item_index in 0..item_count {
            if free == 0 {
                return 0;
            }
            if !self.prepare_item(index, item_index) {
                continue;
            }
            let job = self.new_id();
            let Some(row) = self.rows.get_mut(index) else {
                return free;
            };
            let direction = row.request.direction;
            let folder = row
                .folder_of(
                    &row.items
                        .get(item_index)
                        .map(|item| item.relative.clone())
                        .unwrap_or_default(),
                )
                .text();
            let Some(item) = row.items.get_mut(item_index) else {
                continue;
            };
            let progress = Arc::new(AtomicU64::new(0));
            item.state = ItemState::Running(job);
            item.progress = Some(progress.clone());
            work.push(Work::File(FileJob {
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
                progress,
            }));
            self.jobs.insert(job, row_id);
            self.start_row(index, now);
            free -= 1;
        }
        let Some(row) = self.rows.get(index) else {
            return free;
        };
        if free > 0 && row.times_step == Step::Todo && row.items.iter().all(Item::finished) {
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

    /// Decides whether a row's files go as a tar stream: an upload of a folder or of many
    /// files, whose files without a clash are many and small enough ([`tar_stream::worth_it`]),
    /// to a server that has tar. The clashing files go one by one after the stream.
    ///
    /// @param index the row's index.
    /// @return what to do now.
    fn tar_plan(&mut self, index: usize) -> TarPlan {
        let tar_found = self.tar_found;
        let Some(row) = self.rows.get_mut(index) else {
            return TarPlan::OneByOne;
        };
        match row.tar_step {
            TarStep::Running(_) => return TarPlan::Wait,
            TarStep::Off | TarStep::Over => return TarPlan::OneByOne,
            TarStep::Undecided => {}
        }
        let many = matches!(
            row.request.label,
            RowLabel::One { folder: true, .. } | RowLabel::Files(_)
        );
        let candidates: Vec<usize> = row
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.state == ItemState::Pending && item.existing.is_none() && !item.recheck
            })
            .map(|(item_index, _)| item_index)
            .collect();
        let sizes: Vec<u64> = candidates
            .iter()
            .filter_map(|item_index| row.items.get(*item_index))
            .map(|item| item.size)
            .collect();
        if row.request.direction != Direction::Upload || !many || !tar_stream::worth_it(&sizes) {
            row.tar_step = TarStep::Off;
            return TarPlan::OneByOne;
        }
        match tar_found {
            None => TarPlan::Wait,
            Some(false) => {
                row.tar_step = TarStep::Off;
                TarPlan::OneByOne
            }
            Some(true) => TarPlan::Start(candidates),
        }
    }

    /// Starts a row's tar stream. The stream makes the row's new folders itself.
    ///
    /// @param index the row's index.
    /// @param items the item indexes of the stream's files.
    /// @param now the time.
    /// @return the work.
    fn start_tar(&mut self, index: usize, items: &[usize], now: Instant) -> Work {
        let job = self.new_id();
        let progress = Arc::new(AtomicU64::new(0));
        let mut tar_job = TarJob {
            job,
            row: 0,
            destination: String::new(),
            folders: Vec::new(),
            files: Vec::new(),
            existing_folders: Vec::new(),
            progress: progress.clone(),
        };
        let mut line = None;
        if let Some(row) = self.rows.get_mut(index) {
            tar_job.row = row.id;
            tar_job.destination = row.request.destination.text();
            let new_folders: HashSet<&Vec<String>> = row
                .folders
                .iter()
                .filter(|(_, _, create)| *create)
                .map(|(relative, _, _)| relative)
                .collect();
            tar_job.folders = row
                .folders
                .iter()
                .filter(|(_, _, create)| *create)
                .map(|(relative, modified, _)| StreamFolder {
                    relative: relative.clone(),
                    modified: *modified,
                })
                .collect();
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
                });
                let parent: Vec<String> = item
                    .relative
                    .split_last()
                    .map(|(_, parent)| parent.to_vec())
                    .unwrap_or_default();
                if !new_folders.contains(&parent) {
                    let folder = row.folder_of(&item.relative).text();
                    if !existing_folders.contains(&folder) {
                        existing_folders.push(folder);
                    }
                }
            }
            tar_job.existing_folders = existing_folders;
            for item_index in items {
                if let Some(item) = row.items.get_mut(*item_index) {
                    item.state = ItemState::Running(job);
                    item.progress = None;
                }
            }
            let bytes = saturating_sum(tar_job.files.iter().map(|file| file.size));
            line = Some(format!(
                "Upload {} as a tar stream ({}, {})",
                row.short_label(),
                files_text(tar_job.files.len()),
                format_size(bytes)
            ));
            row.tar = true;
            row.tar_step = TarStep::Running(job);
            row.tar_items = items.to_vec();
            row.tar_progress = Some(progress);
            row.tar_started = Some(now);
            if row.folders_step == Step::Todo {
                row.folders_step = Step::Done;
            }
            self.jobs.insert(job, row.id);
        }
        if let Some(line) = line {
            self.logs.push((LogLevel::Info, line));
        }
        self.start_row(index, now);
        Work::Tar(tar_job)
    }

    /// Readies a pending file to start: applies the row's "do the same" answer to a clash, or
    /// marks it as waiting for the dialog.
    ///
    /// @param index the row's index.
    /// @param item_index the file's index.
    /// @return true when the file can start now.
    fn prepare_item(&mut self, index: usize, item_index: usize) -> bool {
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
        match row.same_answer {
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
    }

    /// Opens the next file-exists question when none is open: the first waiting clash in row
    /// order.
    fn open_question(&mut self) {
        if self.question.is_some() {
            return;
        }
        for row in &self.rows {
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
        }
    }

    /// The index of a row.
    ///
    /// @param row the row's id.
    /// @return the index, or None when the row is gone.
    fn index_of(&self, row: RowId) -> Option<usize> {
        self.rows.iter().position(|candidate| candidate.id == row)
    }

    /// Sets a row's folder step.
    ///
    /// @param index the row's index.
    /// @param step the step.
    fn set_folders_step(&mut self, index: usize, step: Step) {
        if let Some(row) = self.rows.get_mut(index) {
            row.folders_step = step;
        }
    }

    /// Sets a row's folder-times step.
    ///
    /// @param index the row's index.
    /// @param step the step.
    fn set_times_step(&mut self, index: usize, step: Step) {
        if let Some(row) = self.rows.get_mut(index) {
            row.times_step = step;
        }
    }

    /// Notes when a row's first work started.
    ///
    /// @param index the row's index.
    /// @param now the time.
    fn start_row(&mut self, index: usize, now: Instant) {
        if let Some(row) = self.rows.get_mut(index)
            && row.started.is_none()
        {
            row.started = Some(now);
        }
    }

    /// Logs the end of a row once all its work is over.
    ///
    /// @param index the row's index.
    /// @param now the time.
    fn end_row(&mut self, index: usize, now: Instant) {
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
        let speed = total.saturating_mul(1000) / millis;
        self.logs.push((
            LogLevel::Info,
            format!(
                "Done {name} in {} ({})",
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
        let again = !row.items.is_empty();
        let finished_before: HashMap<Vec<String>, ItemState> = row
            .items
            .iter()
            .filter(|item| matches!(item.state, ItemState::Done | ItemState::Skipped))
            .map(|item| (item.relative.clone(), item.state.clone()))
            .collect();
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
        row.items = planned
            .files
            .into_iter()
            .map(|file| {
                let name = file.relative.last().cloned().unwrap_or_default();
                let mut state = match &file.failed {
                    Some(reason) => ItemState::Failed(reason.clone()),
                    None => ItemState::Pending,
                };
                if let Some(before) = finished_before.get(&file.relative) {
                    state = before.clone();
                } else if again
                    && state == ItemState::Pending
                    && file.existing.as_ref().is_some_and(|existing| {
                        same_size_and_time(file.size, file.modified, existing)
                    })
                {
                    state = ItemState::Done;
                }
                Item {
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
                }
            })
            .collect();
        row.file_count = Some(row.items.len());
        row.phase = Phase::Ready;
        row.folders_step = Step::Todo;
        row.times_step = Step::Todo;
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
        item.progress = None;
        let mut failure = None;
        match outcome {
            FileOutcome::Done | FileOutcome::AlreadyThere => item.state = ItemState::Done,
            FileOutcome::Exists(entry) => {
                item.existing = Some(entry);
                item.resolved = false;
                item.overwrite = false;
                item.recheck = false;
                item.state = ItemState::Pending;
            }
            FileOutcome::Failed(reason) => {
                failure = Some(format!("{}: {reason}", item.source));
                item.state = ItemState::Failed(reason);
            }
            FileOutcome::Cancelled => {
                item.state = ItemState::Pending;
                item.recheck = true;
            }
        }
        row.moved_finished = row.moved_finished.saturating_add(moved);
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

    /// A tar stream ended. Its whole files are done; after an early stop the others fail with
    /// the stream's reason (Retry sends them one by one), or wait for the clean-up when it could
    /// not run. Files that appeared since Checking go through the dialog.
    ///
    /// @param job the stream's job.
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
        let items = std::mem::take(&mut row.tar_items);
        let moved = row
            .tar_progress
            .take()
            .map_or(0, |progress| progress.load(Ordering::Relaxed));
        row.moved_finished = row.moved_finished.saturating_add(moved);
        row.tar_step = TarStep::Over;
        let clashes: HashMap<usize, DestEntry> = outcome.clashes.into_iter().collect();
        let unreadable: HashMap<usize, String> = outcome.unreadable.into_iter().collect();
        let reason = match &outcome.end {
            StreamEnd::Finished => None,
            StreamEnd::Failed(reason) => Some(reason.clone()),
            StreamEnd::Stopped => Some(tar_stream::stopped_text("it was stopped")),
        };
        let mut lines = Vec::new();
        let mut not_cleaned = Vec::new();
        for (position, item_index) in items.iter().enumerate() {
            let Some(item) = row.items.get_mut(*item_index) else {
                continue;
            };
            if item.state != ItemState::Running(job) {
                continue;
            }
            if let Some(entry) = clashes.get(&position) {
                if entry.folder {
                    lines.push(format!("{}: {}", item.source, conflict::FOLDER_EXISTS));
                    item.state = ItemState::Failed(conflict::FOLDER_EXISTS.to_owned());
                } else {
                    item.existing = Some(entry.clone());
                    item.resolved = false;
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
        if !not_cleaned.is_empty() {
            row.tar_cleanup = Cleanup::Todo(row.stream_files(&not_cleaned));
        }
        let name = row.short_label();
        match reason {
            None => {
                // tar gave the new folders their times; later files would change them.
                if row.items.iter().all(Item::finished) && row.times_step == Step::Todo {
                    row.times_step = Step::Done;
                }
                let elapsed = row.tar_started.map_or(Duration::ZERO, |started| {
                    now.saturating_duration_since(started)
                });
                let millis = u64::try_from(elapsed.as_millis())
                    .unwrap_or(u64::MAX)
                    .max(1);
                self.logs.push((
                    LogLevel::Info,
                    format!(
                        "Done the tar stream of {name} in {} ({})",
                        format_duration(elapsed),
                        format_speed(moved.saturating_mul(1000) / millis)
                    ),
                ));
            }
            Some(reason) => {
                // The one-by-one files need the folders the stream may not have made.
                row.folders_step = Step::Todo;
                self.logs.push((
                    LogLevel::Error,
                    format!("Failed the tar stream of {name}: {reason}"),
                ));
            }
        }
        for line in lines {
            self.logs.push((LogLevel::Error, line));
        }
        self.end_row(index, now);
        true
    }

    /// The clean-up of a stopped tar stream ended.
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
        if let Cleanup::Running(running, files) = &row.tar_cleanup
            && *running == job
        {
            row.tar_cleanup = if done {
                Cleanup::Nothing
            } else {
                Cleanup::Todo(files.clone())
            };
        }
        self.end_row(index, now);
    }

    /// Cancel: stops the row's work and removes it. Finished files stay.
    ///
    /// @param row the row.
    /// @return the jobs to stop, and whether the check that runs must stop; None when the row
    ///   is gone.
    pub fn cancel(&mut self, row: RowId) -> Option<(Vec<JobId>, bool)> {
        let index = self.index_of(row)?;
        let removed = self.rows.remove(index);
        // A running stream deletes its own half copies when it stops; a stopped one's are
        // left to the window.
        match &removed.tar_cleanup {
            Cleanup::Todo(files) | Cleanup::Running(_, files) => self.cleanups.push(files.clone()),
            Cleanup::Nothing => {}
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

    /// One row as the Queue tab shows it.
    ///
    /// @param row the row.
    /// @param now the time.
    /// @return the row.
    fn view(&self, row: &Row, now: Instant) -> QueueRow {
        let (bytes_done, bytes_total) = row.bytes();
        let note = if row.finished() {
            failure_note(row).unwrap_or_default()
        } else {
            String::new()
        };
        let state = if row.finished() {
            if note.is_empty() {
                RowState::Done
            } else {
                RowState::Failed
            }
        } else if row.paused {
            RowState::Paused
        } else {
            match row.phase {
                Phase::NeedsCheck => RowState::Waiting,
                Phase::Checking => RowState::Checking,
                Phase::Ready => {
                    if row.running() {
                        RowState::Running
                    } else if self.question.is_some_and(|(_, owner, _)| owner == row.id)
                        || row
                            .items
                            .iter()
                            .any(|item| item.state == ItemState::NeedsAnswer)
                    {
                        RowState::Asking
                    } else {
                        RowState::Waiting
                    }
                }
            }
        };
        let speed_bytes = if state == RowState::Running {
            row.speed(now)
        } else {
            0
        };
        let status = match state {
            RowState::Checking => "Checking…".to_owned(),
            RowState::Waiting => "Waiting".to_owned(),
            RowState::Asking => "Asking…".to_owned(),
            RowState::Paused => "Paused".to_owned(),
            RowState::Done => "Done".to_owned(),
            RowState::Failed => "Failed".to_owned(),
            RowState::Editing => "Watching".to_owned(),
            RowState::Running => {
                match seconds_left(bytes_total.saturating_sub(bytes_done), speed_bytes) {
                    Some(seconds) => format_time_left(seconds),
                    None => "Running".to_owned(),
                }
            }
        };
        let known = row.phase == Phase::Ready;
        QueueRow {
            id: row.id,
            icon: match row.request.direction {
                Direction::Upload => RowIcon::Upload,
                Direction::Download => RowIcon::Download,
            },
            name: row.label(),
            note,
            state,
            status,
            progress: fraction(bytes_done, bytes_total, state == RowState::Done),
            size: if known {
                format_size(bytes_total)
            } else {
                String::new()
            },
            speed: if speed_bytes > 0 {
                format_speed(speed_bytes)
            } else {
                String::new()
            },
            button: button_for(state),
            bytes_done,
            bytes_total,
            speed_bytes,
        }
    }
}

/// The button of a row in a state.
///
/// @param state the state.
/// @return the button, or None for Done.
pub fn button_for(state: RowState) -> Option<RowButton> {
    match state {
        RowState::Done => None,
        RowState::Failed => Some(RowButton::Retry),
        RowState::Editing => Some(RowButton::Stop),
        _ => Some(RowButton::Cancel),
    }
}

/// The red note of a finished row with failed files: the reason for a single file, "2 of 128
/// files failed: <first reason>" for more.
///
/// @param row the row.
/// @return the note, or None when nothing failed.
fn failure_note(row: &Row) -> Option<String> {
    let failed: Vec<&str> = row
        .items
        .iter()
        .filter_map(|item| match &item.state {
            ItemState::Failed(reason) => Some(reason.as_str()),
            _ => None,
        })
        .collect();
    let first = without_full_stop(failed.first()?);
    let single =
        matches!(row.request.label, RowLabel::One { folder: false, .. }) && row.items.len() == 1;
    if single {
        Some(first)
    } else {
        Some(format!(
            "{} of {} failed: {first}",
            failed.len(),
            files_text(row.items.len())
        ))
    }
}

/// Drops the full stop at the end of a sentence for the note after a name.
///
/// @param text the sentence.
/// @return the text without its final full stop.
fn without_full_stop(text: &str) -> String {
    text.strip_suffix('.').unwrap_or(text).to_owned()
}

/// "1 file", "128 files".
///
/// @param count the count.
/// @return the text.
pub fn files_text(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

/// The seconds left at a speed.
///
/// @param remaining bytes left.
/// @param speed bytes per second.
/// @return the seconds (at least 1), or None without a speed.
pub fn seconds_left(remaining: u64, speed: u64) -> Option<u64> {
    if speed == 0 {
        return None;
    }
    Some(remaining.div_ceil(speed).max(1))
}

/// Divides bytes done by bytes in all for a bar.
///
/// @param done bytes done.
/// @param total bytes in all.
/// @param finished a finished row shows a full bar even with 0 bytes.
/// @return from 0 to 1.
pub fn fraction(done: u64, total: u64, finished: bool) -> f32 {
    if total == 0 {
        return if finished { 1.0 } else { 0.0 };
    }
    // Per-mille in integers keeps the value small enough for an exact f32; u128 cannot overflow.
    let per_mille = u128::from(done.min(total)) * 1000 / u128::from(total);
    let per_mille = u16::try_from(per_mille).unwrap_or(1000);
    f32::from(per_mille) / 1000.0
}

/// A size as the queue shows it: "512 B", "5.1 MB", "612 MB" (a whole number drops its ".0").
///
/// @param bytes the size.
/// @return the text.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    // Tenths of a unit in integers, so no float casts are needed.
    let mut unit = 0;
    let mut divisor: u64 = 1024;
    while unit + 1 < UNITS.len() && bytes >= divisor * 1024 {
        divisor *= 1024;
        unit += 1;
    }
    // u128 so that sizes near u64::MAX from a server cannot overflow.
    let tenths = (u128::from(bytes) * 10 + u128::from(divisor / 2)) / u128::from(divisor);
    let unit = UNITS.get(unit).copied().unwrap_or("TB");
    if tenths % 10 == 0 {
        format!("{} {unit}", tenths / 10)
    } else {
        format!("{}.{} {unit}", tenths / 10, tenths % 10)
    }
}

/// A speed: "11.4 MB/s".
///
/// @param bytes_per_second the speed.
/// @return the text.
pub fn format_speed(bytes_per_second: u64) -> String {
    format!("{}/s", format_size(bytes_per_second))
}

/// The time left of a row: "37 s", "2 min", "1 h 5 min".
///
/// @param seconds the seconds left.
/// @return the text.
pub fn format_time_left(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{} s", seconds.max(1));
    }
    let minutes = seconds.div_ceil(60);
    if minutes < 60 {
        return format!("{minutes} min");
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if rest == 0 {
        format!("{hours} h")
    } else {
        format!("{hours} h {rest} min")
    }
}

/// The time left of the whole queue: "12 s left", "about 3 min left".
///
/// @param seconds the seconds left.
/// @return the text.
pub fn format_queue_time_left(seconds: u64) -> String {
    if seconds < 60 {
        format!("{} left", format_time_left(seconds))
    } else {
        format!("about {} left", format_time_left(seconds))
    }
}

/// How long a finished row took: "54 s", "2 min 5 s", "1 h 3 min".
///
/// @param elapsed the time.
/// @return the text (at least "1 s").
pub fn format_duration(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs().max(1);
    if seconds < 60 {
        format!("{seconds} s")
    } else if seconds < 3600 {
        let rest = seconds % 60;
        if rest == 0 {
            format!("{} min", seconds / 60)
        } else {
            format!("{} min {rest} s", seconds / 60)
        }
    } else {
        format!("{} h {} min", seconds / 3600, seconds % 3600 / 60)
    }
}

/// The summary next to the Queue tab.
///
/// @param rows the rows.
/// @param paused the window is disconnected: "paused" replaces the speed and time.
/// @return the summary, or None for an empty queue.
pub fn summarize(rows: &[QueueRow], paused: bool) -> Option<QueueSummary> {
    if rows.is_empty() {
        return None;
    }
    let transfers: Vec<&QueueRow> = rows
        .iter()
        .filter(|row| row.state != RowState::Editing)
        .collect();
    let done = transfers
        .iter()
        .filter(|row| row.state == RowState::Done)
        .count();
    let failed = transfers
        .iter()
        .filter(|row| row.state == RowState::Failed)
        .count();
    let editing = rows.len() - transfers.len();
    let mut counts = format!("{done} of {} done", transfers.len());
    if failed > 0 {
        counts.push_str(&format!(" · {failed} failed"));
    }
    if editing > 0 {
        counts.push_str(&format!(" · {editing} open for editing"));
    }
    let bytes_done = saturating_sum(transfers.iter().map(|row| row.bytes_done));
    let bytes_total = saturating_sum(transfers.iter().map(|row| row.bytes_total));
    let all_done = !transfers.is_empty() && done == transfers.len();
    let percent = match (u128::from(bytes_done.min(bytes_total)) * 100)
        .checked_div(u128::from(bytes_total))
    {
        Some(percent) => percent,
        None if all_done => 100,
        None => 0,
    };
    let speed = saturating_sum(transfers.iter().map(|row| row.speed_bytes));
    let remaining = saturating_sum(
        transfers
            .iter()
            .filter(|row| !matches!(row.state, RowState::Done | RowState::Failed))
            .map(|row| row.bytes_total.saturating_sub(row.bytes_done)),
    );
    let rate = if paused {
        format!("{percent} % · paused")
    } else {
        match seconds_left(remaining, speed) {
            Some(seconds) => format!(
                "{percent} % · {} · {}",
                format_speed(speed),
                format_queue_time_left(seconds)
            ),
            None => format!("{percent} %"),
        }
    };
    Some(QueueSummary {
        counts,
        progress: fraction(bytes_done, bytes_total, all_done),
        rate,
    })
}

/// Adds numbers from a server without overflowing: the sum stops at `u64::MAX`.
///
/// @param values the numbers.
/// @return the sum.
fn saturating_sum(values: impl Iterator<Item = u64>) -> u64 {
    values.fold(0, u64::saturating_add)
}

/// What closing the window would stop.
///
/// @param rows the rows.
/// @return the counts.
pub fn busy_counts(rows: &[QueueRow]) -> BusyCounts {
    let mut counts = BusyCounts::default();
    for row in rows {
        match row.state {
            RowState::Running => counts.running += 1,
            RowState::Checking | RowState::Waiting | RowState::Asking | RowState::Paused => {
                counts.waiting += 1;
            }
            RowState::Editing => counts.editing.push(row.name.clone()),
            RowState::Done | RowState::Failed => {}
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use crate::transfer::tar_stream::StreamEnd;

    use super::{
        FileJob, FileOutcome, Queue, QueueRow, RowButton, RowLabel, RowRequest, RowState, TarJob,
        TarOutcome, Work, busy_counts, format_duration, format_queue_time_left, format_size,
        format_speed, format_time_left, fraction, summarize,
    };
    use crate::sftp::Folder;
    use crate::ssh::LogLevel;
    use crate::transfer::Direction;
    use crate::transfer::conflict::{
        ClashAnswer, DestEntry, Planned, PlannedFile, PlannedFolder, plan,
    };
    use crate::transfer::walk::{WalkEntry, WalkKind};

    fn request(name: &str, folder: bool) -> RowRequest {
        RowRequest {
            direction: Direction::Upload,
            sources: vec![format!("D:\\Photos\\{name}")],
            destination: Folder::remote(vec!["srv".to_owned()]),
            label: RowLabel::One {
                name: name.to_owned(),
                folder,
            },
        }
    }

    fn planned_file(relative: &[&str], size: u64, existing: Option<DestEntry>) -> PlannedFile {
        PlannedFile {
            relative: relative.iter().map(|part| (*part).to_owned()).collect(),
            source: format!("D:\\Photos\\{}", relative.join("\\")),
            size,
            modified: Some(1_000),
            existing,
            failed: None,
        }
    }

    fn folder_plan(name: &str, files: usize, size: u64) -> Planned {
        let mut taken = HashMap::new();
        taken.insert(Vec::new(), Vec::new());
        Planned {
            files: (0..files)
                .map(|index| planned_file(&[name, &format!("f{index}")], size, None))
                .collect(),
            folders: vec![PlannedFolder {
                relative: vec![name.to_owned()],
                modified: Some(500),
                create: true,
            }],
            taken,
        }
    }

    fn files(work: &[Work]) -> Vec<FileJob> {
        work.iter()
            .filter_map(|work| match work {
                Work::File(job) => Some(job.clone()),
                _ => None,
            })
            .collect()
    }

    /// Runs a queue's folder jobs by hand and gives back the file jobs it starts.
    fn start(queue: &mut Queue, now: Instant) -> Vec<FileJob> {
        let mut started = Vec::new();
        let mut work = queue.next_work(now);
        while !work.is_empty() {
            let mut handled_jobs = false;
            for item in work {
                match item {
                    Work::Folders { job, .. } => {
                        queue.folders_made(job, Vec::new(), now);
                        handled_jobs = true;
                    }
                    Work::File(job) => started.push(job),
                    Work::FolderTimes { job, .. } => {
                        queue.times_set(job, now);
                        handled_jobs = true;
                    }
                    Work::Check { .. } | Work::Tar(_) | Work::TarCleanup { .. } => {}
                }
            }
            if !handled_jobs {
                break;
            }
            work = queue.next_work(now);
        }
        started
    }

    fn check_row(queue: &mut Queue, planned: Planned, now: Instant) -> u64 {
        let work = queue.next_work(now);
        let row = work
            .iter()
            .find_map(|work| match work {
                Work::Check { row, .. } => Some(*row),
                _ => None,
            })
            .expect("a check starts");
        queue.checked(row, planned, Vec::new(), Some(true), now);
        row
    }

    fn row_of(queue: &Queue, now: Instant, index: usize) -> QueueRow {
        queue.rows(now)[index].clone()
    }

    #[test]
    fn sizes_speeds_and_times_are_written_out() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(5_347_738), "5.1 MB");
        assert_eq!(format_size(641_728_512), "612 MB");
        assert_eq!(format_size(186_368), "182 KB");
        assert_eq!(format_size(222_717_542), "212.4 MB");
        assert_eq!(format_speed(11_534_336), "11 MB/s");
        // Sizes from a server near u64::MAX (a sparse file) do not overflow.
        assert_eq!(format_size(u64::MAX), "16777216 TB");
        let near = u64::MAX - 1;
        assert!((fraction(near, u64::MAX, false) - 0.999).abs() < f32::EPSILON);
        assert_eq!(format_speed(11_953_766), "11.4 MB/s");
        assert_eq!(format_time_left(0), "1 s");
        assert_eq!(format_time_left(37), "37 s");
        assert_eq!(format_time_left(61), "2 min");
        assert_eq!(format_time_left(120), "2 min");
        assert_eq!(format_time_left(3_900), "1 h 5 min");
        assert_eq!(format_time_left(3_600), "1 h");
        assert_eq!(format_queue_time_left(12), "12 s left");
        assert_eq!(format_queue_time_left(170), "about 3 min left");
        assert_eq!(format_duration(Duration::from_millis(300)), "1 s");
        assert_eq!(format_duration(Duration::from_secs(54)), "54 s");
        assert_eq!(format_duration(Duration::from_secs(125)), "2 min 5 s");
    }

    #[test]
    fn the_parallel_limit_holds_with_rows_in_order() {
        let now = Instant::now();
        let mut queue = Queue::new(2);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        queue.add(request("Other", true));
        // Only one row is checked at a time.
        let first = queue.next_work(now);
        let checks = first
            .iter()
            .filter(|work| matches!(work, Work::Check { .. }))
            .count();
        assert_eq!(checks, 1);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Checking);
        assert_eq!(row_of(&queue, now, 0).status, "Checking…");
        assert_eq!(row_of(&queue, now, 1).state, RowState::Waiting);
        let Work::Check { row: holiday, .. } = first[0].clone() else {
            panic!("a check");
        };
        queue.checked(
            holiday,
            folder_plan("Holiday", 5, 100),
            Vec::new(),
            Some(true),
            now,
        );
        assert_eq!(row_of(&queue, now, 0).name, "Holiday/ (5 files)");
        // One row may use every slot; its folder job runs first.
        let mut running = start(&mut queue, now);
        assert_eq!(running.len(), 2);
        assert_eq!(queue.running_jobs(), 2);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Running);
        // The second row is checked ahead of the slots but waits for a free one.
        assert_eq!(row_of(&queue, now, 1).state, RowState::Checking);
        let other = row_of(&queue, now, 1).id;
        queue.checked(
            other,
            folder_plan("Other", 2, 100),
            Vec::new(),
            Some(true),
            now,
        );
        assert!(queue.next_work(now).is_empty());
        assert_eq!(row_of(&queue, now, 1).state, RowState::Waiting);
        // Finishing one file starts the next file of the first row, not the second row.
        let done = running.remove(0);
        done.progress.store(100, Ordering::Relaxed);
        let later = now + Duration::from_secs(1);
        queue.file_finished(done.job, FileOutcome::Done, later);
        let next = files(&queue.next_work(later));
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].row, holiday);
        assert_eq!(queue.running_jobs(), 2);
    }

    #[test]
    fn row_state_speed_and_summary_follow_the_files() {
        let start_time = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        check_row(&mut queue, folder_plan("Holiday", 2, 1_000_000), start_time);
        let jobs = start(&mut queue, start_time);
        assert_eq!(jobs.len(), 2);
        // Samples over 3 s with a fake clock: 500 000 bytes a second in all.
        for second in 0..=3_u64 {
            let now = start_time + Duration::from_secs(second);
            jobs[0].progress.store(second * 125_000, Ordering::Relaxed);
            jobs[1].progress.store(second * 125_000, Ordering::Relaxed);
            queue.sample(now);
        }
        let now = start_time + Duration::from_secs(3);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Running);
        assert_eq!(row.speed_bytes, 250_000);
        assert_eq!(row.speed, "244.1 KB/s");
        // 1 250 000 bytes left at 250 000 B/s.
        assert_eq!(row.status, "5 s");
        assert_eq!(row.button, Some(RowButton::Cancel));
        let summary = summarize(&queue.rows(now), false).expect("a summary");
        assert_eq!(summary.counts, "0 of 1 done");
        assert_eq!(summary.rate, "37 % · 244.1 KB/s · 5 s left");
        assert_eq!(
            summarize(&queue.rows(now), true).expect("a summary").rate,
            "37 % · paused"
        );
        for job in &jobs {
            job.progress.store(1_000_000, Ordering::Relaxed);
            queue.file_finished(job.job, FileOutcome::Done, now);
        }
        // The folder gets its time, then the row is done and logged.
        let work = queue.next_work(now);
        let Some(Work::FolderTimes { job, times, .. }) = work.first().cloned() else {
            panic!("folder times");
        };
        assert_eq!(times, vec![("/srv/Holiday".to_owned(), 500)]);
        queue.times_set(job, now);
        let row = row_of(&queue, now, 0);
        assert_eq!(
            (row.state, row.status.as_str(), row.button),
            (RowState::Done, "Done", None)
        );
        assert!((row.progress - 1.0).abs() < f32::EPSILON);
        let logs = queue.take_logs();
        assert_eq!(
            logs.last().map(|(_, line)| line.as_str()),
            Some("Done Holiday/ in 3 s (651 KB/s)")
        );
        let summary = summarize(&queue.rows(now), false).expect("a summary");
        assert_eq!(
            (summary.counts.as_str(), summary.rate.as_str()),
            ("1 of 1 done", "100 %")
        );
        queue.clear_finished();
        assert!(queue.is_empty());
        assert_eq!(summarize(&queue.rows(now), false), None);
    }

    #[test]
    fn a_failed_file_fails_its_row_and_retry_sends_only_the_rest() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        let row = check_row(&mut queue, folder_plan("Holiday", 3, 10), now);
        let jobs = start(&mut queue, now);
        assert_eq!(jobs.len(), 3);
        queue.file_finished(jobs[0].job, FileOutcome::Done, now);
        queue.file_finished(
            jobs[1].job,
            FileOutcome::Failed("Permission denied.".to_owned()),
            now,
        );
        queue.file_finished(jobs[2].job, FileOutcome::Done, now);
        let _ = start(&mut queue, now);
        let failed = row_of(&queue, now, 0);
        assert_eq!(failed.state, RowState::Failed);
        assert_eq!(failed.note, "1 of 3 files failed: Permission denied");
        assert_eq!(failed.button, Some(RowButton::Retry));
        let logs = queue.take_logs();
        assert!(logs.contains(&(
            LogLevel::Error,
            "D:\\Photos\\Holiday\\f1: Permission denied.".to_owned()
        )));
        assert_eq!(busy_counts(&queue.rows(now)).transfers(), 0);
        // Retry checks the row again: the finished files stay done, and a destination file
        // with the same size and time counts as done without asking.
        queue.retry_failed();
        assert_eq!(row_of(&queue, now, 0).state, RowState::Waiting);
        let mut plan = folder_plan("Holiday", 3, 10);
        plan.files[1].existing = Some(DestEntry {
            name: "f1".to_owned(),
            folder: false,
            size: 10,
            modified: Some(1_000),
        });
        plan.folders[0].create = false;
        let again = check_row(&mut queue, plan, now);
        assert_eq!(again, row);
        assert!(start(&mut queue, now).is_empty());
        let _ = start(&mut queue, now);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Done);
        assert!(queue.question().is_none());
    }

    #[test]
    fn a_disconnect_pauses_and_the_reconnect_restarts_from_the_beginning() {
        let now = Instant::now();
        let mut queue = Queue::new(2);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        queue.add(request("Later", true));
        check_row(&mut queue, folder_plan("Holiday", 3, 100), now);
        let jobs = start(&mut queue, now);
        assert_eq!(jobs.len(), 2);
        jobs[0].progress.store(60, Ordering::Relaxed);
        // The second row's check started with the files.
        assert_eq!(queue.rows(now)[1].state, RowState::Checking);
        let (stopped, stop_check) = queue.set_online(false);
        assert_eq!(stopped.len(), 2);
        assert!(stop_check);
        let rows = queue.rows(now);
        assert_eq!(rows[0].state, RowState::Paused);
        assert_eq!(rows[0].status, "Paused");
        assert_eq!(rows[1].state, RowState::Paused);
        assert_eq!(busy_counts(&rows).waiting, 2);
        assert!(queue.next_work(now).is_empty());
        // Reports of the stopped jobs change nothing.
        queue.file_finished(jobs[0].job, FileOutcome::Cancelled, now);
        assert_eq!(queue.rows(now)[0].state, RowState::Paused);
        // Back online: the files start again from 0 and look at the destination first.
        queue.set_online(true);
        let work = queue.next_work(now);
        assert!(work.iter().any(|work| matches!(work, Work::Check { .. })));
        let restarted = files(&work);
        assert_eq!(restarted.len(), 2);
        assert!(restarted.iter().all(|job| job.recheck));
        assert!(
            restarted
                .iter()
                .all(|job| job.progress.load(Ordering::Relaxed) == 0)
        );
        assert_eq!(queue.rows(now)[0].state, RowState::Running);
    }

    #[test]
    fn the_dialog_asks_one_clash_at_a_time_and_do_the_same_answers_the_rest() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        let there = |name: &str, modified: i64| {
            Some(DestEntry {
                name: name.to_owned(),
                folder: false,
                size: 1,
                modified: Some(modified),
            })
        };
        let mut plan = folder_plan("Holiday", 0, 0);
        plan.folders[0].create = false;
        plan.files = vec![
            planned_file(&["Holiday", "a.jpg"], 5, there("a.jpg", 900)),
            planned_file(&["Holiday", "b.jpg"], 5, None),
            planned_file(&["Holiday", "c.jpg"], 5, there("c.jpg", 1_000)),
            planned_file(&["Holiday", "d.jpg"], 5, there("d.jpg", 900)),
        ];
        plan.taken.insert(
            vec!["Holiday".to_owned()],
            vec![
                "a.jpg".to_owned(),
                "a (1).jpg".to_owned(),
                "c.jpg".to_owned(),
                "d.jpg".to_owned(),
            ],
        );
        check_row(&mut queue, plan, now);
        // The file without a clash goes while the dialog waits.
        let started = start(&mut queue, now);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].name, "b.jpg");
        assert_eq!(row_of(&queue, now, 0).state, RowState::Running);
        let question = queue.question().expect("a question");
        assert_eq!(question.name, "a.jpg");
        assert_eq!(question.folder, "/srv/Holiday");
        assert_eq!(question.others, 2);
        assert_eq!(question.free_name, "a (2).jpg");
        assert!(question.incoming_newer);
        assert_eq!(question.suggested, ClashAnswer::OverwriteIfNewer);
        // A stale answer is ignored.
        queue.answer(question.serial + 1, ClashAnswer::Skip, true);
        assert!(queue.question().is_some());
        // Keep both for this one only.
        queue.answer(question.serial, ClashAnswer::KeepBoth, false);
        let kept = files(&queue.next_work(now));
        assert_eq!(kept.len(), 1);
        assert_eq!(
            (kept[0].name.as_str(), kept[0].overwrite),
            ("a (2).jpg", false)
        );
        let second = queue.question().expect("the next question");
        assert_eq!((second.name.as_str(), second.others), ("c.jpg", 1));
        assert_eq!(second.suggested, ClashAnswer::KeepBoth);
        // Overwrite if newer for the rest: c.jpg is not newer (skipped), d.jpg is.
        queue.answer(second.serial, ClashAnswer::OverwriteIfNewer, true);
        let rest = files(&queue.next_work(now));
        assert_eq!(rest.len(), 1);
        assert_eq!((rest[0].name.as_str(), rest[0].overwrite), ("d.jpg", true));
        assert!(queue.question().is_none());
        let logs = queue.take_logs();
        assert!(logs.contains(&(
            LogLevel::Info,
            "Skipped c.jpg: not newer than the copy on the server".to_owned()
        )));
    }

    #[test]
    fn keep_both_never_picks_a_name_the_row_itself_creates() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        let file = |name: &str| WalkEntry {
            relative: vec!["Holiday".to_owned(), name.to_owned()],
            kind: WalkKind::File {
                source: format!("D:\\Photos\\Holiday\\{name}"),
                size: 5,
                modified: Some(2_000),
            },
        };
        let entries = vec![
            WalkEntry {
                relative: vec!["Holiday".to_owned()],
                kind: WalkKind::Folder { modified: None },
            },
            file("a.jpg"),
            file("a (1).jpg"),
        ];
        let mut listings = HashMap::new();
        listings.insert(
            Vec::new(),
            vec![DestEntry {
                name: "Holiday".to_owned(),
                folder: true,
                size: 0,
                modified: None,
            }],
        );
        listings.insert(
            vec!["Holiday".to_owned()],
            vec![DestEntry {
                name: "a.jpg".to_owned(),
                folder: false,
                size: 1,
                modified: Some(1_000),
            }],
        );
        let planned = plan(&entries, &listings, Direction::Upload);
        check_row(&mut queue, planned, now);
        let started = start(&mut queue, now);
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].name, "a (1).jpg");
        let question = queue.question().expect("a question");
        assert_eq!(question.free_name, "a (2).jpg");
        queue.answer(question.serial, ClashAnswer::KeepBoth, false);
        let kept = files(&queue.next_work(now));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].name, "a (2).jpg");
    }

    #[test]
    fn a_row_waiting_for_the_dialog_is_asking() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("IMG_1.jpg", false));
        let mut plan = Planned::default();
        plan.taken.insert(Vec::new(), vec!["IMG_1.jpg".to_owned()]);
        plan.files = vec![planned_file(
            &["IMG_1.jpg"],
            10,
            Some(DestEntry {
                name: "IMG_1.jpg".to_owned(),
                folder: false,
                size: 3,
                modified: None,
            }),
        )];
        check_row(&mut queue, plan, now);
        assert!(start(&mut queue, now).is_empty());
        let row = row_of(&queue, now, 0);
        assert_eq!(
            (row.state, row.status.as_str()),
            (RowState::Asking, "Asking…")
        );
        let question = queue.question().expect("a question");
        assert_eq!(question.others, 0);
        assert_eq!(question.others_text(), None);
        queue.answer(question.serial, ClashAnswer::Skip, false);
        let _ = start(&mut queue, now);
        // Skip leaves the file; it counts as done.
        assert_eq!(row_of(&queue, now, 0).state, RowState::Done);
    }

    #[test]
    fn cancel_removes_the_row_and_stops_its_work() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("IMG_1.jpg", false));
        queue.add(request("Holiday", true));
        let first = queue.next_work(now);
        let Some(Work::Check { row, .. }) = first.first().cloned() else {
            panic!("a check");
        };
        let mut plan = Planned::default();
        plan.taken.insert(Vec::new(), Vec::new());
        plan.files = vec![planned_file(&["IMG_1.jpg"], 10, None)];
        queue.checked(row, plan, Vec::new(), Some(false), now);
        let work = queue.next_work(now);
        let jobs = files(&work);
        assert_eq!(jobs.len(), 1);
        assert_eq!(row_of(&queue, now, 0).name, "IMG_1.jpg");
        let (stopped, stop_check) = queue.cancel(row).expect("the row");
        assert_eq!(stopped, vec![jobs[0].job]);
        assert!(!stop_check);
        assert_eq!(queue.len(), 1);
        assert_eq!(
            queue.take_logs().last(),
            Some(&(LogLevel::Info, "Cancelled IMG_1.jpg".to_owned()))
        );
        // The second row is being checked: cancelling it stops the check.
        let second = queue.rows(now)[0].id;
        assert_eq!(queue.cancel(second).map(|(_, check)| check), Some(true));
        assert!(queue.is_empty());
        assert!(queue.cancel(second).is_none());
    }

    #[test]
    fn a_single_failed_file_shows_its_reason() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("IMG_1.jpg", false));
        let work = queue.next_work(now);
        let Some(Work::Check { row, .. }) = work.first().cloned() else {
            panic!("a check");
        };
        queue.check_failed(row, "Permission denied.", now);
        let _ = start(&mut queue, now);
        let failed = row_of(&queue, now, 0);
        assert_eq!(failed.state, RowState::Failed);
        assert_eq!(failed.note, "Permission denied");
        let summary = summarize(&queue.rows(now), false).expect("a summary");
        assert_eq!(summary.counts, "0 of 1 done · 1 failed");
    }

    #[test]
    fn a_failure_found_by_the_check_of_a_retry_is_logged() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        check_row(&mut queue, folder_plan("Holiday", 1, 10), now);
        let jobs = start(&mut queue, now);
        queue.file_finished(
            jobs[0].job,
            FileOutcome::Failed("Connection lost.".to_owned()),
            now,
        );
        let _ = start(&mut queue, now);
        let _ = queue.take_logs();
        queue.retry_failed();
        let mut plan = folder_plan("Holiday", 1, 10);
        plan.files[0].failed = Some("The file is gone.".to_owned());
        check_row(&mut queue, plan, now);
        let _ = start(&mut queue, now);
        let _ = start(&mut queue, now);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Failed);
        assert!(queue.take_logs().contains(&(
            LogLevel::Error,
            "D:\\Photos\\Holiday\\f0: The file is gone.".to_owned()
        )));
    }

    #[test]
    fn the_summary_of_huge_rows_does_not_overflow() {
        let (mut rows, _) = crate::fixtures::queue_2_1b(false);
        for row in &mut rows {
            row.bytes_total = u64::MAX;
            row.bytes_done = u64::MAX / 2;
            row.speed_bytes = u64::MAX;
        }
        let summary = summarize(&rows, false).expect("a summary");
        assert!(summary.rate.starts_with("100 % · "), "{}", summary.rate);
    }

    #[test]
    fn busy_counts_split_running_from_waiting() {
        let (rows, _) = crate::fixtures::queue_2_1b(false);
        let busy = busy_counts(&rows);
        assert_eq!((busy.running, busy.waiting), (2, 1));
        assert!(busy.any());
        let (edit_rows, _) = crate::fixtures::queue_2_1f();
        let busy = busy_counts(&edit_rows);
        assert_eq!(busy.editing, vec!["config.php".to_owned()]);
        assert_eq!((busy.running, busy.waiting), (2, 1));
    }

    /// The first tar stream of some work.
    fn tar_job(work: &[Work]) -> Option<TarJob> {
        work.iter().find_map(|work| match work {
            Work::Tar(job) => Some(job.clone()),
            _ => None,
        })
    }

    /// A queue with tar found and one checked folder row of `count` files of `size` bytes.
    fn tar_queue(count: usize, size: u64) -> (Queue, Instant) {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.set_tar_found(Some(true));
        queue.add(request("Holiday", true));
        check_row(&mut queue, folder_plan("Holiday", count, size), now);
        (queue, now)
    }

    /// A tar outcome.
    fn outcome(
        end: StreamEnd,
        clashes: Vec<(usize, DestEntry)>,
        unreadable: Vec<(usize, String)>,
        whole: Option<HashSet<usize>>,
    ) -> TarOutcome {
        TarOutcome {
            end,
            clashes,
            unreadable,
            whole,
        }
    }

    #[test]
    fn the_tar_choice_needs_fifty_files_of_at_most_one_mib_on_average() {
        let (mut queue, now) = tar_queue(49, 20_000);
        assert_eq!(start(&mut queue, now).len(), 4, "one by one, four at once");
        assert!(!row_of(&queue, now, 0).name.contains("tar stream"));

        let (mut queue, now) = tar_queue(50, 20_000);
        let work = queue.next_work(now);
        let job = tar_job(&work).expect("a tar stream");
        assert_eq!(job.files.len(), 50);
        assert_eq!(job.destination, "/srv");
        assert_eq!(job.folders.len(), 1, "the stream makes the new folder");
        assert!(
            job.existing_folders.is_empty(),
            "a new folder needs no listing"
        );
        assert_eq!(work.len(), 1, "no folder job, no one-by-one file meanwhile");
        assert_eq!(queue.running_jobs(), 1, "the stream takes one slot");
        let row = row_of(&queue, now, 0);
        assert_eq!(row.name, "Holiday/ (50 files, tar stream)");
        assert_eq!(row.state, RowState::Running);
        assert!(queue.take_logs().contains(&(
            LogLevel::Info,
            "Upload Holiday/ as a tar stream (50 files, 976.6 KB)".to_owned()
        )));

        // An average of exactly 1 MiB still goes as a stream; one byte more does not.
        let (mut queue, now) = tar_queue(50, 1024 * 1024);
        assert!(tar_job(&queue.next_work(now)).is_some());
        let (mut queue, now) = tar_queue(50, 1024 * 1024 + 1);
        assert!(tar_job(&queue.next_work(now)).is_none());
    }

    #[test]
    fn clashing_files_are_taken_out_of_the_stream_and_go_after_it() {
        let clash = DestEntry {
            name: "f0".to_owned(),
            folder: false,
            size: 5,
            modified: Some(1),
        };
        // 52 files, 3 clash: 49 are left, so they go one by one.
        let mut few = folder_plan("Holiday", 52, 1_000);
        for file in few.files.iter_mut().take(3) {
            file.existing = Some(clash.clone());
        }
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.set_tar_found(Some(true));
        queue.add(request("Holiday", true));
        check_row(&mut queue, few, now);
        assert!(tar_job(&queue.next_work(now)).is_none());

        // 53 files, 3 clash: 50 go in the stream, the 3 ask afterwards.
        let mut many = folder_plan("Holiday", 53, 1_000);
        for file in many.files.iter_mut().take(3) {
            file.existing = Some(clash.clone());
        }
        many.folders[0].create = false;
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.set_tar_found(Some(true));
        queue.add(request("Holiday", true));
        check_row(&mut queue, many, now);
        let job = tar_job(&queue.next_work(now)).expect("a tar stream");
        assert_eq!(job.files.len(), 50);
        let clashing = ["f0", "f1", "f2"];
        assert!(
            job.files
                .iter()
                .all(|file| !clashing.contains(&file.relative[1].as_str()))
        );
        assert_eq!(job.existing_folders, vec!["/srv/Holiday".to_owned()]);
        assert!(
            queue.question().is_none(),
            "nothing asks while the stream runs"
        );
        job.progress.store(25_000, Ordering::Relaxed);
        assert_eq!(row_of(&queue, now, 0).bytes_done, 25_000);
        assert!(queue.tar_finished(
            job.job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now + Duration::from_secs(2),
        ));
        assert!(queue.take_logs().contains(&(
            LogLevel::Info,
            "Done the tar stream of Holiday/ in 2 s (12.2 KB/s)".to_owned()
        )));
        let _ = queue.next_work(now);
        let question = queue.question().expect("the clashes ask now");
        assert_eq!(question.others, 2);
        queue.answer(question.serial, ClashAnswer::Overwrite, true);
        let after = start(&mut queue, now);
        assert_eq!(after.len(), 3);
        assert!(after.iter().all(|job| job.overwrite));
    }

    #[test]
    fn a_file_that_appeared_before_the_stream_asks_instead() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar stream");
        let appeared = DestEntry {
            name: "f7".to_owned(),
            folder: false,
            size: 3,
            modified: Some(1),
        };
        queue.tar_finished(
            job.job,
            outcome(
                StreamEnd::Finished,
                vec![(7, appeared)],
                vec![(8, "Permission denied.".to_owned())],
                None,
            ),
            now,
        );
        let _ = queue.next_work(now);
        let question = queue.question().expect("the new clash asks");
        assert_eq!(question.name, "f7");
        assert!(queue.take_logs().contains(&(
            LogLevel::Error,
            "D:\\Photos\\Holiday\\f8: Permission denied.".to_owned()
        )));
    }

    #[test]
    fn no_tar_without_the_probe_and_never_for_downloads() {
        // The probe has not answered: the row waits.
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        check_row(&mut queue, folder_plan("Holiday", 60, 1_000), now);
        assert!(queue.next_work(now).is_empty());
        assert_eq!(row_of(&queue, now, 0).state, RowState::Waiting);
        // No tar on the server: one by one.
        queue.set_tar_found(Some(false));
        let work = queue.next_work(now);
        assert!(tar_job(&work).is_none());
        assert!(!work.is_empty());
        assert!(!row_of(&queue, now, 0).name.contains("tar stream"));

        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.set_tar_found(Some(true));
        let mut download = request("Holiday", true);
        download.direction = Direction::Download;
        download.destination = Folder::local("D:", vec!["Photos".to_owned()]);
        queue.add(download);
        check_row(&mut queue, folder_plan("Holiday", 60, 1_000), now);
        assert!(tar_job(&queue.next_work(now)).is_none());
    }

    #[test]
    fn a_failed_stream_keeps_the_whole_files_and_retry_sends_the_rest_one_by_one() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar stream");
        let reason = "tar: f30: Cannot write: No space left on device";
        queue.tar_finished(
            job.job,
            outcome(
                StreamEnd::Failed(reason.to_owned()),
                Vec::new(),
                Vec::new(),
                Some((0..30).collect()),
            ),
            now,
        );
        // The folder step runs again for the one-by-one files, then the row fails.
        let _ = start(&mut queue, now);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Failed);
        assert_eq!(row.note, format!("20 of 50 files failed: {reason}"));
        assert!(queue.take_logs().contains(&(
            LogLevel::Error,
            format!("Failed the tar stream of Holiday/: {reason}")
        )));

        queue.retry(row.id);
        let mut again = folder_plan("Holiday", 50, 1_000);
        again.folders[0].create = false;
        for file in again.files.iter_mut().take(30) {
            file.existing = Some(DestEntry {
                name: file.relative[1].clone(),
                folder: false,
                size: 1_000,
                modified: Some(1_000),
            });
        }
        check_row(&mut queue, again, now);
        let work = queue.next_work(now);
        assert!(tar_job(&work).is_none(), "the rest goes one by one");
        let sent = files(&work);
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0].name, "f30");
        assert_eq!(row_of(&queue, now, 0).bytes_done, 30_000);
    }

    #[test]
    fn a_disconnect_during_the_stream_cleans_up_first_then_goes_one_by_one() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar stream");
        let (stopped, _) = queue.set_online(false);
        assert_eq!(stopped, vec![job.job]);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Paused);
        // The stopped stream's late answer changes nothing.
        assert!(!queue.tar_finished(
            job.job,
            outcome(StreamEnd::Stopped, Vec::new(), Vec::new(), None),
            now,
        ));

        queue.set_online(true);
        let work = queue.next_work(now);
        let Some(Work::TarCleanup {
            job: cleanup,
            files,
            ..
        }) = work.first().cloned()
        else {
            panic!("the clean-up goes first: {work:?}");
        };
        assert_eq!(files.len(), 50);
        assert_eq!(files[0], ("/srv/Holiday/f0".to_owned(), 1_000));
        assert_eq!(work.len(), 1);
        assert!(
            queue.next_work(now).is_empty(),
            "the row waits for its clean-up"
        );
        // The server could not be reached: it runs again.
        queue.tar_cleaned(cleanup, false, now);
        let Some(Work::TarCleanup { job: cleanup, .. }) = queue.next_work(now).first().cloned()
        else {
            panic!("the clean-up runs again");
        };
        queue.tar_cleaned(cleanup, true, now);
        let restarted = start(&mut queue, now);
        assert_eq!(restarted.len(), 4);
        assert!(restarted.iter().all(|job| job.recheck));
        assert_eq!(
            row_of(&queue, now, 0).name,
            "Holiday/ (50 files, tar stream)"
        );
    }

    #[test]
    fn cancel_hands_a_pending_clean_up_to_the_window() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar stream");
        let row = row_of(&queue, now, 0).id;
        // Cancel while the stream runs: the stream cleans up itself.
        let (stopped, _) = queue.cancel(row).expect("the row");
        assert_eq!(stopped, vec![job.job]);
        assert!(queue.take_cleanups().is_empty());

        let (mut queue, now) = tar_queue(50, 1_000);
        let _ = queue.next_work(now);
        let row = row_of(&queue, now, 0).id;
        let _ = queue.set_online(false);
        let _ = queue.cancel(row).expect("the row");
        let cleanups = queue.take_cleanups();
        assert_eq!(cleanups.len(), 1);
        assert_eq!(cleanups[0].len(), 50);
    }
}
