//! The transfers of one SFTP window's task (docs/spec.md, Milestone 7): runs what the queue
//! (`transfer::queue`) asks for on the engine thread, gives each running file an SFTP session
//! of its own on the window's connection, and fills the snapshot's queue rows at most 10 times
//! a second.
//!
//! - **Slots**: each running file takes a session from a pool. A new session is a channel of
//!   its own (so one channel's SSH window does not cap all transfers together); sessions idle
//!   for 30 s are closed. If the server refuses another channel, transfers share the window's
//!   first session. The pane listings and Checking keep the first session.
//! - **Cancel** tells the row's running jobs to stop and delete their part files; the part
//!   files its stopped files left are deleted too. **Pause, a disconnect and closing the
//!   window** stop jobs and keep their part files, so the next try goes on from them
//!   (Milestone 9).
//! - **The server** is made ready after each connection, before any transfer: `tar --version`
//!   is probed once and the server temp folder (`~/.penssh-tmp/`) is made and its old entries
//!   removed. Upload part files go there when a rename from there into the destination folder
//!   works (tried once per folder).
//! - **Tar batches** (`transfer::tar_stream`): an archive is uploaded whole to the temp folder
//!   on a slot session, then unpacked on an exec channel. A batch stopped during its upload
//!   deletes its archive; when tar fails, the batch deletes its half copies itself, or the queue
//!   has them deleted after the reconnect.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use russh::client::Handle;
use russh_sftp::client::SftpSession;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::{Folder, SftpSnapshot};
use crate::ssh::LogLevel;
use crate::ssh::connect::Client;
use crate::transfer::Direction;
use crate::transfer::conflict::{self, ClashAnswer, DestEntry, Planned};
use crate::transfer::pipelined;
use crate::transfer::queue::{
    self, FileJob, FileOutcome, JobId, Queue, RowId, RowLabel, RowRequest, TarJob, TarOutcome, Work,
};
use crate::transfer::tar_stream::{self, SentFile, StreamEnd, StreamFile};

mod checking;
mod editing;
mod journaling;
mod pool;
mod runners;
mod starting;

use pool::{Pool, SharedPool, acquire, discard, lock, release};
#[cfg(test)]
use runners::{classify, written_files};
use runners::{delete_half_copies, run_batch, run_file};

pub(super) use journaling::Keeping;

pub(super) use editing::EditDone;

/// A slot session without work for this long is closed.
const IDLE_SESSION: Duration = Duration::from_secs(30);
/// The rows are published at most this often while transfers run.
pub(super) const PUBLISH_EVERY: Duration = Duration::from_millis(100);
/// An upload of at least this many plain files from one folder is one row ("412 files").
const FILES_ROW: usize = 50;
/// Deleting the half copies of a failed tar batch may take this long.
const TAR_CLEANUP_WAIT: Duration = Duration::from_secs(10);
/// Making the server temp folder ready may take this long.
const PREPARE_WAIT: Duration = Duration::from_secs(15);
/// Deleting a batch's archive after a stop may take this long.
const ARCHIVE_REMOVE_WAIT: Duration = Duration::from_secs(5);

/// What a transfer job reports back to the window's task.
pub(super) enum TransferDone {
    /// Upload rows, after the picked paths were looked at, with the Log line saying what goes.
    Rows {
        line: String,
        rows: Vec<RowRequest>,
    },
    /// The Checking of a row ended.
    Checked {
        /// The serial of the check, so a stale result is ignored.
        serial: u64,
        row: RowId,
        result: Result<Checked, String>,
    },
    File {
        job: JobId,
        outcome: FileOutcome,
    },
    Folders {
        job: JobId,
        failures: Vec<(Vec<String>, String)>,
    },
    Times {
        job: JobId,
    },
    /// The part files of cancelled rows were removed; these could not be.
    Cleaned {
        left: Vec<String>,
        /// Half copies of cancelled tar batches that could not be deleted.
        tar_left: Vec<Vec<SentFile>>,
    },
    /// The server of a connection is ready for transfers.
    Prepared {
        /// The connection it ran on; an older one's answer is ignored.
        generation: u64,
        /// Whether the server has tar; None when tar batches are off in the settings.
        tar: Option<bool>,
        /// The server temp folder's full path, or why it cannot be used.
        temp: Result<String, String>,
    },
    /// A tar batch ended.
    Tar {
        job: JobId,
        row: RowId,
        outcome: TarOutcome,
        /// The files that went into the batch, for a clean-up when the row is gone and the
        /// batch could not delete its half copies.
        files: Vec<SentFile>,
    },
    /// The clean-up of a cut unpack ended.
    TarCleaned {
        job: JobId,
        done: bool,
    },
    /// Work of a file opened for editing ended.
    Edit(EditDone),
}

/// The result of a row's Checking.
pub(super) struct Checked {
    planned: Planned,
    skipped: Vec<String>,
    /// The picked entry is a folder.
    folder: bool,
}

/// What a job is told: go on, or stop and keep or delete what it wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stop {
    /// Keep going.
    Run,
    /// Stop and keep the part file (Pause, a lost connection, the window closing).
    Keep,
    /// Stop and delete the part file (Cancel, Stop on an opened file).
    Discard,
}

/// Waits until a job is told to stop (or its window is gone).
///
/// @param stop the job's stop flag.
async fn stopped(stop: &mut watch::Receiver<Stop>) {
    loop {
        if *stop.borrow() != Stop::Run {
            return;
        }
        if stop.changed().await.is_err() {
            return;
        }
    }
}

/// Tells whether a stopped job must delete its part file.
///
/// @param stop the job's stop flag.
/// @return true after Cancel; false after Pause, a lost connection or a closed window (a
///   window that is gone keeps the part file too).
fn discards(stop: &watch::Receiver<Stop>) -> bool {
    *stop.borrow() == Stop::Discard
}

/// The transfers of one window.
pub(super) struct Transfers {
    queue: Queue,
    parallel: usize,
    pool: SharedPool,
    done: mpsc::UnboundedSender<TransferDone>,
    /// The stop flags and tasks of the running jobs.
    jobs: std::collections::HashMap<JobId, (watch::Sender<Stop>, JoinHandle<()>)>,
    /// The tasks of jobs told to stop that may still run (a closing window waits for them).
    stopping: Vec<JoinHandle<()>>,
    /// The running check and its serial.
    checking: Option<(u64, JoinHandle<()>)>,
    check_serial: u64,
    /// Part files of cancelled rows still to remove on the server.
    orphans: Vec<String>,
    /// Half copies of cancelled rows' tar batches still to delete.
    tar_orphans: Vec<Vec<SentFile>>,
    /// The task that removes the orphans.
    cleaner: Option<JoinHandle<()>>,
    /// Use tar batches when the server has tar.
    tar_stream: bool,
    /// The orphans are being removed: no job starts meanwhile, so none can make a part file
    /// of the same name.
    cleaning: bool,
    /// Log lines of the transfers that are not the queue's.
    logs: Vec<(LogLevel, String)>,
    /// The rows changed since the last publish.
    dirty: bool,
    last_publish: Instant,
    /// The files opened for editing.
    edits: crate::transfer::edit::Edits,
    /// The stop flags and tasks of the opened files' work, at most one per row.
    edit_jobs: std::collections::HashMap<RowId, (watch::Sender<Stop>, JoinHandle<()>)>,
    /// The folder of the opened copies; None when it is not known.
    edit_temp: Option<PathBuf>,
    /// Open the copies with their Windows app (off in tests).
    open_copies: bool,
    /// A look at the copies runs.
    looking: bool,
    last_look: Instant,
    /// The server of this connection is ready (its temp folder was looked at).
    server_ready: bool,
    /// The window's queue journal; None without one (tests, or no folder for it).
    journal: Option<Keeping>,
    /// Error banners to show: (title, reason).
    banners: Vec<(String, String)>,
}

impl Transfers {
    /// The transfers of a new window.
    ///
    /// @param parallel the parallel limit from `settings.toml`.
    /// @param tar_stream use tar batches when the server has tar.
    /// @param done where jobs report back.
    /// @return the transfers.
    pub(super) fn new(
        parallel: usize,
        tar_stream: bool,
        done: mpsc::UnboundedSender<TransferDone>,
    ) -> Transfers {
        Transfers {
            queue: Queue::new(parallel),
            parallel,
            pool: Arc::new(Mutex::new(Pool::default())),
            done,
            jobs: std::collections::HashMap::new(),
            stopping: Vec::new(),
            checking: None,
            check_serial: 0,
            orphans: Vec::new(),
            tar_orphans: Vec::new(),
            cleaner: None,
            tar_stream,
            cleaning: false,
            logs: Vec::new(),
            dirty: false,
            last_publish: Instant::now(),
            edits: crate::transfer::edit::Edits::new(),
            edit_jobs: std::collections::HashMap::new(),
            edit_temp: None,
            open_copies: false,
            looking: false,
            last_look: Instant::now(),
            server_ready: false,
            journal: None,
            banners: Vec::new(),
        }
    }

    /// Sets where opened remote files' copies go and whether they open in their app.
    ///
    /// @param edit_temp the folder of the copies, or None when it is not known.
    /// @param open_copies open the copies with their Windows app.
    pub(super) fn set_editing(&mut self, edit_temp: Option<PathBuf>, open_copies: bool) {
        self.edit_temp = edit_temp;
        self.open_copies = open_copies;
    }

    /// The window connected (or reconnected): slot sessions open again and paused rows go on.
    ///
    /// @param connection the destination's SSH session.
    /// @param main the window's first SFTP session.
    pub(super) fn connected(&mut self, connection: Arc<Handle<Client>>, main: Arc<SftpSession>) {
        let generation = {
            let mut pool = lock(&self.pool);
            pool.generation += 1;
            pool.connection = Some(connection.clone());
            pool.main = Some(main.clone());
            pool.idle.clear();
            pool.open = 0;
            pool.refused = false;
            pool.temp = None;
            pool.renames.clear();
            pool.generation
        };
        // Transfers wait until the server is ready: tar probed, temp folder made and cleaned.
        self.queue.set_ready(false);
        self.server_ready = false;
        self.queue
            .set_tar_found(if self.tar_stream { None } else { Some(false) });
        let probe_tar = self.tar_stream;
        let done = self.done.clone();
        tokio::spawn(async move {
            let probing = async {
                if probe_tar {
                    Some(tar_stream::probe(&connection).await)
                } else {
                    None
                }
            };
            let preparing = async {
                tokio::time::timeout(PREPARE_WAIT, tar_stream::prepare_temp_folder(&main))
                    .await
                    .unwrap_or_else(|_| Err(crate::errors::TIMED_OUT.to_owned()))
            };
            let (tar, temp) = tokio::join!(probing, preparing);
            let _ = done.send(TransferDone::Prepared {
                generation,
                tar,
                temp,
            });
        });
        self.queue.set_online(true);
        self.dirty = true;
        self.clean();
        self.pump();
    }

    /// The connection dropped: Checking and Running rows pause and their jobs stop, keeping
    /// their part files.
    pub(super) fn disconnected(&mut self) {
        {
            let mut pool = lock(&self.pool);
            pool.generation += 1;
            pool.connection = None;
            pool.main = None;
            pool.idle.clear();
            pool.open = 0;
        }
        let (jobs, stop_check) = self.queue.set_online(false);
        self.stop_jobs(&jobs, stop_check, Stop::Keep);
        self.server_ready = false;
        self.edits_disconnected();
        self.keep_journal(Instant::now(), true);
        self.dirty = true;
    }

    /// Stops every job because the window closes (or PenSSH quits): the rows are paused, so
    /// their files keep their part files (local ones too) and can be resumed later; opened
    /// files' work stops and deletes its part files as on Stop.
    ///
    /// @return the tasks, which end once their jobs stopped (a tar batch deletes its archive,
    ///   or its half copies), and the clean-up of cancelled rows when it runs.
    pub(super) fn close(&mut self) -> Vec<JoinHandle<()>> {
        let (jobs, _) = self.queue.pause_all();
        self.stop_jobs(&jobs, true, Stop::Keep);
        if let Some((_, checking)) = self.checking.take() {
            checking.abort();
        }
        let mut tasks: Vec<JoinHandle<()>> = self
            .jobs
            .drain()
            .map(|(_, (stop, task))| {
                // Folder and time steps and unpacking batches: stop them as on a lost
                // connection.
                let _ = stop.send(Stop::Keep);
                task
            })
            .collect();
        tasks.append(&mut self.stopping);
        tasks.extend(self.cleaner.take());
        tasks.extend(self.edit_jobs.drain().map(|(_, (stop, task))| {
            let _ = stop.send(Stop::Discard);
            task
        }));
        tasks
    }

    /// Tells jobs to stop. Their tasks are kept until they end, so a closing window can wait
    /// for them.
    ///
    /// @param jobs the jobs.
    /// @param stop_check also stop the running check.
    /// @param how keep or delete their part files.
    fn stop_jobs(&mut self, jobs: &[JobId], stop_check: bool, how: Stop) {
        for job in jobs {
            if let Some((stop, task)) = self.jobs.remove(job) {
                let _ = stop.send(how);
                self.stopping.push(task);
            }
        }
        self.stopping.retain(|task| !task.is_finished());
        if stop_check && let Some((_, checking)) = self.checking.take() {
            checking.abort();
        }
    }

    /// Pause on a row.
    ///
    /// @param row the row.
    pub(super) fn pause(&mut self, row: RowId) {
        if let Some((jobs, stop_check)) = self.queue.pause(row) {
            self.stop_jobs(&jobs, stop_check, Stop::Keep);
        }
        self.dirty = true;
        self.pump();
    }

    /// Resume on a row.
    ///
    /// @param row the row.
    pub(super) fn resume(&mut self, row: RowId) {
        self.queue.resume(row);
        self.dirty = true;
        self.pump();
    }

    /// Pause all in the header.
    pub(super) fn pause_all(&mut self) {
        let (jobs, stop_check) = self.queue.pause_all();
        self.stop_jobs(&jobs, stop_check, Stop::Keep);
        self.dirty = true;
        self.pump();
    }

    /// Resume all in the header.
    pub(super) fn resume_all(&mut self) {
        self.queue.resume_all();
        self.dirty = true;
        self.pump();
    }

    /// Deletes the part files no try goes on from any more (Cancel, a Skip answer): local ones
    /// at once, remote ones with the clean-up (now when connected, otherwise after the next
    /// connection).
    fn drop_parts(&mut self) {
        let mut local = Vec::new();
        for (direction, part) in self.queue.take_dropped_parts() {
            match direction {
                Direction::Upload => self.orphans.push(part.path),
                Direction::Download => local.push(PathBuf::from(part.path)),
            }
        }
        if !local.is_empty() {
            tokio::spawn(async move {
                let _ = tokio::task::spawn_blocking(move || {
                    for path in local {
                        let _ = std::fs::remove_file(path);
                    }
                })
                .await;
            });
        }
        let leftovers = std::mem::take(&mut lock(&self.pool).leftovers);
        self.orphans.extend(leftovers);
        self.clean();
    }

    /// Upload: looks at the picked local paths off the async loop, then adds the rows.
    ///
    /// @param paths the local files, folders and links, in the order picked.
    /// @param to the remote folder.
    pub(super) fn upload(&mut self, paths: Vec<PathBuf>, to: Folder) {
        if paths.is_empty() {
            return;
        }
        let done = self.done.clone();
        tokio::spawn(async move {
            // Both look at the local paths, which can block (a mapped drive that is offline).
            let looked = tokio::task::spawn_blocking(move || {
                let line = format!("Upload {} to {}", what_text(&paths), to.text());
                (line, upload_rows(&paths, &to))
            })
            .await;
            if let Ok((line, rows)) = looked {
                let _ = done.send(TransferDone::Rows { line, rows });
            }
        });
    }

    /// Download: one row per picked entry.
    ///
    /// @param from the remote folder.
    /// @param entries the picked entries of the remote listing.
    /// @param to the local folder.
    /// @param log the window's snapshot, for the Log line.
    pub(super) fn download(
        &mut self,
        from: &Folder,
        entries: Vec<(String, bool)>,
        to: &Folder,
        log: &mut SftpSnapshot,
    ) {
        if entries.is_empty() {
            return;
        }
        let what = match entries.as_slice() {
            [(name, true)] => format!("{name}/"),
            [(name, false)] => name.clone(),
            many if many.iter().all(|(_, folder)| !folder) => queue::files_text(many.len()),
            many => format!("{} items", many.len()),
        };
        log.add_log(LogLevel::Info, &format!("Download {what} to {}", to.text()));
        for (name, folder) in entries {
            self.queue.add(RowRequest {
                direction: Direction::Download,
                sources: vec![from.path_of(&name)],
                destination: to.clone(),
                label: RowLabel::One { name, folder },
            });
        }
        self.dirty = true;
        self.pump();
    }

    /// Cancel on a row (or Cancel upload / Cancel download in the dialog).
    ///
    /// @param row the row.
    pub(super) fn cancel(&mut self, row: RowId) {
        if let Some((jobs, stop_check)) = self.queue.cancel(row) {
            self.stop_jobs(&jobs, stop_check, Stop::Discard);
        }
        self.tar_orphans.extend(self.queue.take_cleanups());
        self.dirty = true;
        self.clean();
        self.pump();
    }

    /// Retry on a row.
    ///
    /// @param row the row.
    pub(super) fn retry(&mut self, row: RowId) {
        self.queue.retry(row);
        self.dirty = true;
        self.pump();
    }

    /// Retry failed in the header.
    pub(super) fn retry_failed(&mut self) {
        self.queue.retry_failed();
        self.dirty = true;
        self.pump();
    }

    /// Clear finished in the header.
    pub(super) fn clear_finished(&mut self) {
        self.queue.clear_finished();
        self.dirty = true;
    }

    /// An answer of the file-exists dialog.
    ///
    /// @param serial the question's serial.
    /// @param answer the chosen option.
    /// @param same_for_others the "do the same" box.
    pub(super) fn answer(&mut self, serial: u64, answer: ClashAnswer, same_for_others: bool) {
        self.queue.answer(serial, answer, same_for_others);
        self.dirty = true;
        self.pump();
    }

    /// Handles a job's report.
    ///
    /// @param done the report.
    pub(super) fn finished(&mut self, done: TransferDone) {
        let now = Instant::now();
        match done {
            TransferDone::Rows { line, rows } => {
                self.logs.push((LogLevel::Info, line));
                for row in rows {
                    self.queue.add(row);
                }
            }
            TransferDone::Checked {
                serial,
                row,
                result,
            } => {
                if self.checking.as_ref().map(|(running, _)| *running) != Some(serial) {
                    // A check that was stopped (Cancel, a lost connection) answered anyway.
                    return;
                }
                self.checking = None;
                match result {
                    Ok(checked) => self.queue.checked(
                        row,
                        checked.planned,
                        checked.skipped,
                        Some(checked.folder),
                        now,
                    ),
                    Err(reason) => self.queue.check_failed(row, &reason, now),
                }
            }
            TransferDone::File { job, outcome } => {
                self.jobs.remove(&job);
                self.queue.file_finished(job, outcome, now);
            }
            TransferDone::Prepared {
                generation,
                tar,
                temp,
            } => self.prepared(generation, tar, temp),
            TransferDone::Tar {
                job,
                row,
                outcome,
                files,
            } => {
                self.jobs.remove(&job);
                let cleaned = outcome.end == StreamEnd::Finished || outcome.whole.is_some();
                let taken = self.queue.tar_finished(job, outcome, now);
                if !taken && !cleaned && !self.queue.has_row(row) {
                    // Cancelled while the server could not be reached: delete the half
                    // copies with the next connection.
                    self.tar_orphans.push(files);
                    self.clean();
                }
            }
            TransferDone::TarCleaned { job, done } => {
                self.jobs.remove(&job);
                self.queue.tar_cleaned(job, done, now);
            }
            TransferDone::Folders { job, failures } => {
                self.jobs.remove(&job);
                self.queue.folders_made(job, failures, now);
            }
            TransferDone::Times { job } => {
                self.jobs.remove(&job);
                self.queue.times_set(job, now);
            }
            TransferDone::Cleaned { left, tar_left } => {
                self.cleaning = false;
                self.cleaner = None;
                self.orphans.extend(left);
                self.tar_orphans.extend(tar_left);
            }
            TransferDone::Edit(done) => self.edit_finished(done, now),
        }
        self.dirty = true;
        self.pump();
    }

    /// The server of a connection is ready: notes its temp folder and whether it has tar, and
    /// lets transfers start.
    ///
    /// @param generation the connection the preparation ran on; an older one is ignored.
    /// @param tar whether the server has tar; None when tar batches are off in the settings.
    /// @param temp the server temp folder's full path, or why it cannot be used.
    fn prepared(&mut self, generation: u64, tar: Option<bool>, temp: Result<String, String>) {
        {
            let mut pool = lock(&self.pool);
            if pool.generation != generation {
                return;
            }
            pool.temp = temp.as_ref().ok().cloned();
        }
        if let Err(reason) = &temp {
            self.logs.push((
                LogLevel::Warning,
                format!(
                    "Could not use the server temp folder ~/{}/: {reason} Tar batches and part \
                     files go to the destination folders.",
                    tar_stream::TEMP_FOLDER
                ),
            ));
        }
        if let Some(found) = tar {
            let line = if found {
                "tar found on the server"
            } else {
                "tar not found on the server: files go one by one"
            };
            self.logs.push((LogLevel::Info, line.to_owned()));
        }
        self.queue.set_tar_found(Some(tar.unwrap_or(false)));
        self.queue.set_ready(true);
        self.server_ready = true;
        // Part files in the temp folder waited for it to be known.
        self.clean();
    }

    /// Removes the part files and tar half copies of cancelled rows with the first session,
    /// when connected.
    fn clean(&mut self) {
        if self.cleaning || (self.orphans.is_empty() && self.tar_orphans.is_empty()) {
            return;
        }
        let (main, temp) = {
            let pool = lock(&self.pool);
            (pool.main.clone(), pool.temp.clone())
        };
        let Some(main) = main else {
            return;
        };
        // Only part files PenSSH puts in this server's temp folder or next to a file are
        // deleted; temp ones wait until the temp folder is known.
        let mut parts = Vec::new();
        let mut waiting = Vec::new();
        for part in std::mem::take(&mut self.orphans) {
            if pipelined::upload_part_allowed(&part, temp.as_deref()) {
                parts.push(part);
            } else if temp.is_none() && part.contains("/.penssh-tmp/") {
                waiting.push(part);
            }
        }
        self.orphans = waiting;
        if parts.is_empty() && self.tar_orphans.is_empty() {
            return;
        }
        self.cleaning = true;
        let streams = std::mem::take(&mut self.tar_orphans);
        let done = self.done.clone();
        self.cleaner = Some(tokio::spawn(async move {
            let mut left = Vec::new();
            for part in parts {
                if !pipelined::remove_remote_part(&main, &part).await {
                    left.push(part);
                }
            }
            let mut tar_left = Vec::new();
            for files in streams {
                if delete_half_copies(&main, &files).await.is_none() {
                    tar_left.push(files);
                }
            }
            let _ = done.send(TransferDone::Cleaned { left, tar_left });
        }));
    }

    /// Takes speed samples, closes idle sessions and tells whether the rows should be
    /// published now.
    ///
    /// @param now the time.
    /// @return true when the rows changed or move and the last publish is 100 ms old.
    pub(super) fn tick(&mut self, now: Instant) -> bool {
        self.queue.sample(now);
        let expired: Vec<Arc<SftpSession>> = {
            let mut pool = lock(&self.pool);
            let (expired, kept): (Vec<_>, Vec<_>) = pool
                .idle
                .drain(..)
                .partition(|(_, since)| now.saturating_duration_since(*since) >= IDLE_SESSION);
            pool.idle = kept;
            pool.open = pool.open.saturating_sub(expired.len());
            expired.into_iter().map(|(session, _)| session).collect()
        };
        if !expired.is_empty() {
            tokio::spawn(async move {
                for session in expired {
                    let _ = session.close().await;
                }
            });
        }
        self.edits_tick(now);
        self.keep_journal(now, false);
        let moving = self.queue.running_jobs() > 0 || !self.edit_jobs.is_empty();
        (self.dirty || moving) && now.saturating_duration_since(self.last_publish) >= PUBLISH_EVERY
    }

    /// Tells whether rows changed since the last publish.
    ///
    /// @return true when they did.
    pub(super) fn dirty(&self) -> bool {
        self.dirty
    }

    /// Puts the queue rows, the summary, the open question, the busy counts and new Log lines
    /// in the snapshot.
    ///
    /// @param snapshot the window's snapshot.
    /// @param connected the window is connected (else the summary says "paused").
    /// @param now the time.
    pub(super) fn fill(&mut self, snapshot: &mut SftpSnapshot, connected: bool, now: Instant) {
        for (level, line) in self.logs.drain(..) {
            snapshot.add_log(level, &line);
        }
        for (level, line) in self.queue.take_logs() {
            snapshot.add_log(level, &line);
        }
        for (title, reason) in self.banners.drain(..) {
            snapshot.show_error(&title, &reason);
        }
        let mut rows = self.queue.rows(now);
        if !self.edits.rows().is_empty() {
            rows.extend(self.edits.views(connected));
            // Queue rows and opened files take their ids from one counter: the order picked.
            rows.sort_by_key(|row| row.id);
        }
        snapshot.queue_summary = queue::summarize(&rows, !connected && self.queue.active());
        snapshot.busy = queue::busy_counts(&rows);
        snapshot.queue = Arc::new(rows);
        snapshot.file_exists = self.queue.question();
        snapshot.edit_changed = self.edits.question();
        snapshot.restored = self.queue.restored_count();
        self.keep_journal(now, false);
        self.dirty = false;
        self.last_publish = now;
    }
}

/// Sends one file the way its job says.
///
/// @param sftp the session.
/// @param job the file.
/// @param part an upload's part file (unused for a download).
/// @param protect marks the steps a stop lets finish.
/// @return how it ended.
async fn transfer(
    sftp: &SftpSession,
    job: &FileJob,
    part: &str,
    protect: &pipelined::Protect,
) -> FileOutcome {
    job.progress.store(0, Ordering::Relaxed);
    match job.direction {
        Direction::Upload => pipelined::upload(sftp, job, part, protect).await,
        Direction::Download => pipelined::download(sftp, job, protect).await,
    }
}

/// The Log text of what an upload sends: "IMG_1.jpg", "Holiday/", "3 files", "4 items".
/// Blocks (it looks at the paths): run it in `spawn_blocking`.
///
/// @param paths the picked paths.
/// @return the text.
fn what_text(paths: &[PathBuf]) -> String {
    match paths {
        [one] => {
            let name = one
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| one.display().to_string());
            if one.is_dir() {
                format!("{name}/")
            } else {
                name
            }
        }
        many if many.iter().all(|path| !path.is_dir()) => queue::files_text(many.len()),
        many => format!("{} items", many.len()),
    }
}

/// Builds the upload rows of the picked paths: one per file, folder or link, and one row for
/// 50 or more plain files of one folder. Blocks: run it in `spawn_blocking`.
///
/// @param paths the picked paths, in order.
/// @param to the remote folder.
/// @return the rows in the order picked.
fn upload_rows(paths: &[PathBuf], to: &Folder) -> Vec<RowRequest> {
    let plain: Vec<bool> = paths
        .iter()
        .map(|path| std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()))
        .collect();
    let mut by_folder: std::collections::HashMap<PathBuf, Vec<usize>> =
        std::collections::HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        if plain.get(index).copied().unwrap_or(false)
            && let Some(parent) = path.parent()
        {
            by_folder
                .entry(parent.to_path_buf())
                .or_default()
                .push(index);
        }
    }
    let grouped: std::collections::HashMap<usize, Vec<usize>> = by_folder
        .into_values()
        .filter(|indexes| indexes.len() >= FILES_ROW)
        .filter_map(|indexes| indexes.first().copied().map(|first| (first, indexes)))
        .collect();
    let in_group: std::collections::HashSet<usize> = grouped.values().flatten().copied().collect();
    let mut rows = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        if let Some(indexes) = grouped.get(&index) {
            rows.push(RowRequest {
                direction: Direction::Upload,
                sources: indexes
                    .iter()
                    .filter_map(|member| paths.get(*member))
                    .map(|member| member.display().to_string())
                    .collect(),
                destination: to.clone(),
                label: RowLabel::Files(indexes.len()),
            });
            continue;
        }
        if in_group.contains(&index) {
            continue;
        }
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        rows.push(RowRequest {
            direction: Direction::Upload,
            sources: vec![path.display().to_string()],
            destination: to.clone(),
            label: RowLabel::One {
                name,
                folder: path.is_dir(),
            },
        });
    }
    rows
}

#[cfg(test)]
mod tests;
