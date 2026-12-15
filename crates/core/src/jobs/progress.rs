//! The counters and stop flag a job shares with the window's task, and how a job ended without
//! finishing. Archive jobs (Milestone 12), paste jobs (Milestone 13) and deletes on the server
//! (Milestone 16) use them.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The counters and stop flag of one running job, shared with the window's task (which keeps
/// it in an `Arc`, reads [`JobProgress::counts`] for the row and calls [`JobProgress::stop`] for
/// Cancel or a closing window).
#[derive(Debug, Default)]
pub struct JobProgress {
    stop: AtomicBool,
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    files_done: AtomicU64,
    files_total: AtomicU64,
    files_total_known: AtomicBool,
    /// A job on the server: the file a cut try may leave (its part file, or the file the tool
    /// named last), which a Retry deletes first.
    leftover: Mutex<Option<String>>,
    /// A paste on the server: the sources of the items that arrived, which a Retry leaves out
    /// (also after a lost connection, when the job's task is stopped before it reports).
    finished: Mutex<Vec<String>>,
    /// A paste on the server: its script while it may run.
    process: Mutex<Option<RunningScript>>,
    /// A copy on the server: the targets of the items that failed (their half copies stay
    /// until a Retry).
    half_copies: Mutex<Vec<String>>,
    /// A delete on the server: how it deletes now, once it started.
    delete_way: Mutex<Option<DeleteWay>>,
    /// A delete on the server: the top-level items that ended (done, failed or refused).
    items_done: AtomicU64,
}

/// How a delete on the server deletes (docs/spec.md, Milestone 16, "Queue rows").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteWay {
    /// The server's `rm`; `counted` when it names each entry it removes (`-v`), so the files
    /// done count the deleted entries.
    Rm { counted: bool },
    /// SFTP removes; the files done count the deleted entries.
    Sftp,
}

/// The script of a paste on the server: its process id and the try's random word in its
/// command line (so a reused process id is never taken for it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningScript {
    pub pid: u32,
    pub token: String,
}

/// What an earlier try of a job on the server may have left, which the next try clears first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EarlierTry {
    /// The file the try left cut: its part file, the file the tool named last, or the item a
    /// copy was writing.
    pub cut: Option<String>,
    /// A paste whose connection broke: its script, which may still run.
    pub process: Option<RunningScript>,
    /// A copy: the half copies of the items that failed.
    pub half_copies: Vec<String>,
}

/// What a job has done so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressCounts {
    /// A compress: the bytes of the files read. An extract: the bytes of the archive read.
    pub bytes_done: u64,
    /// The sources' total (compress) or the archive's size (extract).
    pub bytes_total: u64,
    /// The files handled so far (an extract counts written, kept and failed files).
    pub files_done: u64,
    /// The number of files, or None while it is not known (a tar extract).
    pub files_total: Option<u64>,
}

impl JobProgress {
    /// Asks the job to stop. It stops at its next buffer, deletes the part file it was writing
    /// and returns [`JobError::Stopped`].
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Tells whether the job was asked to stop.
    ///
    /// @return true after [`JobProgress::stop`].
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// The counters now.
    ///
    /// @return the counts.
    pub fn counts(&self) -> ProgressCounts {
        let bytes_total = self.bytes_total.load(Ordering::Relaxed);
        ProgressCounts {
            bytes_done: self.bytes_done.load(Ordering::Relaxed),
            bytes_total,
            files_done: self.files_done.load(Ordering::Relaxed),
            files_total: self
                .files_total_known
                .load(Ordering::Relaxed)
                .then(|| self.files_total.load(Ordering::Relaxed)),
        }
    }

    /// The file a try on the server may have left cut: its part file (a compress) or the file
    /// the tool named last (an extract).
    ///
    /// @return the full remote path, or None.
    pub fn leftover(&self) -> Option<String> {
        self.leftover
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Notes the file a try on the server may leave cut.
    ///
    /// @param path the full remote path, or None when nothing would be left.
    pub(crate) fn set_leftover(&self, path: Option<String>) {
        *self
            .leftover
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = path;
    }

    /// The sources of the items a paste on the server finished.
    ///
    /// @return the source paths, in order.
    pub fn finished_items(&self) -> Vec<String> {
        self.finished
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Notes an item a paste on the server finished.
    ///
    /// @param source the item's source path.
    pub(crate) fn finish_item(&self, source: &str) {
        self.finished
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(source.to_owned());
    }

    /// What this try leaves for the next one to clear.
    ///
    /// @return the cut file, the script that may still run and the half copies.
    pub fn earlier_try(&self) -> EarlierTry {
        EarlierTry {
            cut: self.leftover(),
            process: self
                .process
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
            half_copies: self
                .half_copies
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        }
    }

    /// Notes a paste's script while it may run.
    ///
    /// @param script the script, or None once it ended.
    pub(crate) fn set_process(&self, script: Option<RunningScript>) {
        *self
            .process
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = script;
    }

    /// Notes the half copy of a copy item that failed.
    ///
    /// @param target the item's target path.
    pub(crate) fn add_half_copy(&self, target: String) {
        self.half_copies
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(target);
    }

    /// Keeps what an earlier try left, for the next try, when this try could not clear it.
    ///
    /// @param earlier what the earlier try left.
    pub(crate) fn keep_earlier(&self, earlier: EarlierTry) {
        self.set_leftover(earlier.cut);
        self.set_process(earlier.process);
        for half in earlier.half_copies {
            self.add_half_copy(half);
        }
    }

    /// How a delete on the server deletes now.
    ///
    /// @return the way, or None before it started deleting (Checking).
    pub fn delete_way(&self) -> Option<DeleteWay> {
        *self
            .delete_way
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Notes how a delete on the server deletes from now on.
    ///
    /// @param way rm or SFTP.
    pub(crate) fn set_delete_way(&self, way: DeleteWay) {
        *self
            .delete_way
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(way);
    }

    /// The top-level items of a delete on the server that ended.
    ///
    /// @return the number.
    pub fn items_done(&self) -> u64 {
        self.items_done.load(Ordering::Relaxed)
    }

    /// Counts one top-level item of a delete that ended.
    pub(crate) fn add_item(&self) {
        self.items_done.fetch_add(1, Ordering::Relaxed);
    }

    /// Sets the bytes to do.
    ///
    /// @param bytes the total.
    pub(crate) fn set_bytes_total(&self, bytes: u64) {
        self.bytes_total.store(bytes, Ordering::Relaxed);
    }

    /// Sets the number of files, which makes it known.
    ///
    /// @param files the total.
    pub(crate) fn set_files_total(&self, files: u64) {
        self.files_total.store(files, Ordering::Relaxed);
        self.files_total_known.store(true, Ordering::Relaxed);
    }

    /// Sets the bytes done (an extract: where in the archive the reading is).
    ///
    /// @param bytes the bytes done.
    pub(crate) fn set_bytes_done(&self, bytes: u64) {
        self.bytes_done.store(bytes, Ordering::Relaxed);
    }

    /// Counts bytes done.
    ///
    /// @param bytes the bytes just read.
    pub(crate) fn add_bytes(&self, bytes: u64) {
        self.bytes_done.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Counts one file done.
    pub(crate) fn add_file(&self) {
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }
}

/// Why a job ended without finishing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobError {
    /// Cancel or a closing window stopped it; its part file is deleted.
    Stopped,
    /// The row fails with this sentence.
    Failed(String),
}
