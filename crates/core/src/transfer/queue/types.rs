//! The public types of the queue: row and job ids, row states, icons and buttons, the shown
//! rows and summary, and the jobs and outcomes exchanged with the transfer tasks.

use super::{
    Arc, AtomicBool, AtomicU64, AtomicUsize, DestEntry, Direction, FileTrack, Folder, HashSet,
    PartFile, SentFile, SharedReport, StreamEnd, StreamFile, StreamFolder,
};

/// A queue row's id, unique in its window.
pub type RowId = u64;
/// A started piece of work's id, unique in its window.
pub type JobId = u64;

/// The state of a queue row (the status column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    /// The source is walked and the destination listed.
    Checking,
    /// Waiting for a free slot, for its turn to be checked, or for the rest of its batch to be
    /// counted.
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
    /// A delete on the server stopped by Cancel (Milestone 16): what was deleted stays deleted.
    Cancelled,
}

/// The icon of a queue row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowIcon {
    Upload,
    Download,
    /// An opened file (the eye).
    Edit,
    /// A compress or extract job (Milestone 12).
    Archive,
    /// A copy job in one pane (Milestone 13): the copy icon.
    Copy,
    /// A move job in one pane (Milestone 13): the arrow icon.
    Move,
    /// A delete on the server (Milestone 16): the trash icon.
    Delete,
}

impl RowIcon {
    /// Tells whether the icon belongs to a job row (compress, extract, copy, move, delete):
    /// rows that are never paused or journaled, and stay out of the transfer counts.
    ///
    /// @return true for job rows.
    pub fn is_job(self) -> bool {
        matches!(
            self,
            RowIcon::Archive | RowIcon::Copy | RowIcon::Move | RowIcon::Delete
        )
    }
}

/// A button at the end of a queue row (screen 2.1g).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowButton {
    /// Checking, Waiting, Asking, Running (tooltip "Pause").
    Pause,
    /// Paused (tooltip "Resume").
    Resume,
    /// Checking, Waiting, Asking, Running, Paused (archive rows: Checking, Waiting, Running).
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
    /// "Counting…", "1,240 found", "Waiting", "37 s", "Asking…", "Paused", "Done", "Failed",
    /// "Saved 12:47".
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
    /// The files of the row that are done or skipped (tar batch files count when their batch
    /// unpacks).
    pub files_done: usize,
    /// The files of the row in all; 0 while they are not known, and for a row whose counting
    /// failed.
    pub files_total: usize,
    /// The number of files is known (Checking has ended, or the row is one file).
    pub files_known: bool,
    /// The skipped files (also in `files_done`).
    pub files_skipped: usize,
    /// The failed files.
    pub files_failed: usize,
    /// Thousandths of files finished (done, skipped or failed), with the parts of running files
    /// and of files stopped with a part file: the summary's percent by file count.
    pub files_progress: u64,
    /// The files the running Checking found so far; 0 otherwise.
    pub files_found: usize,
    /// A transfer of the queue's current batch: only those count in the summary.
    pub in_batch: bool,
    /// Paused because the connection is lost, not by the user: Resume is off ("Waiting for the
    /// connection") until it comes back.
    pub waiting_for_connection: bool,
    /// The bar has no known end (an extract on the server while it runs): it is drawn hatched.
    pub hatched: bool,
}

/// The summary next to the Queue tab (docs/spec.md, "Batches and the summary"): "340 of 2,100
/// files · 1 failed", a bar, "38 % · 14.6 MB/s".
#[derive(Debug, Clone, PartialEq)]
pub struct QueueSummary {
    /// "340 of 2,100 files · 1 failed · 2 paused · 1 open for editing" (zero parts left out),
    /// "Counting files… · 1,240 files found", "12,400 files uploaded · 100 skipped"; a queue
    /// without transfers: "1 of 6 done · 1 failed".
    pub counts: String,
    /// The bar, from 0 to 1, by the files of the current batch.
    pub progress: f32,
    /// The files are being counted: the bar slides and there is no percent.
    pub counting: bool,
    /// "38 % · 14.6 MB/s", "38 % · paused", "38 %" while nothing moves; while counting only the
    /// speed, "paused" or nothing. Empty when not counting (every row of the batch was paused
    /// before its count, screen 2.1h): then the window draws no bar either.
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
    /// Compress, extract, copy, move and delete jobs that are not Done, Failed or Cancelled.
    pub archives: usize,
}

impl BusyCounts {
    /// Tells whether closing the window must ask first.
    ///
    /// @return true with any transfer, opened file or archive job.
    pub fn any(&self) -> bool {
        self.running + self.waiting + self.archives > 0 || !self.editing.is_empty()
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
    /// A pasted cut (Milestone 13): the sources are removed once the row ended Done with no
    /// file failed or skipped ([`Queue::take_removals`](super::Queue::take_removals)).
    pub remove_sources: bool,
}

/// A row whose work is over (Done or Failed), or that was cancelled after it started sending
/// (docs/spec.md, Milestone 15): the pane of its destination lists its folder again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedRow {
    pub direction: Direction,
    /// The folder the row's files went to.
    pub destination: Folder,
}

/// The sources of a pasted cut whose row arrived whole: the window removes them (uploads: to
/// the Recycle Bin; downloads: deleted on the server) and reports with
/// [`Queue::sources_removed`](super::Queue::sources_removed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRemoval {
    pub row: RowId,
    pub direction: Direction,
    /// The row's full source paths.
    pub sources: Vec<String>,
    /// The picked item's name, for a row of one item (a delete on the server checks it).
    pub name: Option<String>,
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
    Check {
        row: RowId,
        request: RowRequest,
        /// The check adds each file it finds ("1,240 found").
        found: Arc<AtomicUsize>,
    },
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
