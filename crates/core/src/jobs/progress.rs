//! The counters and stop flag a job shares with the window's task, and how a job ended without
//! finishing. Archive jobs (Milestone 12) and paste jobs (Milestone 13) use them.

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
