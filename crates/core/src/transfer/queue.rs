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
use super::conflict::{
    self, ClashAnswer, DestEntry, FileExistsQuestion, Planned, Resolution, same_size_and_time,
};
use super::journal::{self, JournalAnswer, JournalFile, JournalRow};
use super::resume::{self, FileTrack, PartFile};
use super::tar_stream::{self, SentFile, SharedReport, StreamEnd, StreamFile, StreamFolder};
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
    /// The connection is lost, or the user paused the row.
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

/// A button at the end of a queue row (screen 2.1g).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowButton {
    /// Checking, Waiting, Asking, Running (tooltip "Pause").
    Pause,
    /// Paused (tooltip "Resume").
    Resume,
    /// Checking, Waiting, Asking, Running, Paused.
    Cancel,
    /// Failed.
    Retry,
    /// Editing.
    Stop,
}

/// The pause or resume button of the Queue tab's header (screen 2.1g).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllButton {
    /// Pause all: some row can be paused.
    PauseAll,
    /// Resume all: no row can be paused and some row is paused.
    ResumeAll,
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
    /// The buttons at the end of the row, in order (Pause or Resume, then Cancel).
    pub buttons: Vec<RowButton>,
    /// Bytes of the row that are done (finished, skipped or written so far).
    pub bytes_done: u64,
    /// Bytes of the row in all.
    pub bytes_total: u64,
    /// Bytes per second over the last 3 s while Running, else 0.
    pub speed_bytes: u64,
    /// The files of the row that are done (tar batch files count when their batch unpacks).
    pub files_done: usize,
    /// The files of the row in all; 0 while they are not known.
    pub files_total: usize,
    /// The number of files is known (Checking has ended, or the row is one file).
    pub files_known: bool,
    /// Paused because the connection is lost, not by the user: Resume is off ("Waiting for the
    /// connection") until it comes back.
    pub waiting_for_connection: bool,
}

/// The summary next to the Queue tab: "1 of 5 done · 1 failed", a bar, "38 % · 14.6 MB/s · about
/// 1 min left".
#[derive(Debug, Clone, PartialEq)]
pub struct QueueSummary {
    /// "1 of 5 done · 340 of 2 100 files · 1 failed · 2 paused · 1 open for editing" (zero
    /// parts left out); the file total has a "+" while a row's files are not counted yet.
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
    /// The size and time of the destination file the overwrite was agreed for: a restart that
    /// finds another one there asks again.
    pub agreed: Option<(u64, Option<i64>)>,
    /// The part file an earlier try left: the job goes on from it when it still matches.
    pub resume: Option<PartFile>,
    /// Bytes written so far by this try; the job adds to it.
    pub progress: Arc<AtomicU64>,
    /// What this try finds out while it runs (its part file, where it went on from).
    pub track: Arc<FileTrack>,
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
    /// Send small files of an upload row as one tar batch (one slot).
    Tar(TarJob),
    /// Delete the half copies a batch left when tar was cut by a lost connection, before the
    /// row's other work goes on.
    TarCleanup {
        job: JobId,
        row: RowId,
        /// The batch's files.
        files: Vec<SentFile>,
    },
}

/// Small files of an upload row as one tar batch, as the window's task runs it.
#[derive(Debug, Clone)]
pub struct TarJob {
    pub job: JobId,
    pub row: RowId,
    /// The remote folder the archive's paths are below.
    pub destination: String,
    /// The new folders the batch's files need, parents first, plus (in the row's first batch)
    /// the new folders no file needs, such as empty ones.
    pub folders: Vec<StreamFolder>,
    pub files: Vec<StreamFile>,
    /// The same files as they end up on the server, for the clean-up after tar failed.
    pub sent: Vec<SentFile>,
    /// Folders listed again before the upload (full paths): a file that appeared since
    /// Checking goes through the dialog instead, and on a restart a file already there with the
    /// same size and time counts as done.
    pub existing_folders: Vec<String>,
    /// An overwrite batch: unpacked with `-p` and without `-k`.
    pub overwrite: bool,
    /// A restart after a lost connection: files already there with the same size and time
    /// count as done.
    pub recheck: bool,
    /// File bytes uploaded so far; the job sets it.
    pub progress: Arc<AtomicU64>,
    /// Set by the job when tar starts unpacking: from then on a lost connection may have left
    /// half copies.
    pub unpacking: Arc<AtomicBool>,
    /// What tar prints while it unpacks; the clean-up of a failed or cut unpack looks only at
    /// the files tar named.
    pub report: SharedReport,
}

impl TarJob {
    /// The full remote path of one of the batch's files.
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

/// How a tar batch ended, as the window's task reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TarOutcome {
    pub end: StreamEnd,
    /// Files that the destination had before the batch started (index in the job's files and
    /// what is there): they go one by one through the dialog.
    pub clashes: Vec<(usize, DestEntry)>,
    /// Files of a restarted batch already there with the same size and time (indexes in the
    /// job's files): done.
    pub already: Vec<usize>,
    /// Files that could not be opened (index in the job's files, reason).
    pub unreadable: Vec<(usize, String)>,
    /// When the batch failed, the files that are whole on the server (indexes in the job's
    /// files; empty when the archive was never unpacked); the others were deleted. None when
    /// the clean-up could not run (it runs again later).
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
    /// Stopped by Cancel, Pause, a disconnect or the window closing.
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

impl Row {
    /// The name shown and logged: "IMG_1.jpg", "Holiday/ (128 files)", "412 files". With
    /// `counting` it shows the files done so far while the row is in progress: "Holiday/ (37 of 128
    /// files)", "412 files (37 of 412, tar stream)". A single file has no count.
    ///
    /// @param counting true to show "<done> of" in the brackets.
    /// @return the name.
    fn label(&self, counting: bool) -> String {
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
    /// when its batch has unpacked. The count is taken from the files' states each time, so a
    /// stop or a retry needs no separate recount.
    ///
    /// @return the number of files done.
    fn files_done(&self) -> usize {
        self.items
            .iter()
            .filter(|item| matches!(item.state, ItemState::Done | ItemState::Skipped))
            .count()
    }

    /// The number of files of the row and whether it is known: a folder or a group of files
    /// is known after Checking, a single file always.
    ///
    /// @return (files, known).
    fn files_total(&self) -> (usize, bool) {
        match &self.request.label {
            RowLabel::One { folder: false, .. } => (1, true),
            _ => (self.items.len(), self.phase == Phase::Ready),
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
            && self.tar_cleanups.is_empty()
            && self.batches.is_empty()
    }

    /// Tells whether any of the row's work runs.
    ///
    /// @return true while a file, folder, time, tar batch or clean-up job runs.
    fn running(&self) -> bool {
        matches!(self.folders_step, Step::Running(_))
            || matches!(self.times_step, Step::Running(_))
            || !self.batches.is_empty()
            || self
                .tar_cleanups
                .iter()
                .any(|cleanup| matches!(cleanup, Cleanup::Running(..)))
            || self
                .items
                .iter()
                .any(|item| matches!(item.state, ItemState::Running(_)))
    }

    /// The file bytes the running tar batches uploaded so far.
    ///
    /// @return the bytes, 0 without a batch.
    fn stream_bytes(&self) -> u64 {
        saturating_sum(
            self.batches
                .iter()
                .map(|batch| batch.progress.load(Ordering::Relaxed)),
        )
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

    /// The bytes done and in all, for the bar. A file that went on from its part file counts
    /// the bytes that were already there as done.
    ///
    /// @return (done, total).
    fn bytes(&self) -> (u64, u64) {
        let mut done: u64 = self.stream_bytes();
        let mut total = 0;
        for item in &self.items {
            total = item.size.saturating_add(total);
            done = done.saturating_add(match item.state {
                ItemState::Done | ItemState::Skipped => item.size,
                ItemState::Running(_) => item
                    .resumed_at()
                    .saturating_add(item.running_bytes())
                    .min(item.size),
                _ => 0,
            });
        }
        (done.min(total), total)
    }

    /// The bytes the running files of the row found already there when they went on.
    ///
    /// @return the bytes, 0 when no running file went on from a part file.
    fn running_resumed(&self) -> u64 {
        saturating_sum(self.items.iter().map(Item::resumed_at))
    }

    /// Tells whether the user can pause the row now.
    ///
    /// @return true while the row is not finished and not paused by the user.
    fn can_pause(&self) -> bool {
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
    fn stop_work(&mut self, everything: bool) -> Vec<JobId> {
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
        for item in &mut self.items {
            let ItemState::Running(job) = item.state else {
                continue;
            };
            if unpacking.contains(&job) {
                continue;
            }
            if !stopped.contains(&job) {
                stopped.push(job);
            }
            self.moved_finished = self.moved_finished.saturating_add(item.running_bytes());
            item.written = item.resumed_at().saturating_add(item.running_bytes());
            item.state = ItemState::Pending;
            item.recheck = true;
            item.progress = None;
        }
        self.samples.clear();
        stopped
    }

    /// The items of a batch tar may have written (named on its output and not refused).
    ///
    /// @param indexes the batch's item indexes.
    /// @param report what tar printed.
    /// @return the item indexes tar may have written, in order.
    fn written_items(&self, indexes: &[usize], report: &SharedReport) -> Vec<usize> {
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
    fn stream_files(&self, indexes: &[usize]) -> Vec<SentFile> {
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
    fn new_folders_of(&self, indexes: &[usize]) -> Vec<StreamFolder> {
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

    /// The new folders no file of the row needs (empty ones, and folders with only such
    /// folders inside), parents first.
    ///
    /// @return the folders.
    fn extra_new_folders(&self) -> Vec<StreamFolder> {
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
    fn one_by_one_folders(&self) -> Vec<Vec<String>> {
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
                .find(|row| row.phase == Phase::NeedsCheck && !row.user_paused)
        {
            row.phase = Phase::Checking;
            self.checking = Some(row.id);
            work.push(Work::Check {
                row: row.id,
                request: row.request.clone(),
            });
        }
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
        if row.phase != Phase::Ready || row.ended || row.user_paused {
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
        for item_index in 0..item_count {
            if free == 0 {
                return 0;
            }
            let one_by_one = self
                .rows
                .get(index)
                .and_then(|row| row.items.get(item_index))
                .is_some_and(|item| item.route == Route::OneByOne);
            if !one_by_one || !self.prepare_item(index, item_index) {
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
            let track = Arc::new(FileTrack::default());
            item.settle_part();
            item.state = ItemState::Running(job);
            item.progress = Some(progress.clone());
            item.track = Some(track.clone());
            let agreed = if item.overwrite {
                item.existing
                    .as_ref()
                    .map(|existing| (existing.size, existing.modified))
            } else {
                None
            };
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
                agreed,
                resume: item.part.clone(),
                progress,
                track,
            }));
            self.jobs.insert(job, row_id);
            self.start_row(index, now);
            free -= 1;
        }
        let Some(row) = self.rows.get(index) else {
            return free;
        };
        // Batches change the times tar gave the folders, so every new folder gets its time at
        // the very end, deepest first.
        if free > 0
            && row.times_step == Step::Todo
            && row.batches.is_empty()
            && row.items.iter().all(Item::finished)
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

    /// Starts the clean-ups of a row's cut unpacks while slots are free.
    ///
    /// @param index the row's index.
    /// @param free the free slots.
    /// @param work where started work goes.
    /// @return the slots still free.
    fn start_cleanups(&mut self, index: usize, mut free: usize, work: &mut Vec<Work>) -> usize {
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
    fn decide_tar(&mut self, index: usize) -> bool {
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
    fn start_batches(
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
    fn next_batch(&self, index: usize) -> Option<(Vec<usize>, bool)> {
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
    fn start_batch(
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
                let mut folders = row.new_folders_of(items);
                if row.extra_folders == Step::Todo {
                    let extra = row.extra_new_folders();
                    folders = row
                        .folders
                        .iter()
                        .filter(|(relative, _, _)| {
                            folders
                                .iter()
                                .chain(&extra)
                                .any(|folder| folder.relative == *relative)
                        })
                        .map(|(relative, modified, _)| StreamFolder {
                            relative: relative.clone(),
                            modified: *modified,
                        })
                        .collect();
                    row.extra_folders = Step::Running(job);
                }
                tar_job.folders = folders;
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
                if let Some(item) = row.items.get_mut(*item_index) {
                    item.state = ItemState::Running(job);
                    item.progress = None;
                }
            }
            row.tar = true;
            row.batches.push(RunningBatch {
                job,
                items: items.to_vec(),
                progress,
                unpacking,
                report,
            });
            self.jobs.insert(job, row.id);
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
    fn open_question(&mut self) {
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

    /// One row as the Queue tab shows it.
    ///
    /// @param row the row.
    /// @param now the time.
    /// @return the row.
    fn view(&self, row: &Row, now: Instant) -> QueueRow {
        let (bytes_done, bytes_total) = row.bytes();
        let resumed = row.running_resumed();
        let note = if row.finished() {
            failure_note(row).unwrap_or_default()
        } else if let Some(on_disk) = row.interrupted {
            if on_disk > 0 {
                format!(
                    "interrupted, {} {}",
                    format_size(on_disk),
                    row.request.direction.destination_place()
                )
            } else {
                "interrupted".to_owned()
            }
        } else if resumed > 0 {
            format!("resumed at {}", format_size(resumed))
        } else {
            String::new()
        };
        let state = if row.finished() {
            if failure_note(row).is_some() {
                RowState::Failed
            } else {
                RowState::Done
            }
        } else if row.paused || row.user_paused {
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
        let (files_total, files_known) = row.files_total();
        let counting = files_known
            && matches!(
                state,
                RowState::Running | RowState::Asking | RowState::Paused
            );
        QueueRow {
            id: row.id,
            icon: match row.request.direction {
                Direction::Upload => RowIcon::Upload,
                Direction::Download => RowIcon::Download,
            },
            name: row.label(counting),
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
            buttons: buttons_for(state),
            bytes_done,
            bytes_total,
            speed_bytes,
            files_done: if files_known { row.files_done() } else { 0 },
            files_total: if files_known { files_total } else { 0 },
            files_known,
            waiting_for_connection: state == RowState::Paused && !row.user_paused,
        }
    }
}

/// The queue's side of the journal (docs/spec.md, Milestone 9, "The journal").
impl Queue {
    /// The unfinished rows as the journal keeps them: every row that is not done (failed rows
    /// too, so their part files stay known), with its started, answered and skipped files.
    ///
    /// @return the rows.
    pub fn journal_rows(&self) -> Vec<JournalRow> {
        self.rows
            .iter()
            .filter(|row| !row.finished() || failure_note(row).is_some())
            .map(journal_row)
            .collect()
    }

    /// Takes back rows a journal kept: they come back paused, with the note "interrupted", and
    /// are checked again on Resume; their part files and answers wait for that check.
    ///
    /// @param rows the journal rows.
    /// @return how many rows were added.
    pub fn restore(&mut self, rows: Vec<JournalRow>) -> usize {
        let mut added = 0;
        for kept in rows {
            // A journal that does not hold what PenSSH writes is never acted on.
            if let Err(reason) = journal::check_row(&kept) {
                let line =
                    format!("An unfinished transfer kept from last time was left out: {reason}.");
                self.logs.push((LogLevel::Warning, line));
                continue;
            }
            let Some(request) = request_of(&kept) else {
                continue;
            };
            let direction = request.direction;
            let id = self.add(request);
            let Some(row) = self.rows.iter_mut().find(|row| row.id == id) else {
                continue;
            };
            let mut on_disk: u64 = 0;
            for file in kept.files {
                let carried = carried_of(&file);
                if carried.part.is_some() {
                    on_disk = on_disk.saturating_add(carried.written);
                }
                row.carried.insert(file.relative, carried);
            }
            row.restored = true;
            row.user_paused = true;
            row.interrupted = Some(on_disk);
            let line = format!(
                "{} {} did not finish last time; it waits for Resume.",
                direction.verb(),
                row.short_label()
            );
            self.logs.push((LogLevel::Info, line));
            added += 1;
        }
        added
    }

    /// The rows taken back from a journal that were not resumed yet (the banner of 2.1h).
    ///
    /// @return how many.
    pub fn restored_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.interrupted.is_some())
            .count()
    }

    /// Discard (2.1h): removes the rows taken back that were not resumed; their part files are
    /// handed over to be deleted ([`Queue::take_dropped_parts`]).
    ///
    /// @return how many rows were removed.
    pub fn discard_restored(&mut self) -> usize {
        let (gone, kept): (Vec<Row>, Vec<Row>) = std::mem::take(&mut self.rows)
            .into_iter()
            .partition(|row| row.interrupted.is_some());
        self.rows = kept;
        for row in &gone {
            let direction = row.request.direction;
            for carried in row.carried.values() {
                if let Some(part) = carried.part.clone() {
                    self.dropped_parts.push((direction, part));
                }
            }
        }
        if !gone.is_empty() {
            let line = format!("Discarded {} unfinished transfers", gone.len());
            self.logs.push((LogLevel::Info, line));
        }
        gone.len()
    }
}

/// A row as the journal keeps it.
///
/// @param row the row.
/// @return the journal row.
fn journal_row(row: &Row) -> JournalRow {
    let (kind, name, count) = match &row.request.label {
        RowLabel::One { name, folder } => {
            let kind = if *folder { "folder" } else { "file" };
            (kind, name.clone(), 0)
        }
        RowLabel::Files(count) => ("files", String::new(), *count),
    };
    let mut files: Vec<JournalFile> = row
        .items
        .iter()
        .filter_map(|item| {
            let carried = item.carried();
            let kept = carried.part.is_some()
                || carried.answer.is_some()
                || carried.finished == Some(ItemState::Skipped);
            kept.then(|| {
                let destination = row.folder_of(&item.relative).path_of(&item.name);
                journal_file(
                    item.relative.clone(),
                    &carried,
                    item.source.clone(),
                    destination,
                )
            })
        })
        .collect();
    // Files not checked again yet keep what an earlier journal gave them.
    for (relative, carried) in &row.carried {
        let source = carried_source(row, relative);
        let destination = row
            .folder_of(relative)
            .path_of(&carried.answer.as_ref().map_or_else(
                || relative.last().cloned().unwrap_or_default(),
                |answer| answer.name.clone(),
            ));
        files.push(journal_file(relative.clone(), carried, source, destination));
    }
    files.sort_by(|first, second| first.relative.cmp(&second.relative));
    JournalRow {
        upload: row.request.direction == Direction::Upload,
        sources: row.request.sources.clone(),
        drive: row.request.destination.drive.clone(),
        folder: row.request.destination.parts.clone(),
        kind: kind.to_owned(),
        name,
        count,
        paused: row.user_paused,
        files,
    }
}

/// The source path of a file that was not checked again yet: the picked source it is under.
///
/// @param row the row.
/// @param relative its path under the destination.
/// @return the source path, or empty when unknown.
fn carried_source(row: &Row, relative: &[String]) -> String {
    let separator = match row.request.direction {
        Direction::Upload => "\\",
        Direction::Download => "/",
    };
    let Some(first) = relative.first() else {
        return String::new();
    };
    let picked = row.request.sources.iter().find(|source| {
        source
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|name| name == first)
    });
    match picked {
        Some(source) => {
            let mut path = source.clone();
            for part in relative.iter().skip(1) {
                path.push_str(separator);
                path.push_str(part);
            }
            path
        }
        None => String::new(),
    }
}

/// A file as the journal keeps it.
///
/// @param relative its path under the destination.
/// @param carried what it keeps.
/// @param source its source path.
/// @param destination its destination path.
/// @return the journal file.
fn journal_file(
    relative: Vec<String>,
    carried: &Carried,
    source: String,
    destination: String,
) -> JournalFile {
    JournalFile {
        relative,
        source,
        destination,
        size: carried
            .part
            .as_ref()
            .map_or(carried.facts.0, |part| part.size),
        modified: carried
            .part
            .as_ref()
            .map_or(carried.facts.1, |part| part.modified),
        part: carried.part.as_ref().map(|part| part.path.clone()),
        written: carried.written,
        answer: carried.answer.as_ref().map(|answer| JournalAnswer {
            existing_size: answer.existing.size,
            existing_modified: answer.existing.modified,
            overwrite: answer.overwrite,
            name: answer.name.clone(),
        }),
        skipped: carried.finished == Some(ItemState::Skipped),
    }
}

/// What the user picked for a row a journal kept.
///
/// @param kept the journal row.
/// @return the request, or None for a row kind this PenSSH does not know.
fn request_of(kept: &JournalRow) -> Option<RowRequest> {
    let label = match kept.kind.as_str() {
        "file" | "folder" => RowLabel::One {
            name: kept.name.clone(),
            folder: kept.kind == "folder",
        },
        "files" => RowLabel::Files(kept.count),
        _ => return None,
    };
    if kept.sources.is_empty() {
        return None;
    }
    Some(RowRequest {
        direction: if kept.upload {
            Direction::Upload
        } else {
            Direction::Download
        },
        sources: kept.sources.clone(),
        destination: Folder {
            drive: kept.drive.clone(),
            parts: kept.folder.clone(),
        },
        label,
    })
}

/// What a file a journal kept carries into its row's next check.
///
/// @param file the journal file.
/// @return the kept facts.
fn carried_of(file: &JournalFile) -> Carried {
    let name = file.relative.last().cloned().unwrap_or_default();
    Carried {
        finished: file.skipped.then_some(ItemState::Skipped),
        part: file.part.as_ref().map(|path| PartFile {
            path: path.clone(),
            size: file.size,
            modified: file.modified,
        }),
        written: file.written,
        facts: (file.size, file.modified),
        answer: file.answer.as_ref().map(|answer| Answered {
            existing: DestEntry {
                name,
                folder: false,
                size: answer.existing_size,
                modified: answer.existing_modified,
                permissions: None,
            },
            overwrite: answer.overwrite,
            name: answer.name.clone(),
        }),
    }
}

/// The buttons of a row in a state (screen 2.1g).
///
/// @param state the state.
/// @return the buttons in order; none for Done.
pub fn buttons_for(state: RowState) -> Vec<RowButton> {
    match state {
        RowState::Checking | RowState::Waiting | RowState::Asking | RowState::Running => {
            vec![RowButton::Pause, RowButton::Cancel]
        }
        RowState::Paused => vec![RowButton::Resume, RowButton::Cancel],
        RowState::Done => Vec::new(),
        RowState::Failed => vec![RowButton::Retry],
        RowState::Editing => vec![RowButton::Stop],
    }
}

/// The pause or resume button of the Queue tab's header: Pause all while any row can be
/// paused, otherwise Resume all while any row is paused.
///
/// @param rows the rows.
/// @return the button, or None.
pub fn all_button(rows: &[QueueRow]) -> Option<AllButton> {
    if rows
        .iter()
        .any(|row| row.buttons.contains(&RowButton::Pause))
    {
        Some(AllButton::PauseAll)
    } else if rows.iter().any(|row| row.state == RowState::Paused) {
        Some(AllButton::ResumeAll)
    } else {
        None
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

/// Writes a count with a space between thousands: 2100 becomes "2 100".
///
/// @param value the count.
/// @return the text.
pub fn group_thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(digit);
    }
    grouped
}

/// "1 file", "1 280 files": like `files_text` with a space between thousands, for row texts.
///
/// @param count the count.
/// @return the text.
fn files_text_grouped(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{} files", group_thousands(count))
    }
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

/// "1 tar batch", "3 tar batches".
///
/// @param count the number of batches.
/// @return the text.
fn batches_text(count: usize) -> String {
    if count == 1 {
        "1 tar batch".to_owned()
    } else {
        format!("{count} tar batches")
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
    let files_done: usize = transfers.iter().map(|row| row.files_done).sum();
    let files_total: usize = transfers.iter().map(|row| row.files_total).sum();
    let uncounted = transfers.iter().any(|row| !row.files_known);
    if files_total > 0 || uncounted {
        counts.push_str(&format!(
            " · {} of {}{} {}",
            group_thousands(files_done),
            group_thousands(files_total),
            if uncounted { "+" } else { "" },
            if files_total == 1 && !uncounted {
                "file"
            } else {
                "files"
            }
        ));
    }
    if failed > 0 {
        counts.push_str(&format!(" · {failed} failed"));
    }
    let paused_rows = transfers
        .iter()
        .filter(|row| row.state == RowState::Paused)
        .count();
    // While the connection is lost the rate says "paused" instead (screen 2.5).
    if paused_rows > 0 && !paused {
        counts.push_str(&format!(" · {paused_rows} paused"));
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
    } else if paused_rows > 0 {
        // Paused rows do not move: no time left, only the speed while something runs.
        if speed > 0 {
            format!("{percent} % · {}", format_speed(speed))
        } else {
            format!("{percent} %")
        }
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

    use crate::transfer::tar_stream::{StreamEnd, StreamFile, TarReport};

    use super::{
        AllButton, FileJob, FileOutcome, Queue, QueueRow, RowButton, RowLabel, RowRequest,
        RowState, TarJob, TarOutcome, Work, all_button, busy_counts, buttons_for, format_duration,
        format_queue_time_left, format_size, format_speed, format_time_left, fraction, summarize,
    };
    use crate::sftp::Folder;
    use crate::ssh::LogLevel;
    use crate::transfer::Direction;
    use crate::transfer::conflict::{
        ClashAnswer, DestEntry, Planned, PlannedFile, PlannedFolder, plan,
    };
    use crate::transfer::resume::PartFile;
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
        assert_eq!(row.buttons, vec![RowButton::Pause, RowButton::Cancel]);
        let summary = summarize(&queue.rows(now), false).expect("a summary");
        assert_eq!(summary.counts, "0 of 1 done · 0 of 2 files");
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
            (row.state, row.status.as_str(), row.buttons.clone()),
            (RowState::Done, "Done", Vec::new())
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
            ("1 of 1 done · 2 of 2 files", "100 %")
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
        assert_eq!(failed.buttons, vec![RowButton::Retry]);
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
            permissions: None,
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
    fn a_disconnect_pauses_and_the_reconnect_goes_on_from_the_part_files() {
        let now = Instant::now();
        let mut queue = Queue::new(2);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        queue.add(request("Later", true));
        check_row(&mut queue, folder_plan("Holiday", 3, 100), now);
        let jobs = start(&mut queue, now);
        assert_eq!(jobs.len(), 2);
        jobs[0].progress.store(60, Ordering::Relaxed);
        let part = PartFile {
            path: "/srv/Holiday/.f0.penssh-part".to_owned(),
            size: 100,
            modified: Some(500),
        };
        jobs[0].track.set_part(part.clone());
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
        // Back online: the files look at the destination first; the one that wrote a part
        // file goes on from it, the other starts at 0.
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
        assert_eq!(restarted[0].source, jobs[0].source);
        assert_eq!(restarted[0].resume, Some(part));
        assert_eq!(restarted[1].resume, None);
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
                permissions: None,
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
                permissions: None,
            }],
        );
        listings.insert(
            vec!["Holiday".to_owned()],
            vec![DestEntry {
                name: "a.jpg".to_owned(),
                folder: false,
                size: 1,
                modified: Some(1_000),
                permissions: None,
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
    fn asking_and_waiting_rows_show_their_texts() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        let waiting = row_of(&queue, now, 0);
        assert_eq!(waiting.state, RowState::Waiting);
        assert_eq!(waiting.name, "Holiday/");
        assert!(!waiting.files_known);
        let mut plan = folder_plan("Holiday", 1, 10);
        plan.files[0].existing = Some(existing("f0", 3, None));
        check_row(&mut queue, plan, now);
        assert!(start(&mut queue, now).is_empty());
        let asking = row_of(&queue, now, 0);
        assert_eq!(asking.state, RowState::Asking);
        assert_eq!(asking.name, "Holiday/ (0 of 1 file)");
        // Waiting for a free slot keeps the plain name.
        let mut queue = Queue::new(1);
        queue.set_online(true);
        queue.add(request("Big", true));
        check_row(&mut queue, folder_plan("Big", 3, 10), now);
        let _ = start(&mut queue, now);
        queue.add(request("Next", true));
        check_row(&mut queue, folder_plan("Next", 2, 10), now);
        let _ = start(&mut queue, now);
        let next = row_of(&queue, now, 1);
        assert_eq!(next.state, RowState::Waiting);
        assert_eq!(next.name, "Next/ (2 files)");
    }

    #[test]
    fn row_texts_group_thousands_and_a_retry_hides_the_old_count() {
        let (mut queue, now) = tar_queue(2100, 1_000);
        let jobs = tar_jobs(&queue.next_work(now));
        assert_eq!(
            row_of(&queue, now, 0).name,
            "Holiday/ (0 of 2 100 files, tar stream)"
        );
        queue.tar_finished(
            jobs[0].job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now,
        );
        assert_eq!(
            row_of(&queue, now, 0).name,
            "Holiday/ (1 000 of 2 100 files, tar stream)"
        );
        queue.tar_finished(
            jobs[1].job,
            outcome(
                StreamEnd::Failed("tar: broken".to_owned()),
                Vec::new(),
                Vec::new(),
                Some(HashSet::new()),
            ),
            now,
        );
        queue.tar_finished(
            jobs[2].job,
            outcome(
                StreamEnd::Failed("tar: broken".to_owned()),
                Vec::new(),
                Vec::new(),
                Some(HashSet::new()),
            ),
            now,
        );
        let _ = start(&mut queue, now);
        let failed = row_of(&queue, now, 0);
        assert_eq!(failed.state, RowState::Failed);
        assert_eq!(failed.files_done, 1000);

        // Retry checks the row again: no file count is reported until it is known.
        queue.retry(failed.id);
        let rechecking = row_of(&queue, now, 0);
        assert!(!rechecking.files_known);
        assert_eq!((rechecking.files_done, rechecking.files_total), (0, 0));
        let summary = summarize(&queue.rows(now), false).expect("a summary");
        assert_eq!(summary.counts, "0 of 1 done · 0 of 0+ files");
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
                permissions: None,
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
        assert_eq!(summary.counts, "0 of 1 done · 0 of 1 file · 1 failed");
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

    /// The tar batches of some work.
    fn tar_jobs(work: &[Work]) -> Vec<TarJob> {
        work.iter()
            .filter_map(|work| match work {
                Work::Tar(job) => Some(job.clone()),
                _ => None,
            })
            .collect()
    }

    /// The first tar batch of some work.
    fn tar_job(work: &[Work]) -> Option<TarJob> {
        tar_jobs(work).into_iter().next()
    }

    /// A queue with tar found and one checked folder row.
    fn tar_queue_of(planned: Planned) -> (Queue, Instant) {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.set_tar_found(Some(true));
        queue.add(request("Holiday", true));
        check_row(&mut queue, planned, now);
        (queue, now)
    }

    /// A queue with tar found and one checked folder row of `count` files of `size` bytes.
    fn tar_queue(count: usize, size: u64) -> (Queue, Instant) {
        tar_queue_of(folder_plan("Holiday", count, size))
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
            already: Vec::new(),
            unreadable,
            whole,
        }
    }

    /// A file of the destination.
    fn existing(name: &str, size: u64, modified: Option<i64>) -> DestEntry {
        DestEntry {
            name: name.to_owned(),
            folder: false,
            size,
            modified,
            permissions: Some(0o640),
        }
    }

    /// A planned folder.
    fn planned_folder(relative: &[&str], create: bool) -> PlannedFolder {
        PlannedFolder {
            relative: relative.iter().map(|part| (*part).to_owned()).collect(),
            modified: Some(500),
            create,
        }
    }

    #[test]
    fn the_tar_choice_needs_fifty_small_files_without_a_clash() {
        let (mut queue, now) = tar_queue(49, 20_000);
        assert_eq!(start(&mut queue, now).len(), 4, "one by one, four at once");
        assert!(!row_of(&queue, now, 0).name.contains("tar stream"));

        let (mut queue, now) = tar_queue(50, 20_000);
        let work = queue.next_work(now);
        let job = tar_job(&work).expect("a tar batch");
        assert_eq!(job.files.len(), 50);
        assert_eq!(job.destination, "/srv");
        assert!(!job.overwrite);
        assert_eq!(job.folders.len(), 1, "the batch makes the new folder");
        assert!(
            job.existing_folders.is_empty(),
            "a new folder needs no listing"
        );
        assert_eq!(work.len(), 1, "no folder job: the batch makes the folders");
        assert_eq!(queue.running_jobs(), 1, "the batch takes one slot");
        let row = row_of(&queue, now, 0);
        assert_eq!(row.name, "Holiday/ (0 of 50 files, tar stream)");
        assert_eq!(row.state, RowState::Running);
        assert!(queue.take_logs().contains(&(
            LogLevel::Info,
            "Upload Holiday/ in 1 tar batch (50 files, 976.6 KB)".to_owned()
        )));

        // A file of exactly 1 MiB is small; one byte more is not, whatever the average.
        let (mut queue, now) = tar_queue(50, 1024 * 1024);
        assert!(tar_job(&queue.next_work(now)).is_some());
        let mut plan = folder_plan("Holiday", 50, 1_000);
        plan.files[0].size = 1024 * 1024 + 1;
        let (mut queue, now) = tar_queue_of(plan);
        assert!(tar_job(&queue.next_work(now)).is_none());
    }

    #[test]
    fn big_files_go_one_by_one_next_to_the_batches() {
        let mut plan = folder_plan("Holiday", 53, 1_000);
        for file in plan.files.iter_mut().take(3) {
            file.size = 5 * 1024 * 1024;
        }
        let (mut queue, now) = tar_queue_of(plan);
        let work = queue.next_work(now);
        let job = tar_job(&work).expect("a tar batch");
        assert_eq!(job.files.len(), 50);
        // The big files need their folder first: the folder step runs next to the batch.
        let Some(Work::Folders { job: folders, .. }) = work.get(1).cloned() else {
            panic!("the folder step: {work:?}");
        };
        queue.folders_made(folders, Vec::new(), now);
        let big = files(&queue.next_work(now));
        assert_eq!(
            big.len(),
            3,
            "the batch and three big files take the four slots"
        );
        assert!(big.iter().all(|file| file.size == 5 * 1024 * 1024));
    }

    #[test]
    fn batches_keep_the_files_of_a_folder_together_and_run_in_parallel() {
        let mut taken = HashMap::new();
        taken.insert(Vec::new(), Vec::new());
        let mut files_planned = Vec::new();
        // Three folders of 834, 833 and 833 files, listed mixed up.
        for index in 0..2500 {
            let folder = ["a", "b", "c"][index % 3];
            files_planned.push(planned_file(
                &["Holiday", folder, &format!("f{index}")],
                1_000,
                None,
            ));
        }
        let planned = Planned {
            files: files_planned,
            folders: vec![
                planned_folder(&["Holiday"], true),
                planned_folder(&["Holiday", "a"], true),
                planned_folder(&["Holiday", "b"], true),
                planned_folder(&["Holiday", "c"], true),
                planned_folder(&["Holiday", "empty"], true),
            ],
            taken,
        };
        let (mut queue, now) = tar_queue_of(planned);
        let work = queue.next_work(now);
        let jobs = tar_jobs(&work);
        assert_eq!(jobs.len(), 3, "three batches run at once");
        assert_eq!(
            jobs.iter().map(|job| job.files.len()).collect::<Vec<_>>(),
            [1000, 1000, 500]
        );
        let folder_of = |file: &StreamFile| file.relative[1].clone();
        // The first batch: all of "a", then the start of "b".
        assert!(
            jobs[0].files[..834]
                .iter()
                .all(|file| folder_of(file) == "a")
        );
        assert!(
            jobs[0].files[834..]
                .iter()
                .all(|file| folder_of(file) == "b")
        );
        let names = |job: &TarJob| -> Vec<String> {
            job.folders
                .iter()
                .map(|folder| folder.relative.join("/"))
                .collect()
        };
        assert_eq!(
            names(&jobs[0]),
            ["Holiday", "Holiday/a", "Holiday/b", "Holiday/empty"],
            "the first batch also makes the empty folder"
        );
        assert_eq!(names(&jobs[1]), ["Holiday", "Holiday/b", "Holiday/c"]);
        assert_eq!(names(&jobs[2]), ["Holiday", "Holiday/c"]);
        assert!(queue.take_logs().contains(&(
            LogLevel::Info,
            "Upload Holiday/ in 3 tar batches (2500 files, 2.4 MB)".to_owned()
        )));
        jobs[1].progress.store(30_000, Ordering::Relaxed);
        jobs[2].progress.store(20_000, Ordering::Relaxed);
        assert_eq!(row_of(&queue, now, 0).bytes_done, 50_000);

        // Folder times come after the last batch, deepest first.
        for job in &jobs[..2] {
            queue.tar_finished(
                job.job,
                outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
                now,
            );
        }
        assert!(queue.next_work(now).is_empty(), "the third batch runs");
        queue.tar_finished(
            jobs[2].job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now,
        );
        let Some(Work::FolderTimes { job, times, .. }) = queue.next_work(now).first().cloned()
        else {
            panic!("the folder times");
        };
        assert_eq!(
            times.last().map(|(path, _)| path.as_str()),
            Some("/srv/Holiday")
        );
        assert_eq!(times.len(), 5);
        queue.times_set(job, now);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Done);
    }

    #[test]
    fn clashing_files_ask_and_do_the_same_overwrite_makes_an_overwrite_batch() {
        let mut plan = folder_plan("Holiday", 120, 1_000);
        plan.folders[0].create = false;
        for file in plan.files.iter_mut().take(55) {
            file.existing = Some(existing(&file.relative[1], 7, Some(1)));
        }
        let (mut queue, now) = tar_queue_of(plan);
        let job = tar_job(&queue.next_work(now)).expect("a plain batch");
        assert_eq!(job.files.len(), 65, "the clashing files are left out");
        assert_eq!(job.existing_folders, vec!["/srv/Holiday".to_owned()]);
        let _ = queue.next_work(now);
        let question = queue.question().expect("the clashes ask meanwhile");
        assert_eq!(question.others, 54);
        queue.answer(question.serial, ClashAnswer::Overwrite, true);
        assert!(queue.take_logs().contains(&(
            LogLevel::Info,
            "Overwrite 54 files of Holiday/ in 1 tar batch (52.7 KB)".to_owned()
        )));
        let work = queue.next_work(now);
        let overwrite = tar_job(&work).expect("an overwrite batch");
        assert!(overwrite.overwrite);
        assert_eq!(overwrite.files.len(), 54);
        assert!(overwrite.folders.is_empty());
        assert!(overwrite.existing_folders.is_empty());
        assert!(
            overwrite.files.iter().all(|file| file.mode == Some(0o640)),
            "the headers keep the replaced files' permission bits"
        );
        assert_eq!(overwrite.sent[0].original, Some((7, Some(1))));
        let asked = files(&work);
        assert_eq!(asked.len(), 1, "the asked file goes one by one");
        assert!(asked[0].overwrite);
        let asked = files(&work);
        assert_eq!(asked.len(), 1, "the asked file goes one by one");
        assert!(asked[0].overwrite); // tar fails after 10 files: those are done; the 44 originals it did not reach fail, so
        // Retry sends them again.
        let reason = "tar: f20: Cannot write: No space left on device";
        queue.tar_finished(
            overwrite.job,
            outcome(
                StreamEnd::Failed(reason.to_owned()),
                Vec::new(),
                Vec::new(),
                Some((0..10).collect()),
            ),
            now,
        );
        queue.tar_finished(
            job.job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now,
        );
        queue.file_finished(asked[0].job, FileOutcome::Done, now);
        let _ = start(&mut queue, now);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Failed);
        assert_eq!(row.note, format!("44 of 120 files failed: {reason}"));
    }

    #[test]
    fn few_overwritten_files_go_one_by_one() {
        let mut plan = folder_plan("Holiday", 60, 1_000);
        plan.folders[0].create = false;
        for file in plan.files.iter_mut().take(10) {
            file.existing = Some(existing(&file.relative[1], 7, Some(1)));
        }
        let (mut queue, now) = tar_queue_of(plan);
        let _ = queue.next_work(now);
        let question = queue.question().expect("a clash asks");
        queue.answer(question.serial, ClashAnswer::Overwrite, true);
        let work = queue.next_work(now);
        assert!(tar_job(&work).is_none());
        assert_eq!(files(&work).len(), 3, "one by one in the free slots");
    }

    #[test]
    fn a_file_that_appeared_before_the_batch_asks_instead() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        let appeared = DestEntry {
            name: "f7".to_owned(),
            folder: false,
            size: 3,
            modified: Some(1),
            permissions: None,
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
    fn transfers_wait_until_the_server_is_ready() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.set_tar_found(Some(true));
        queue.set_ready(false);
        queue.add(request("Holiday", true));
        check_row(&mut queue, folder_plan("Holiday", 60, 1_000), now);
        assert!(queue.next_work(now).is_empty(), "only Checking runs");
        queue.set_ready(true);
        assert!(tar_job(&queue.next_work(now)).is_some());
    }

    #[test]
    fn tar_batch_files_count_when_their_batch_unpacks_and_a_stop_counts_again() {
        let (mut queue, now) = tar_queue(1200, 1_000);
        let jobs = tar_jobs(&queue.next_work(now));
        assert_eq!(jobs.len(), 2, "batches of 1000 and 200 files");
        let row = row_of(&queue, now, 0);
        assert_eq!(row.name, "Holiday/ (0 of 1 200 files, tar stream)");
        assert_eq!((row.files_done, row.files_total), (0, 1200));
        // Uploaded bytes alone count no file.
        jobs[0].progress.store(500_000, Ordering::Relaxed);
        assert_eq!(row_of(&queue, now, 0).files_done, 0);

        queue.tar_finished(
            jobs[0].job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now,
        );
        let row = row_of(&queue, now, 0);
        assert_eq!(row.name, "Holiday/ (1 000 of 1 200 files, tar stream)");
        assert_eq!(row.files_done, 1000);

        // The second batch fails after tar unpacked 150 of its files: the count is taken again
        // from the files that are whole, and a Failed row keeps its plain name.
        queue.tar_finished(
            jobs[1].job,
            outcome(
                StreamEnd::Failed("tar: No space left on device".to_owned()),
                Vec::new(),
                Vec::new(),
                Some((0..150).collect()),
            ),
            now,
        );
        let _ = start(&mut queue, now);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Failed);
        assert_eq!(row.name, "Holiday/ (1 200 files, tar stream)");
        assert_eq!(row.files_done, 1150);
    }

    #[test]
    fn a_paused_row_keeps_its_count_and_a_done_row_shows_the_plain_name() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        queue.set_online(false);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Paused);
        assert_eq!(row.name, "Holiday/ (0 of 50 files, tar stream)");
        queue.set_online(true);
        let job = tar_job(&queue.next_work(now)).unwrap_or(job);
        queue.tar_finished(
            job.job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now,
        );
        let _ = start(&mut queue, now);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Done);
        assert_eq!(row.name, "Holiday/ (50 files, tar stream)");
        assert_eq!(row.files_done, 50);
    }

    #[test]
    fn the_summary_counts_files_with_a_plus_while_a_row_is_not_counted() {
        let (mut queue, now) = tar_queue(2100, 1_000);
        let jobs = tar_jobs(&queue.next_work(now));
        queue.tar_finished(
            jobs[0].job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now,
        );
        let summary = summarize(&queue.rows(now), false).expect("a summary");
        assert_eq!(summary.counts, "0 of 1 done · 1 000 of 2 100 files");

        // A second row is not checked yet: its files are not in the total.
        queue.add(request("Other", true));
        let rows = queue.rows(now);
        assert!(!rows[1].files_known);
        let summary = summarize(&rows, false).expect("a summary");
        assert_eq!(summary.counts, "0 of 2 done · 1 000 of 2 100+ files");

        check_row(&mut queue, folder_plan("Other", 2, 10), now);
        let summary = summarize(&queue.rows(now), false).expect("a summary");
        assert_eq!(summary.counts, "0 of 2 done · 1 000 of 2 102 files");
    }

    #[test]
    fn a_folder_row_while_running_shows_its_files_done_of_all() {
        let start_time = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        check_row(&mut queue, folder_plan("Holiday", 3, 1_000), start_time);
        let jobs = start(&mut queue, start_time);
        assert_eq!(
            row_of(&queue, start_time, 0).name,
            "Holiday/ (0 of 3 files)"
        );
        queue.file_finished(jobs[0].job, FileOutcome::Done, start_time);
        let row = row_of(&queue, start_time, 0);
        assert_eq!(row.name, "Holiday/ (1 of 3 files)");
        assert_eq!((row.files_done, row.files_total), (1, 3));
    }

    #[test]
    fn a_failed_batch_keeps_the_whole_files_and_retry_sends_the_rest_as_a_batch() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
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
        let _ = start(&mut queue, now);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Failed);
        assert_eq!(row.note, format!("20 of 50 files failed: {reason}"));
        assert!(queue.take_logs().contains(&(
            LogLevel::Error,
            format!("Failed a tar batch of Holiday/: {reason}")
        )));

        queue.retry(row.id);
        let mut again = folder_plan("Holiday", 50, 1_000);
        again.folders[0].create = false;
        for file in again.files.iter_mut().take(30) {
            file.existing = Some(existing(&file.relative[1], 1_000, Some(1_000)));
        }
        check_row(&mut queue, again, now);
        let work = queue.next_work(now);
        let job = tar_job(&work).expect("the rest goes as a batch again");
        assert_eq!(job.files.len(), 20);
        assert_eq!(job.files[0].relative[1], "f30");
        assert_eq!(row_of(&queue, now, 0).bytes_done, 30_000);
    }

    #[test]
    fn an_upload_that_fails_changes_nothing_and_fails_the_batch() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        let reason = "The tar batch stopped: connection reset by the server.";
        queue.tar_finished(
            job.job,
            outcome(
                StreamEnd::Failed(reason.to_owned()),
                Vec::new(),
                Vec::new(),
                Some(HashSet::new()),
            ),
            now,
        );
        let _ = start(&mut queue, now);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Failed);
        assert_eq!(
            row.note,
            "50 of 50 files failed: The tar batch stopped: connection reset by the server"
        );
    }

    #[test]
    fn a_disconnect_during_the_upload_sends_the_batch_again() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        let (stopped, _) = queue.set_online(false);
        assert_eq!(stopped, vec![job.job]);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Paused);
        // The stopped batch's late answer changes nothing.
        assert!(!queue.tar_finished(
            job.job,
            outcome(StreamEnd::Stopped, Vec::new(), Vec::new(), None),
            now,
        ));
        queue.set_online(true);
        let work = queue.next_work(now);
        let again = tar_job(&work).expect("no clean-up: the batch goes again");
        assert_eq!(again.files.len(), 50);
        assert!(again.recheck);
        assert_eq!(
            again.existing_folders,
            vec!["/srv/Holiday".to_owned()],
            "a restart lists the new folder too"
        );
        assert_eq!(again.folders.len(), 1);
    }

    #[test]
    fn a_disconnect_during_the_unpack_cleans_up_first_then_sends_the_batch_again() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        job.unpacking.store(true, Ordering::Relaxed);
        tar_said(&job, &holiday_names(0..50), "");
        let _ = queue.set_online(false);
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
        assert_eq!(files[0].path, "/srv/Holiday/f0");
        assert_eq!(files[0].size, 1_000);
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
        let again = tar_job(&queue.next_work(now)).expect("the batch goes again");
        assert!(again.recheck);
        assert_eq!(
            row_of(&queue, now, 0).name,
            "Holiday/ (0 of 50 files, tar stream)"
        );
        // Files already there whole are done.
        queue.tar_finished(
            again.job,
            TarOutcome {
                end: StreamEnd::Finished,
                clashes: Vec::new(),
                already: (0..10).collect(),
                unreadable: Vec::new(),
                whole: None,
            },
            now,
        );
        let _ = start(&mut queue, now);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Done);
    }

    /// Fills a batch's report as if tar had printed these names and errors.
    fn tar_said(job: &TarJob, names: &[String], errors: &str) {
        let mut printed = String::new();
        for name in names {
            printed.push_str(name);
            printed.push('\n');
        }
        *job.report.lock().unwrap() = TarReport::new(printed.as_bytes(), errors.as_bytes());
    }

    /// The archive names of files f<first>..f<end> of the Holiday folder, after the folder.
    fn holiday_names(files: std::ops::Range<usize>) -> Vec<String> {
        let mut names = vec!["Holiday/".to_owned()];
        names.extend(files.map(|index| format!("Holiday/f{index}")));
        names
    }

    #[test]
    fn a_file_that_appeared_before_the_unpack_fails_and_is_not_cleaned_up() {
        // f7 appeared in the destination after the batch listed it: tar -k refused it, so the
        // clean-up never looked at it and it is not whole.
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        let reason = "tar: Holiday/f7: Cannot open: File exists";
        tar_said(
            &job,
            &holiday_names(0..50),
            "tar: Holiday/f7: Cannot open: File exists\ntar: Exiting with failure status due to previous errors\n",
        );
        queue.tar_finished(
            job.job,
            outcome(
                StreamEnd::Failed(reason.to_owned()),
                Vec::new(),
                Vec::new(),
                Some((0..50).filter(|index| *index != 7).collect()),
            ),
            now,
        );
        let _ = start(&mut queue, now);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Failed);
        assert_eq!(row.note, format!("1 of 50 files failed: {reason}"));
        assert!(queue.next_work(now).is_empty(), "no clean-up is left");
    }

    #[test]
    fn a_failed_unpack_that_could_not_clean_up_keeps_only_the_named_files_for_later() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        // tar wrote f0 and f1, refused f2 and never got further; then the server went away.
        tar_said(
            &job,
            &holiday_names(0..3),
            "tar: Holiday/f2: Cannot open: File exists\n",
        );
        queue.tar_finished(
            job.job,
            outcome(
                StreamEnd::Failed(
                    "The tar batch stopped: the server closed the channel.".to_owned(),
                ),
                Vec::new(),
                Vec::new(),
                None,
            ),
            now,
        );
        let work = queue.next_work(now);
        let Some(Work::TarCleanup { files, .. }) = work.first().cloned() else {
            panic!("the clean-up goes first: {work:?}");
        };
        assert_eq!(
            files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["/srv/Holiday/f0", "/srv/Holiday/f1"]
        );
    }

    #[test]
    fn a_disconnect_during_the_unpack_cleans_up_only_the_files_tar_named() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        job.unpacking.store(true, Ordering::Relaxed);
        // The last line was cut by the lost connection: it names no file.
        *job.report.lock().unwrap() = TarReport::new(
            b"Holiday/\nHoliday/f0\nHoliday/f1\nHoliday/f2\nHoliday/f",
            b"tar: Holiday/f1: Cannot open: File exists\n",
        );
        let _ = queue.set_online(false);
        queue.set_online(true);
        let work = queue.next_work(now);
        let Some(Work::TarCleanup { files, .. }) = work.first().cloned() else {
            panic!("the clean-up goes first: {work:?}");
        };
        assert_eq!(
            files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["/srv/Holiday/f0", "/srv/Holiday/f2"]
        );

        // tar named nothing yet: there is nothing to clean up, the batch goes again.
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        job.unpacking.store(true, Ordering::Relaxed);
        let _ = queue.set_online(false);
        queue.set_online(true);
        let again = tar_job(&queue.next_work(now)).expect("the batch goes again");
        assert!(again.recheck);
    }

    #[test]
    fn cancel_hands_a_pending_clean_up_to_the_window() {
        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        let row = row_of(&queue, now, 0).id;
        // Cancel while the batch runs: the batch cleans up itself.
        let (stopped, _) = queue.cancel(row).expect("the row");
        assert_eq!(stopped, vec![job.job]);
        assert!(queue.take_cleanups().is_empty());

        let (mut queue, now) = tar_queue(50, 1_000);
        let job = tar_job(&queue.next_work(now)).expect("a tar batch");
        job.unpacking.store(true, Ordering::Relaxed);
        tar_said(&job, &holiday_names(0..50), "");
        let row = row_of(&queue, now, 0).id;
        let _ = queue.set_online(false);
        let _ = queue.cancel(row).expect("the row");
        let cleanups = queue.take_cleanups();
        assert_eq!(cleanups.len(), 1);
        assert_eq!(cleanups[0].len(), 50);
    }

    /// A part file record for a test.
    ///
    /// @param path the part file.
    /// @param size the source size it was made for.
    /// @return the record.
    fn part(path: &str, size: u64) -> PartFile {
        PartFile {
            path: path.to_owned(),
            size,
            modified: Some(1_000),
        }
    }

    #[test]
    fn rows_get_pause_resume_and_cancel_buttons_and_the_header_follows() {
        assert_eq!(
            buttons_for(RowState::Running),
            vec![RowButton::Pause, RowButton::Cancel]
        );
        for state in [RowState::Checking, RowState::Waiting, RowState::Asking] {
            assert_eq!(
                buttons_for(state),
                vec![RowButton::Pause, RowButton::Cancel]
            );
        }
        assert_eq!(
            buttons_for(RowState::Paused),
            vec![RowButton::Resume, RowButton::Cancel]
        );
        assert_eq!(buttons_for(RowState::Failed), vec![RowButton::Retry]);
        assert_eq!(buttons_for(RowState::Editing), vec![RowButton::Stop]);
        assert!(buttons_for(RowState::Done).is_empty());

        let now = Instant::now();
        let mut queue = Queue::new(1);
        queue.set_online(true);
        let first = queue.add(request("Holiday", true));
        let second = queue.add(request("Later", true));
        check_row(&mut queue, folder_plan("Holiday", 2, 100), now);
        let jobs = start(&mut queue, now);
        assert_eq!(jobs.len(), 1);
        assert_eq!(all_button(&queue.rows(now)), Some(AllButton::PauseAll));

        // Pause on the running row: its file stops and the slot goes to the next row.
        let (stopped, stop_check) = queue.pause(first).expect("the row pauses");
        assert_eq!(stopped, vec![jobs[0].job]);
        assert!(!stop_check);
        assert!(queue.pause(first).is_none(), "paused already");
        let row = row_of(&queue, now, 0);
        assert_eq!(
            (row.state, row.status.as_str()),
            (RowState::Paused, "Paused")
        );
        assert_eq!(row.buttons, vec![RowButton::Resume, RowButton::Cancel]);
        // The second row's check runs; once it ends, its file takes the freed slot.
        assert_eq!(row_of(&queue, now, 1).state, RowState::Checking);
        queue.checked(
            second,
            folder_plan("Later", 1, 100),
            Vec::new(),
            Some(true),
            now,
        );
        let later = start(&mut queue, now);
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].row, second, "the slot goes to the next row");
        assert_eq!(all_button(&queue.rows(now)), Some(AllButton::PauseAll));

        // Pause all, then Resume all.
        let (stopped, _) = queue.pause_all();
        assert_eq!(stopped, vec![later[0].job]);
        let rows = queue.rows(now);
        assert!(rows.iter().all(|row| row.state == RowState::Paused));
        assert_eq!(all_button(&rows), Some(AllButton::ResumeAll));
        assert!(queue.next_work(now).is_empty());
        queue.resume_all();
        let rows = queue.rows(now);
        assert!(rows.iter().all(|row| row.state == RowState::Waiting));
        let restarted = files(&queue.next_work(now));
        assert_eq!(restarted.len(), 1);
        assert_eq!(
            restarted[0].source, jobs[0].source,
            "the rows keep their places"
        );
        assert!(restarted[0].recheck);
        let logs: Vec<String> = queue
            .take_logs()
            .into_iter()
            .map(|(_, line)| line)
            .collect();
        assert!(logs.contains(&"Paused Holiday/".to_owned()), "{logs:?}");
        assert!(logs.contains(&"Paused Later/".to_owned()), "{logs:?}");
        assert!(logs.contains(&"Resumed Holiday/".to_owned()), "{logs:?}");
        assert!(logs.contains(&"Resumed Later/".to_owned()), "{logs:?}");

        // Nothing to pause or resume.
        assert_eq!(all_button(&[]), None);
    }

    #[test]
    fn a_user_pause_survives_a_reconnect_and_a_lost_connection_pause_does_not() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        let paused = queue.add(request("Holiday", true));
        let later_row = queue.add(request("Later", true));
        check_row(&mut queue, folder_plan("Holiday", 1, 100), now);
        let first = start(&mut queue, now);
        queue.checked(
            later_row,
            folder_plan("Later", 1, 100),
            Vec::new(),
            Some(true),
            now,
        );
        let second = start(&mut queue, now);
        assert_eq!((first.len(), second.len()), (1, 1));
        queue.pause(paused);
        queue.set_online(false);
        let rows = queue.rows(now);
        assert!(rows.iter().all(|row| row.state == RowState::Paused));
        assert!(
            !rows[0].waiting_for_connection,
            "the user's pause can be resumed"
        );
        assert!(
            rows[1].waiting_for_connection,
            "Resume is off until the connection is back"
        );
        // While the connection is lost the summary says "paused" instead of a count.
        let summary = summarize(&rows, true).expect("a summary");
        assert!(!summary.counts.contains("paused"), "{}", summary.counts);
        assert!(summary.rate.ends_with("· paused"), "{}", summary.rate);
        queue.set_online(true);
        let rows = queue.rows(now);
        assert_eq!(rows[0].state, RowState::Paused, "paused by the user");
        assert_eq!(rows[1].state, RowState::Waiting, "goes on by itself");
        let restarted = files(&queue.next_work(now));
        assert_eq!(restarted.len(), 1);
        assert_eq!(restarted[0].source, second[0].source);
        // A Resume of a row the user did not pause changes nothing.
        assert!(!queue.resume(restarted[0].row));
    }

    #[test]
    fn pause_closes_the_question_and_resume_asks_it_again() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        let row = queue.add(request("Holiday", true));
        let mut plan = folder_plan("Holiday", 0, 0);
        plan.folders[0].create = false;
        plan.files = vec![planned_file(
            &["Holiday", "a.jpg"],
            5,
            Some(existing("a.jpg", 1, Some(900))),
        )];
        check_row(&mut queue, plan, now);
        queue.next_work(now);
        let question = queue.question().expect("a question");
        assert_eq!(row_of(&queue, now, 0).state, RowState::Asking);
        queue.pause(row);
        assert!(queue.question().is_none(), "the question closes");
        queue.next_work(now);
        assert!(queue.question().is_none(), "and stays closed while paused");
        queue.answer(question.serial, ClashAnswer::Overwrite, false);
        queue.resume(row);
        queue.next_work(now);
        let again = queue.question().expect("the question comes back");
        assert_eq!(again.name, "a.jpg");
        assert_ne!(again.serial, question.serial);
    }

    #[test]
    fn pause_of_a_checking_row_checks_it_again_on_resume() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        let row = queue.add(request("Holiday", true));
        let work = queue.next_work(now);
        assert!(matches!(work.first(), Some(Work::Check { .. })));
        let (stopped, stop_check) = queue.pause(row).expect("the row pauses");
        assert!(stopped.is_empty());
        assert!(stop_check, "the check stops");
        // The stopped check's answer is ignored.
        queue.checked(
            row,
            folder_plan("Holiday", 1, 10),
            Vec::new(),
            Some(true),
            now,
        );
        assert_eq!(row_of(&queue, now, 0).state, RowState::Paused);
        assert!(queue.next_work(now).is_empty());
        queue.resume(row);
        let work = queue.next_work(now);
        assert!(matches!(work.first(), Some(Work::Check { .. })), "{work:?}");
    }

    #[test]
    fn pause_stops_an_uploading_batch_and_lets_an_unpacking_one_finish() {
        let (mut queue, now) = tar_queue(2500, 1000);
        let work = queue.next_work(now);
        let batches = tar_jobs(&work);
        assert!(!batches.is_empty());
        let unpacking = &batches[0];
        unpacking.unpacking.store(true, Ordering::Relaxed);
        let (stopped, _) = queue.pause(unpacking.row).expect("the row pauses");
        assert!(!stopped.contains(&unpacking.job), "the unpack finishes");
        assert_eq!(stopped.len(), batches.len() - 1);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Paused);
        // The unpack ends: its files are done, the row stays paused.
        let finished = queue.tar_finished(
            unpacking.job,
            outcome(StreamEnd::Finished, Vec::new(), Vec::new(), None),
            now,
        );
        assert!(finished);
        let row = row_of(&queue, now, 0);
        assert_eq!(row.state, RowState::Paused);
        assert_eq!(row.files_done, unpacking.files.len());
        // Resume: the stopped batches are sent again whole.
        queue.resume(unpacking.row);
        let again = tar_jobs(&queue.next_work(now));
        assert!(!again.is_empty());
        assert!(again.iter().all(|batch| batch.recheck));
    }

    #[test]
    fn a_resumed_file_counts_the_bytes_already_there_but_not_in_its_speed() {
        let start = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        let row = queue.add(request("VID.mp4", false));
        let mut plan = folder_plan("x", 0, 0);
        plan.folders.clear();
        plan.files = vec![planned_file(&["VID.mp4"], 4_000_000, None)];
        queue.next_work(start);
        queue.checked(row, plan, Vec::new(), Some(false), start);
        let first = start_files(&mut queue, start);
        let recorded = part("/home/a/.penssh-tmp/v.penssh-part", 4_000_000);
        first[0].track.set_part(recorded.clone());
        first[0].progress.store(1_000_000, Ordering::Relaxed);
        queue.pause(row);
        queue.resume(row);
        let second = start_files(&mut queue, start);
        assert_eq!(
            second[0].resume,
            Some(recorded),
            "the next try goes on from it"
        );
        // The job's check passed: it goes on at 1 MB.
        second[0].track.set_resumed_at(1_000_000);
        queue.sample(start);
        let later = start + Duration::from_secs(2);
        second[0].progress.store(1_000_000, Ordering::Relaxed);
        queue.sample(later);
        let row_view = row_of(&queue, later, 0);
        assert_eq!(row_view.bytes_done, 2_000_000, "1 MB there and 1 MB new");
        assert_eq!(row_view.speed_bytes, 500_000, "only new bytes count");
        assert_eq!(row_view.note, "resumed at 976.6 KB");
        second[0].progress.store(3_000_000, Ordering::Relaxed);
        queue.file_finished(second[0].job, FileOutcome::Done, later);
        queue.next_work(later);
        let row_view = row_of(&queue, later, 0);
        assert_eq!(row_view.state, RowState::Done);
        assert!(row_view.note.is_empty());
        let logs = queue.take_logs();
        assert_eq!(
            logs.last().map(|(_, line)| line.as_str()),
            Some("Done VID.mp4 in 2 s (1.4 MB/s) (resumed at 976.6 KB)")
        );
        assert!(queue.recorded_parts().is_empty(), "a done file has no part");
    }

    /// Starts a queue's files (no folder steps).
    ///
    /// @param queue the queue.
    /// @param now the time.
    /// @return the file jobs started.
    fn start_files(queue: &mut Queue, now: Instant) -> Vec<FileJob> {
        files(&queue.next_work(now))
    }

    #[test]
    fn an_overwrite_answer_is_kept_and_asked_again_when_the_destination_changed() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        let row = queue.add(request("Holiday", true));
        let mut plan = folder_plan("Holiday", 0, 0);
        plan.folders[0].create = false;
        plan.files = vec![
            planned_file(
                &["Holiday", "a.jpg"],
                5,
                Some(existing("a.jpg", 1, Some(900))),
            ),
            planned_file(
                &["Holiday", "b.jpg"],
                5,
                Some(existing("b.jpg", 1, Some(900))),
            ),
        ];
        check_row(&mut queue, plan, now);
        queue.next_work(now);
        let question = queue.question().expect("a question");
        queue.answer(question.serial, ClashAnswer::Overwrite, true);
        let first = files(&queue.next_work(now));
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|job| job.overwrite));
        assert_eq!(first[0].agreed, Some((1, Some(900))));
        // A pause, then the restart keeps the answer (no question).
        queue.pause(row);
        queue.resume(row);
        let second = files(&queue.next_work(now));
        assert_eq!(second.len(), 2);
        assert!(second.iter().all(|job| job.overwrite && job.recheck));
        assert_eq!(second[0].agreed, Some((1, Some(900))));
        assert!(queue.question().is_none());
        // a.jpg changed on the server since the answer: the job finds another file there.
        queue.file_finished(
            second[0].job,
            FileOutcome::Exists(existing("a.jpg", 7, Some(950))),
            now,
        );
        queue.next_work(now);
        let again = queue.question().expect("asked again despite do the same");
        assert_eq!(again.name, "a.jpg");
        assert_eq!(again.existing_size, 7);
    }

    #[test]
    fn retry_keeps_the_part_file_and_the_answer_of_an_unchanged_destination() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        let row = queue.add(request("Holiday", true));
        let there = existing("a.jpg", 1, Some(900));
        let plan = |there: DestEntry| {
            let mut plan = folder_plan("Holiday", 0, 0);
            plan.folders[0].create = false;
            plan.files = vec![planned_file(&["Holiday", "a.jpg"], 5, Some(there))];
            plan
        };
        check_row(&mut queue, plan(there.clone()), now);
        queue.next_work(now);
        let question = queue.question().expect("a question");
        queue.answer(question.serial, ClashAnswer::KeepBoth, false);
        let first = files(&queue.next_work(now));
        assert_eq!(first[0].name, "a (1).jpg");
        let recorded = part("/srv/Holiday/.a (1).jpg.penssh-part", 5);
        first[0].track.set_part(recorded.clone());
        queue.file_finished(
            first[0].job,
            FileOutcome::Failed("Disk full.".to_owned()),
            now,
        );
        queue.next_work(now);
        assert_eq!(row_of(&queue, now, 0).state, RowState::Failed);
        assert_eq!(
            queue.recorded_parts(),
            vec![(row, Direction::Upload, recorded.clone())]
        );
        // Retry checks again and finds the same file there: no question, the same name, and
        // the part file goes on.
        queue.retry(row);
        check_row(&mut queue, plan(there), now);
        let second = files(&queue.next_work(now));
        assert!(queue.question().is_none());
        assert_eq!(second[0].name, "a (1).jpg");
        assert_eq!(second[0].resume, Some(recorded));
        // A destination that changed since asks again, and keeps the part.
        queue.file_finished(
            second[0].job,
            FileOutcome::Failed("Disk full.".to_owned()),
            now,
        );
        queue.next_work(now);
        queue.retry(row);
        check_row(&mut queue, plan(existing("a.jpg", 2, Some(901))), now);
        queue.next_work(now);
        assert!(queue.question().is_some());
        assert_eq!(queue.recorded_parts().len(), 1);
    }

    #[test]
    fn cancel_and_skip_hand_the_part_files_over_to_be_deleted() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        let row = queue.add(request("Holiday", true));
        let mut plan = folder_plan("Holiday", 0, 0);
        plan.folders[0].create = false;
        plan.files = vec![
            planned_file(&["Holiday", "a.jpg"], 5, None),
            planned_file(&["Holiday", "b.jpg"], 5, None),
        ];
        check_row(&mut queue, plan, now);
        let first = files(&queue.next_work(now));
        let a_part = part("/srv/Holiday/.a.jpg.penssh-part", 5);
        let b_part = part("/srv/Holiday/.b.jpg.penssh-part", 5);
        first[0].track.set_part(a_part.clone());
        first[1].track.set_part(b_part.clone());
        queue.pause(row);
        assert!(queue.take_dropped_parts().is_empty(), "Pause keeps them");
        queue.resume(row);
        let second = files(&queue.next_work(now));
        // b.jpg appeared on the server meanwhile, and the answer is Skip.
        queue.file_finished(
            second[1].job,
            FileOutcome::Exists(existing("b.jpg", 9, Some(5))),
            now,
        );
        queue.next_work(now);
        let question = queue.question().expect("a question");
        queue.answer(question.serial, ClashAnswer::Skip, false);
        assert_eq!(
            queue.take_dropped_parts(),
            vec![(Direction::Upload, b_part)]
        );
        let (stopped, _) = queue.cancel(row).expect("the row");
        assert_eq!(stopped, vec![second[0].job]);
        assert_eq!(
            queue.take_dropped_parts(),
            vec![(Direction::Upload, a_part)]
        );
    }

    #[test]
    fn a_part_that_did_not_match_is_logged_once() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("VID.mp4", false));
        let mut plan = folder_plan("x", 0, 0);
        plan.folders.clear();
        plan.files = vec![planned_file(&["VID.mp4"], 10, None)];
        check_row(&mut queue, plan, now);
        let jobs = files(&queue.next_work(now));
        queue.take_logs();
        jobs[0].track.note_mismatch();
        queue.sample(now);
        queue.sample(now);
        queue.file_finished(jobs[0].job, FileOutcome::Done, now);
        let lines: Vec<(LogLevel, String)> = queue
            .take_logs()
            .into_iter()
            .filter(|(_, line)| line.contains("does not match"))
            .collect();
        assert_eq!(
            lines,
            vec![(
                LogLevel::Warning,
                "VID.mp4: the part sent before does not match any more; sending it again from \
                 the beginning."
                    .to_owned()
            )]
        );
    }

    #[test]
    fn the_summary_counts_paused_rows_and_leaves_out_the_time() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        let paused = queue.add(request("Holiday", true));
        let later_row = queue.add(request("Later", true));
        check_row(&mut queue, folder_plan("Holiday", 1, 100), now);
        start(&mut queue, now);
        queue.checked(
            later_row,
            folder_plan("Later", 1, 100),
            Vec::new(),
            Some(true),
            now,
        );
        let running = start(&mut queue, now);
        queue.pause(paused);
        queue.sample(now);
        running[0].progress.store(50, Ordering::Relaxed);
        let later = now + Duration::from_secs(1);
        queue.sample(later);
        let summary = summarize(&queue.rows(later), false).expect("a summary");
        assert_eq!(summary.counts, "0 of 2 done · 0 of 2 files · 1 paused");
        assert_eq!(summary.rate, "25 % · 50 B/s");
        queue.pause_all();
        let summary = summarize(&queue.rows(later), false).expect("a summary");
        assert_eq!(summary.counts, "0 of 2 done · 0 of 2 files · 2 paused");
        assert_eq!(summary.rate, "0 %");
    }

    #[test]
    fn the_journal_keeps_parts_answers_and_skips_and_gives_them_back_paused() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("Holiday", true));
        let mut plan = folder_plan("Holiday", 0, 0);
        plan.folders[0].create = false;
        plan.files = vec![
            planned_file(
                &["Holiday", "a.jpg"],
                5_000,
                Some(existing("a.jpg", 1, Some(900))),
            ),
            planned_file(
                &["Holiday", "b.jpg"],
                5_000,
                Some(existing("b.jpg", 1, Some(900))),
            ),
            planned_file(&["Holiday", "c.jpg"], 5_000, None),
            planned_file(
                &["Holiday", "d.jpg"],
                5_000,
                Some(existing("d.jpg", 5_000, Some(1_000))),
            ),
        ];
        check_row(&mut queue, plan.clone(), now);
        let mut running = files(&queue.next_work(now));
        let first = queue.question().expect("a question for a.jpg");
        queue.answer(first.serial, ClashAnswer::Overwrite, false);
        running.extend(files(&queue.next_work(now)));
        let second = queue.question().expect("a question for b.jpg");
        queue.answer(second.serial, ClashAnswer::Skip, false);
        running.extend(files(&queue.next_work(now)));
        let third = queue.question().expect("a question for d.jpg");
        queue.answer(third.serial, ClashAnswer::Skip, false);
        running.extend(files(&queue.next_work(now)));
        let a = running
            .iter()
            .find(|job| job.name == "a.jpg")
            .expect("a.jpg runs");
        a.track.set_part(part(
            "/home/a/.penssh-tmp/0123456789abcdef.penssh-part",
            5_000,
        ));
        a.progress.store(3_000, Ordering::Relaxed);

        let rows = queue.journal_rows();
        assert_eq!(rows.len(), 1);
        let kept = &rows[0];
        assert_eq!(
            (kept.kind.as_str(), kept.name.as_str()),
            ("folder", "Holiday")
        );
        assert_eq!(kept.folder, vec!["srv".to_owned()]);
        let names: Vec<&str> = kept
            .files
            .iter()
            .map(|file| file.destination.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "/srv/Holiday/a.jpg",
                "/srv/Holiday/b.jpg",
                "/srv/Holiday/d.jpg"
            ]
        );
        let a_kept = &kept.files[0];
        assert_eq!(
            a_kept.part.as_deref(),
            Some("/home/a/.penssh-tmp/0123456789abcdef.penssh-part")
        );
        assert_eq!(a_kept.written, 3_000);
        assert!(
            a_kept
                .answer
                .as_ref()
                .is_some_and(|answer| answer.overwrite)
        );
        assert!(kept.files[1].skipped);

        // A restart: the rows come back paused, with what they had.
        let mut restarted = Queue::new(4);
        restarted.set_online(true);
        assert_eq!(restarted.restore(rows.clone()), 1);
        assert_eq!(restarted.restored_count(), 1);
        let row = row_of(&restarted, now, 0);
        assert_eq!(row.state, RowState::Paused);
        assert_eq!(row.note, "interrupted, 2.9 KB on the server");
        assert!(
            !row.waiting_for_connection,
            "Resume works on a restored row"
        );
        assert!(
            restarted.next_work(now).is_empty(),
            "nothing starts by itself"
        );
        // Not checked yet: the journal still holds the same files.
        assert_eq!(restarted.journal_rows()[0].files, kept.files);

        restarted.resume(row.id);
        assert_eq!(restarted.restored_count(), 0);
        let work = restarted.next_work(now);
        assert!(matches!(work.first(), Some(Work::Check { .. })));
        // c.jpg was done before the restart: the check finds it in place.
        plan.files[2].existing = Some(existing("c.jpg", 5_000, Some(1_000)));
        restarted.checked(row.id, plan, Vec::new(), Some(true), now);
        let again = start(&mut restarted, now);
        assert!(restarted.question().is_none(), "the answers hold");
        assert_eq!(again.len(), 1, "{again:?}");
        assert_eq!(again[0].name, "a.jpg");
        assert!(again[0].overwrite);
        assert_eq!(
            again[0].resume,
            Some(part(
                "/home/a/.penssh-tmp/0123456789abcdef.penssh-part",
                5_000
            ))
        );
    }

    #[test]
    fn discard_removes_the_rows_taken_back_and_hands_over_their_parts() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("VID.mp4", false));
        let mut plan = folder_plan("x", 0, 0);
        plan.folders.clear();
        plan.files = vec![planned_file(&["VID.mp4"], 4_000, None)];
        queue.next_work(now);
        let row = queue.rows(now)[0].id;
        queue.checked(row, plan, Vec::new(), Some(false), now);
        let jobs = files(&queue.next_work(now));
        let recorded = part("/srv/.VID.mp4.penssh-part", 4_000);
        jobs[0].track.set_part(recorded.clone());
        queue.pause(row);
        let rows = queue.journal_rows();
        assert_eq!(rows[0].files[0].written, 0);

        let mut restarted = Queue::new(4);
        restarted.add(request("Other", false));
        restarted.restore(rows);
        assert_eq!(restarted.discard_restored(), 1);
        assert_eq!(restarted.rows(now).len(), 1, "other rows stay");
        assert_eq!(
            restarted.take_dropped_parts(),
            vec![(Direction::Upload, recorded)]
        );
        assert_eq!(restarted.restored_count(), 0);
        assert_eq!(restarted.discard_restored(), 0);
    }

    #[test]
    fn done_rows_are_not_kept_and_failed_rows_are() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.set_online(true);
        queue.add(request("VID.mp4", false));
        let mut plan = folder_plan("x", 0, 0);
        plan.folders.clear();
        plan.files = vec![planned_file(&["VID.mp4"], 4_000, None)];
        let row = queue.rows(now)[0].id;
        queue.next_work(now);
        queue.checked(row, plan, Vec::new(), Some(false), now);
        let jobs = files(&queue.next_work(now));
        jobs[0]
            .track
            .set_part(part("/srv/.VID.mp4.penssh-part", 4_000));
        jobs[0].progress.store(1_000, Ordering::Relaxed);
        queue.file_finished(
            jobs[0].job,
            FileOutcome::Failed("Disk full.".to_owned()),
            now,
        );
        let rows = queue.journal_rows();
        assert_eq!(rows.len(), 1, "a failed row keeps its part file known");
        assert_eq!(rows[0].files[0].written, 1_000);
        queue.next_work(now);
        queue.retry(row);
        queue.next_work(now);
        let mut plan = folder_plan("x", 0, 0);
        plan.folders.clear();
        plan.files = vec![planned_file(&["VID.mp4"], 4_000, None)];
        queue.checked(row, plan, Vec::new(), Some(false), now);
        // Retry sends the failed file again; once it is done, nothing is kept.
        let work = queue.next_work(now);
        let jobs = files(&work);
        assert!(!jobs.is_empty(), "{work:?}");
        queue.file_finished(jobs[0].job, FileOutcome::Done, now);
        queue.next_work(now);
        assert!(queue.journal_rows().is_empty());
    }

    #[test]
    fn a_tampered_journal_row_is_left_out_and_logged() {
        let now = Instant::now();
        let mut queue = Queue::new(4);
        queue.add(request("VID.mp4", false));
        let mut plan = folder_plan("x", 0, 0);
        plan.folders.clear();
        plan.files = vec![planned_file(&["VID.mp4"], 4_000, None)];
        queue.set_online(true);
        queue.next_work(now);
        let row = queue.rows(now)[0].id;
        queue.checked(row, plan, Vec::new(), Some(false), now);
        let jobs = files(&queue.next_work(now));
        jobs[0]
            .track
            .set_part(part("/srv/.VID.mp4.penssh-part", 4_000));
        queue.pause(row);
        let good = queue.journal_rows();
        let mut tampered = good.clone();
        tampered[0].files[0].part = Some(r"C:\Users\me\Documents\thesis.docx".to_owned());

        let mut restarted = Queue::new(4);
        assert_eq!(restarted.restore(tampered), 0);
        assert!(restarted.rows(now).is_empty());
        let logs = restarted.take_logs();
        assert_eq!(
            logs,
            vec![(
                LogLevel::Warning,
                "An unfinished transfer kept from last time was left out: a part file is not \
                 where PenSSH puts it."
                    .to_owned()
            )]
        );
        assert!(
            restarted.take_dropped_parts().is_empty(),
            "no file is touched"
        );
        assert_eq!(restarted.restore(good), 1);
    }
}
