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
use crate::entry::{Entry, EntryKind};
use crate::ssh::LogLevel;
use crate::ssh::connect::Client;
use crate::transfer::Direction;
use crate::transfer::conflict::{self, ClashAnswer, DestEntry, Planned};
use crate::transfer::pipelined;
use crate::transfer::queue::{
    self, FileJob, FileOutcome, JobId, Queue, RowId, RowLabel, RowRequest, TarJob, TarOutcome, Work,
};
use crate::transfer::tar_stream::{self, SentFile, StreamEnd, StreamFile};
use crate::transfer::walk::{self, WalkEntry, WalkKind, Walked};

mod editing;
mod journaling;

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

/// The SFTP sessions of the transfer slots.
#[derive(Default)]
struct Pool {
    /// The window's SSH session to the destination, while connected.
    connection: Option<Arc<Handle<Client>>>,
    /// The window's first SFTP session (listings, Checking, and the fallback).
    main: Option<Arc<SftpSession>>,
    /// Slot sessions without work, with the time they became idle.
    idle: Vec<(Arc<SftpSession>, Instant)>,
    /// Slot sessions that are open (idle or in use).
    open: usize,
    /// The server refused another channel: transfers share the open sessions.
    refused: bool,
    /// Counts the connections; a lease of an older one is dropped.
    generation: u64,
    /// Upload part files a cancelled job could not remove (the connection was gone); the
    /// window's clean-up removes them with the next connection.
    leftovers: Vec<String>,
    /// The server temp folder of this connection; None when it cannot be used (or not ready).
    temp: Option<String>,
    /// Whether a rename from the temp folder into a destination folder works, by folder.
    renames: std::collections::HashMap<String, bool>,
}

/// The pool, shared with the running jobs.
type SharedPool = Arc<Mutex<Pool>>;

/// Locks the pool, also after a panic elsewhere.
///
/// @param pool the pool.
/// @return the guard.
fn lock(pool: &SharedPool) -> MutexGuard<'_, Pool> {
    match pool.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// A session lent to one job.
struct Lease {
    session: Arc<SftpSession>,
    /// A slot session (given back to the pool), not the shared first one.
    slot: bool,
    generation: u64,
}

/// Takes a session for a job: an idle slot session, a new one, or the shared first session
/// when the server refuses more channels.
///
/// @param pool the pool.
/// @param limit the most slot sessions.
/// @return the lease, or why there is no session (not connected).
async fn acquire(pool: &SharedPool, limit: usize) -> Result<Lease, String> {
    let (connection, generation) = {
        let mut pool = lock(pool);
        let generation = pool.generation;
        if let Some((session, _)) = pool.idle.pop() {
            return Ok(Lease {
                session,
                slot: true,
                generation,
            });
        }
        let Some(main) = pool.main.clone() else {
            return Err(crate::errors::RESET.to_owned());
        };
        match pool.connection.clone() {
            Some(connection) if !pool.refused && pool.open < limit => {
                pool.open += 1;
                (connection, generation)
            }
            _ => {
                return Ok(Lease {
                    session: main,
                    slot: false,
                    generation,
                });
            }
        }
    };
    match pipelined::open_session(&connection).await {
        Ok(session) => Ok(Lease {
            session: Arc::new(session),
            slot: true,
            generation,
        }),
        Err(_) => {
            let mut pool = lock(pool);
            if pool.generation == generation {
                pool.open = pool.open.saturating_sub(1);
                pool.refused = true;
            }
            match pool.main.clone() {
                Some(main) => Ok(Lease {
                    session: main,
                    slot: false,
                    generation,
                }),
                None => Err(crate::errors::RESET.to_owned()),
            }
        }
    }
}

/// Gives a session back after a job.
///
/// @param pool the pool.
/// @param lease the lease.
fn release(pool: &SharedPool, lease: Lease) {
    if !lease.slot {
        return;
    }
    let mut pool = lock(pool);
    if pool.generation == lease.generation {
        pool.idle.push((lease.session, Instant::now()));
    }
}

/// Closes a slot session after a stopped job: replies to its requests may still come.
///
/// @param pool the pool.
/// @param lease the lease.
fn discard(pool: &SharedPool, lease: Lease) {
    if !lease.slot {
        return;
    }
    {
        let mut pool = lock(pool);
        if pool.generation == lease.generation {
            pool.open = pool.open.saturating_sub(1);
        }
    }
    tokio::spawn(async move {
        let _ = lease.session.close().await;
    });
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

    /// Starts what the queue says can start now, after the part files nothing goes on from
    /// are deleted.
    fn pump(&mut self) {
        self.drop_parts();
        if self.cleaning {
            return;
        }
        for work in self.queue.next_work(Instant::now()) {
            match work {
                Work::Check { row, request } => self.start_check(row, request),
                Work::File(job) => self.start_file(job),
                Work::Folders {
                    job,
                    direction,
                    folders,
                    ..
                } => self.start_folders(job, direction, folders),
                Work::FolderTimes {
                    job,
                    direction,
                    times,
                    ..
                } => self.start_times(job, direction, times),
                Work::Tar(job) => self.start_tar(job),
                Work::TarCleanup { job, files, .. } => self.start_tar_cleanup(job, files),
            }
        }
        self.edits_pump();
    }

    /// Starts a tar batch.
    ///
    /// @param job the batch.
    fn start_tar(&mut self, job: TarJob) {
        let (stop, mut stop_receiver) = watch::channel(Stop::Run);
        let pool = self.pool.clone();
        let limit = self.parallel;
        let done = self.done.clone();
        let id = job.job;
        let task = tokio::spawn(async move {
            let (outcome, files) = run_batch(&pool, limit, &job, &mut stop_receiver).await;
            let _ = done.send(TransferDone::Tar {
                job: job.job,
                row: job.row,
                outcome,
                files,
            });
        });
        self.jobs.insert(id, (stop, task));
    }

    /// Starts deleting the half copies of a cut unpack.
    ///
    /// @param job the job.
    /// @param files the batch's files.
    fn start_tar_cleanup(&mut self, job: JobId, files: Vec<SentFile>) {
        let (stop, _) = watch::channel(Stop::Run);
        let pool = self.pool.clone();
        let done = self.done.clone();
        let task = tokio::spawn(async move {
            let main = lock(&pool).main.clone();
            let cleaned = match main {
                Some(main) => delete_half_copies(&main, &files).await.is_some(),
                None => false,
            };
            let _ = done.send(TransferDone::TarCleaned { job, done: cleaned });
        });
        self.jobs.insert(job, (stop, task));
    }

    /// Starts the Checking of a row with the window's first session.
    ///
    /// @param row the row.
    /// @param request what to check.
    fn start_check(&mut self, row: RowId, request: RowRequest) {
        let main = lock(&self.pool).main.clone();
        let done = self.done.clone();
        self.check_serial += 1;
        let serial = self.check_serial;
        let task = tokio::spawn(async move {
            let result = match main {
                Some(sftp) => check(&sftp, request).await,
                None => Err(crate::errors::RESET.to_owned()),
            };
            let _ = done.send(TransferDone::Checked {
                serial,
                row,
                result,
            });
        });
        self.checking = Some((serial, task));
    }

    /// Starts one file.
    ///
    /// @param job the file.
    fn start_file(&mut self, job: FileJob) {
        let (stop, mut stop_receiver) = watch::channel(Stop::Run);
        let pool = self.pool.clone();
        let limit = self.parallel;
        let done = self.done.clone();
        let id = job.job;
        let task = tokio::spawn(async move {
            let outcome = run_file(&pool, limit, &job, &mut stop_receiver).await;
            let _ = done.send(TransferDone::File {
                job: job.job,
                outcome,
            });
        });
        self.jobs.insert(id, (stop, task));
    }

    /// Starts making a row's folders.
    ///
    /// @param job the job.
    /// @param direction where the folders are made.
    /// @param folders (relative path, full path), parents first.
    fn start_folders(
        &mut self,
        job: JobId,
        direction: Direction,
        folders: Vec<(Vec<String>, String)>,
    ) {
        let (stop, _) = watch::channel(Stop::Run);
        let pool = self.pool.clone();
        let done = self.done.clone();
        let task = tokio::spawn(async move {
            let failures = match direction {
                Direction::Upload => {
                    let main = lock(&pool).main.clone();
                    match main {
                        Some(sftp) => pipelined::make_remote_folders(&sftp, &folders).await,
                        None => Vec::new(),
                    }
                }
                Direction::Download => {
                    tokio::task::spawn_blocking(move || pipelined::make_local_folders(&folders))
                        .await
                        .unwrap_or_default()
                }
            };
            let _ = done.send(TransferDone::Folders { job, failures });
        });
        self.jobs.insert(job, (stop, task));
    }

    /// Starts giving a row's new folders their times.
    ///
    /// @param job the job.
    /// @param direction where the folders are.
    /// @param times (full path, seconds), deepest first.
    fn start_times(&mut self, job: JobId, direction: Direction, times: Vec<(String, i64)>) {
        let (stop, _) = watch::channel(Stop::Run);
        let pool = self.pool.clone();
        let done = self.done.clone();
        let task = tokio::spawn(async move {
            match direction {
                Direction::Upload => {
                    let main = lock(&pool).main.clone();
                    if let Some(sftp) = main {
                        pipelined::set_remote_folder_times(&sftp, &times).await;
                    }
                }
                Direction::Download => {
                    let _ = tokio::task::spawn_blocking(move || {
                        pipelined::set_local_folder_times(&times);
                    })
                    .await;
                }
            }
            let _ = done.send(TransferDone::Times { job });
        });
        self.jobs.insert(job, (stop, task));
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

/// Runs one file: takes a session, sends the file, gives the session back. A stop lets a
/// protected step finish (see [`pipelined::Protect`]); then Cancel deletes the part file, while
/// Pause, a lost connection or a closing window keep it for the next try.
///
/// @param pool the sessions.
/// @param limit the most slot sessions.
/// @param job the file.
/// @param stop the stop flag.
/// @return how it ended.
async fn run_file(
    pool: &SharedPool,
    limit: usize,
    job: &FileJob,
    stop: &mut watch::Receiver<Stop>,
) -> FileOutcome {
    let lease = tokio::select! {
        lease = acquire(pool, limit) => lease,
        () = stopped(stop) => return FileOutcome::Cancelled,
    };
    let lease = match lease {
        Ok(lease) => lease,
        Err(reason) => return FileOutcome::Failed(reason),
    };
    let part = match (job.direction, &job.resume) {
        // The earlier try's part file, wherever it is (this server's temp folder or the
        // destination folder); one anywhere else is never touched, the file starts again.
        (Direction::Upload, Some(recorded))
            if pipelined::upload_part_allowed(&recorded.path, lock(pool).temp.as_deref()) =>
        {
            recorded.path.clone()
        }
        (Direction::Upload, _) => upload_part(pool, &lease.session, job).await,
        (Direction::Download, _) => String::new(),
    };
    let (protect, mut protected) = pipelined::Protect::new();
    let finished = {
        let mut sending = std::pin::pin!(transfer(&lease.session, job, &part, &protect));
        let finished = tokio::select! {
            outcome = &mut sending => Some(outcome),
            () = stopped(stop) => None,
        };
        match finished {
            Some(outcome) => Some(outcome),
            // Stopped: a protected step runs to its end (or the file finishes meanwhile).
            None => tokio::select! {
                outcome = &mut sending => Some(outcome),
                () = pipelined::unprotected(&mut protected) => None,
            },
        }
    };
    if let Some(outcome) = finished {
        release(pool, lease);
        return outcome;
    }
    let discard_part = discards(stop);
    match job.direction {
        Direction::Upload => {
            if discard_part {
                // The slot's channel still carries the writes that were in flight, so the
                // part file is removed through the first session.
                let main = lock(pool).main.clone();
                let cleaner = main.unwrap_or_else(|| lease.session.clone());
                if !pipelined::remove_remote_part(&cleaner, &part).await {
                    lock(pool).leftovers.push(part);
                }
            }
        }
        Direction::Download => {
            if discard_part {
                pipelined::remove_download_part(job).await;
            }
        }
    }
    // Replies to the requests in flight may still come: the slot session is closed instead
    // of given back.
    discard(pool, lease);
    FileOutcome::Cancelled
}

/// The part file of an upload: `<random>.penssh-part` in the server temp folder when a rename
/// from there into the destination folder works (tried once per folder and connection),
/// otherwise `.<name>.penssh-part` in the destination folder.
///
/// @param pool the sessions (the temp folder and the remembered tries).
/// @param sftp the slot's session.
/// @param job the file.
/// @return the part file's full path.
async fn upload_part(pool: &SharedPool, sftp: &SftpSession, job: &FileJob) -> String {
    let fallback = pipelined::upload_part_path(job);
    let (temp, known, generation) = {
        let pool = lock(pool);
        (
            pool.temp.clone(),
            pool.renames.get(&job.folder).copied(),
            pool.generation,
        )
    };
    let Some(temp) = temp else {
        return fallback;
    };
    let works = match known {
        Some(works) => works,
        None => {
            let works = pipelined::rename_works(sftp, &temp, &job.folder).await;
            let mut pool = lock(pool);
            if pool.generation == generation {
                pool.renames.insert(job.folder.clone(), works);
            }
            works
        }
    };
    if works {
        pipelined::temp_part_path(&temp)
    } else {
        fallback
    }
}

/// A batch that ended before tar ran: nothing in the destination changed.
///
/// @param end how it ended.
/// @return the outcome.
fn unchanged(end: StreamEnd) -> TarOutcome {
    TarOutcome {
        end,
        clashes: Vec::new(),
        already: Vec::new(),
        unreadable: Vec::new(),
        whole: Some(std::collections::HashSet::new()),
    }
}

/// The window's first session while the connection a job started on is still up.
///
/// @param pool the sessions.
/// @param generation the job's connection.
/// @return the session, or None after a lost connection.
fn main_of(pool: &SharedPool, generation: u64) -> Option<Arc<SftpSession>> {
    let pool = lock(pool);
    if pool.generation == generation {
        pool.main.clone()
    } else {
        None
    }
}

/// Deletes a batch's archive on the server (best effort; one left behind is removed by the
/// 1-hour clean-up of the temp folder).
///
/// @param sftp a session on the window's connection.
/// @param archive the archive's full path.
async fn remove_archive(sftp: &SftpSession, archive: &str) {
    let _ = tokio::time::timeout(ARCHIVE_REMOVE_WAIT, sftp.remove_file(archive)).await;
}

/// Runs one tar batch: lists the folders that may hold its files now (a file that appeared
/// since Checking goes through the dialog instead), uploads the archive whole to the server
/// temp folder, checks its size and unpacks it. A stop during the upload deletes the archive;
/// the unpack is let finish. When tar fails, the half copies are deleted while the connection
/// is there.
///
/// @param pool the sessions.
/// @param limit the most slot sessions.
/// @param job the batch.
/// @param stop the stop flag.
/// @return how it ended, and the files a clean-up may look at: those that went into the
///   archive, or after a failed unpack those tar named.
async fn run_batch(
    pool: &SharedPool,
    limit: usize,
    job: &TarJob,
    stop: &mut watch::Receiver<Stop>,
) -> (TarOutcome, Vec<SentFile>) {
    let (connection, main, generation, temp) = {
        let pool = lock(pool);
        (
            pool.connection.clone(),
            pool.main.clone(),
            pool.generation,
            pool.temp.clone(),
        )
    };
    let (Some(connection), Some(main)) = (connection, main) else {
        let reason = tar_stream::stopped_text(crate::errors::RESET);
        return (unchanged(StreamEnd::Failed(reason)), Vec::new());
    };
    let present = tokio::select! {
        present = present_files(&main, job) => present,
        () = stopped(stop) => return (unchanged(StreamEnd::Stopped), Vec::new()),
    };
    let (clashes, already) = classify(job, present);
    let kept: Vec<usize> = (0..job.files.len())
        .filter(|index| !already.contains(index) && clashes.iter().all(|(clash, _)| clash != index))
        .collect();
    let files: Vec<StreamFile> = kept
        .iter()
        .filter_map(|index| job.files.get(*index).cloned())
        .collect();
    let sent: Vec<SentFile> = kept
        .iter()
        .filter_map(|index| job.sent.get(*index).cloned())
        .collect();
    let outcome = |end: StreamEnd,
                   unreadable: Vec<(usize, String)>,
                   whole: Option<std::collections::HashSet<usize>>| TarOutcome {
        end,
        clashes: clashes.clone(),
        already: already.clone(),
        unreadable,
        whole,
    };
    if files.is_empty() && job.folders.is_empty() {
        return (outcome(StreamEnd::Finished, Vec::new(), None), Vec::new());
    }
    let nothing_whole = Some(std::collections::HashSet::new());
    let lease = tokio::select! {
        lease = acquire(pool, limit) => lease,
        () = stopped(stop) => return (outcome(StreamEnd::Stopped, Vec::new(), nothing_whole), Vec::new()),
    };
    let lease = match lease {
        Ok(lease) => lease,
        Err(reason) => {
            let end = StreamEnd::Failed(tar_stream::stopped_text(&reason));
            return (outcome(end, Vec::new(), nothing_whole), Vec::new());
        }
    };
    let archive = tar_stream::archive_path_on_server(temp.as_deref(), &job.destination);
    let uploaded = tokio::select! {
        result = tar_stream::upload_archive(
            &lease.session,
            &archive,
            job.folders.clone(),
            files,
            job.progress.clone(),
        ) => Some(result),
        () = stopped(stop) => None,
    };
    let unreadable = match uploaded {
        Some(Ok(unreadable)) => {
            release(pool, lease);
            unreadable
        }
        Some(Err(reason)) => {
            discard(pool, lease);
            if let Some(main) = main_of(pool, generation) {
                remove_archive(&main, &archive).await;
            }
            return (
                outcome(StreamEnd::Failed(reason), Vec::new(), nothing_whole),
                Vec::new(),
            );
        }
        None => {
            // The slot's channel still carries writes: the archive goes through the first
            // session, and the slot session is closed.
            discard(pool, lease);
            if let Some(main) = main_of(pool, generation) {
                remove_archive(&main, &archive).await;
            }
            return (
                outcome(StreamEnd::Stopped, Vec::new(), nothing_whole),
                Vec::new(),
            );
        }
    };
    let unreadable: Vec<(usize, String)> = unreadable
        .iter()
        .filter_map(|(position, reason)| kept.get(*position).map(|index| (*index, reason.clone())))
        .collect();
    // From here a stop waits: tar on the server is not cut half way.
    job.unpacking.store(true, Ordering::Relaxed);
    let command = tar_stream::unpack_command(&job.destination, &archive, job.overwrite);
    let reason = match tar_stream::unpack(&connection, &command, &job.report).await {
        Ok(()) => return (outcome(StreamEnd::Finished, unreadable, None), sent),
        Err(reason) => reason,
    };
    let touched = written_files(job, &kept, &sent);
    let whole = match main_of(pool, generation) {
        Some(main) => {
            let whole = delete_half_copies(&main, &touched)
                .await
                .map(|whole_paths| {
                    kept.iter()
                        .zip(&sent)
                        .filter(|(_, file)| whole_paths.contains(&file.path))
                        .map(|(index, _)| *index)
                        .collect()
                });
            remove_archive(&main, &archive).await;
            whole
        }
        None => None,
    };
    (
        outcome(StreamEnd::Failed(reason), unreadable, whole),
        touched,
    )
}

/// Lists the folders a batch must look at before it starts.
///
/// @param sftp the window's first session.
/// @param job the batch.
/// @return what each of the batch's files finds at its path: (index in the job's files, what
///   is there).
async fn present_files(sftp: &SftpSession, job: &TarJob) -> Vec<(usize, DestEntry)> {
    let mut present: std::collections::HashMap<String, DestEntry> =
        std::collections::HashMap::new();
    for folder in &job.existing_folders {
        let Ok(entries) = crate::sftp::remote::list(sftp, folder).await else {
            continue;
        };
        for entry in entries {
            present.insert(
                crate::sftp::remote::join(folder, &entry.name),
                dest_entry(entry),
            );
        }
    }
    job.files
        .iter()
        .enumerate()
        .filter_map(|(index, file)| {
            present
                .get(&job.remote_path(file))
                .map(|entry| (index, entry.clone()))
        })
        .collect()
}

/// Sorts what a batch found at its files' paths: on a restart a file with the same size and
/// time is done; an overwrite batch replaces a file; anything else (and a folder always) is a
/// clash for the queue.
///
/// @param job the batch.
/// @param present (index in the job's files, what is there).
/// @return the clashes, and the indexes of the files already there.
fn classify(
    job: &TarJob,
    present: Vec<(usize, DestEntry)>,
) -> (Vec<(usize, DestEntry)>, Vec<usize>) {
    let mut clashes = Vec::new();
    let mut already = Vec::new();
    for (index, entry) in present {
        let Some(file) = job.files.get(index) else {
            continue;
        };
        if !entry.folder
            && job.recheck
            && conflict::same_size_and_time(file.size, file.modified, &entry)
        {
            already.push(index);
        } else if entry.folder || !job.overwrite {
            clashes.push((index, entry));
        }
    }
    (clashes, already)
}

/// The files of a failed unpack that may be half copies: only those tar named. A file it
/// never named, or refused because it was already there (`-k`), is not touched and does not
/// count as whole.
///
/// @param job the batch, with what tar printed.
/// @param kept the indexes (in the job's files) of the files that went into the archive.
/// @param sent the clean-up data of those files, in the same order.
/// @return the files tar may have written.
fn written_files(job: &TarJob, kept: &[usize], sent: &[SentFile]) -> Vec<SentFile> {
    let written = tar_stream::written_names(&job.report);
    kept.iter()
        .zip(sent)
        .filter(|(index, _)| {
            job.files
                .get(**index)
                .is_some_and(|file| written.contains(&tar_stream::archive_path(&file.relative)))
        })
        .map(|(_, file)| file.clone())
        .collect()
}

/// Deletes the half copies a failed tar batch left, within [`TAR_CLEANUP_WAIT`].
///
/// @param sftp a session on the window's connection.
/// @param files the batch's files.
/// @return the paths of the whole files, or None when it could not run.
async fn delete_half_copies(
    sftp: &SftpSession,
    files: &[SentFile],
) -> Option<std::collections::HashSet<String>> {
    tokio::time::timeout(TAR_CLEANUP_WAIT, tar_stream::clean_up(sftp, files))
        .await
        .ok()
        .flatten()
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

/// Checking: walks the row's sources and lists each destination folder that already exists
/// (one listing per folder).
///
/// @param sftp the window's first session.
/// @param request the row.
/// @return the planned files and folders, or why the destination could not be listed.
async fn check(sftp: &SftpSession, request: RowRequest) -> Result<Checked, String> {
    let direction = request.direction;
    let walked = match direction {
        Direction::Upload => {
            let sources = request.sources.clone();
            tokio::task::spawn_blocking(move || {
                let mut all = Walked::default();
                for source in sources {
                    let one = walk::walk_local(std::path::Path::new(&source));
                    all.entries.extend(one.entries);
                    all.skipped.extend(one.skipped);
                }
                all
            })
            .await
            .map_err(|_| "The folder could not be read.".to_owned())?
        }
        Direction::Download => {
            let mut all = Walked::default();
            for source in &request.sources {
                let one = walk::walk_remote(sftp, source).await;
                all.entries.extend(one.entries);
                all.skipped.extend(one.skipped);
            }
            all
        }
    };
    let folder = walked
        .entries
        .first()
        .is_some_and(|entry| matches!(entry.kind, WalkKind::Folder { .. }));
    let listings = list_destination(sftp, &request, &walked.entries).await?;
    Ok(Checked {
        planned: conflict::plan(&walked.entries, &listings, direction),
        skipped: walked.skipped,
        folder,
    })
}

/// Lists the destination folder and every folder under it that the source tree merges into.
///
/// @param sftp the window's first session.
/// @param request the row.
/// @param entries the source tree.
/// @return the listings by relative path, or why the destination itself could not be listed.
async fn list_destination(
    sftp: &SftpSession,
    request: &RowRequest,
    entries: &[WalkEntry],
) -> Result<std::collections::HashMap<Vec<String>, Vec<DestEntry>>, String> {
    let mut listings = std::collections::HashMap::new();
    let root = list_one(sftp, request.direction, request.destination.clone()).await?;
    listings.insert(Vec::new(), root);
    let any_case = request.direction == Direction::Download;
    for entry in entries {
        if !matches!(entry.kind, WalkKind::Folder { .. }) {
            continue;
        }
        let Some((name, parent)) = entry.relative.split_last() else {
            continue;
        };
        let merges = listings.get(parent).is_some_and(|list: &Vec<DestEntry>| {
            list.iter().any(|existing| {
                existing.folder
                    && if any_case {
                        existing.name.to_lowercase() == name.to_lowercase()
                    } else {
                        existing.name == *name
                    }
            })
        });
        if !merges {
            continue;
        }
        let mut folder = request.destination.clone();
        folder.parts.extend(entry.relative.iter().cloned());
        if let Ok(list) = list_one(sftp, request.direction, folder).await {
            listings.insert(entry.relative.clone(), list);
        }
    }
    Ok(listings)
}

/// Lists one destination folder.
///
/// @param sftp the window's first session.
/// @param direction an upload lists the server, a download this PC.
/// @param folder the folder.
/// @return its entries, or the reason.
async fn list_one(
    sftp: &SftpSession,
    direction: Direction,
    folder: Folder,
) -> Result<Vec<DestEntry>, String> {
    let entries: Vec<Entry> = match direction {
        Direction::Upload => crate::sftp::remote::list(sftp, &folder.text()).await?,
        Direction::Download => {
            tokio::task::spawn_blocking(move || crate::local::list(&folder.local_path()))
                .await
                .map_err(|_| "The folder could not be read.".to_owned())??
        }
    };
    Ok(entries.into_iter().map(dest_entry).collect())
}

/// A listed entry as a destination entry.
///
/// @param entry the entry.
/// @return the destination entry (size 0 for anything but a file).
fn dest_entry(entry: Entry) -> DestEntry {
    DestEntry {
        folder: entry.opens_as_folder(),
        permissions: entry.permissions,
        size: if entry.kind == EntryKind::File {
            entry.size
        } else {
            0
        },
        modified: entry.modified,
        name: entry.name,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use tokio::sync::mpsc;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64};

    use super::{TransferDone, Transfers, classify, lock, upload_rows, written_files};
    use crate::sftp::Folder;
    use crate::ssh::LogLevel;
    use crate::transfer::Direction;
    use crate::transfer::conflict::DestEntry;
    use crate::transfer::conflict::{Planned, PlannedFile};
    use crate::transfer::queue::Work;
    use crate::transfer::queue::{RowLabel, RowRequest, RowState, TarJob};
    use crate::transfer::resume::PartFile;
    use crate::transfer::tar_stream::{SentFile, StreamFile, TarReport};

    fn request() -> RowRequest {
        RowRequest {
            direction: Direction::Upload,
            sources: vec![r"D:\Photos\IMG_1.jpg".to_owned()],
            destination: Folder::remote(vec!["srv".to_owned()]),
            label: RowLabel::One {
                name: "IMG_1.jpg".to_owned(),
                folder: false,
            },
        }
    }

    #[test]
    fn a_stale_check_result_is_ignored() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (done, mut reports) = mpsc::unbounded_channel();
            let mut transfers = Transfers::new(4, true, done);
            transfers.queue.set_online(true);
            transfers.finished(TransferDone::Rows {
                line: "Upload IMG_1.jpg to /srv".to_owned(),
                rows: vec![request()],
            });
            let serial = transfers
                .checking
                .as_ref()
                .map(|(serial, _)| *serial)
                .unwrap();
            let row = transfers.queue.rows(Instant::now())[0].id;
            transfers.finished(TransferDone::Checked {
                serial: serial - 1,
                row,
                result: Err("An older check.".to_owned()),
            });
            assert!(
                transfers.checking.is_some(),
                "the running check can still be stopped"
            );
            assert_eq!(
                transfers.queue.rows(Instant::now())[0].state,
                RowState::Checking
            );
            // The running check ends (no session here) and counts.
            let report = reports.recv().await.unwrap();
            transfers.finished(report);
            assert!(transfers.checking.is_none());
            assert_eq!(
                transfers.queue.rows(Instant::now())[0].state,
                RowState::Failed
            );
        });
    }

    #[test]
    fn cancel_deletes_the_part_files_its_row_left() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (done, _reports) = mpsc::unbounded_channel();
            let mut transfers = Transfers::new(4, false, done);
            let temp = std::env::temp_dir().join(format!(
                "penssh-cancel-test-{}",
                crate::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&temp).unwrap();
            let local_part = temp.join("IMG_1.jpg.penssh-part");
            std::fs::write(&local_part, b"half").unwrap();
            let now = Instant::now();
            let row = transfers.queue.add(RowRequest {
                direction: Direction::Download,
                sources: vec!["/srv/IMG_1.jpg".to_owned()],
                destination: Folder::from_local_path(&temp).unwrap(),
                label: RowLabel::One {
                    name: "IMG_1.jpg".to_owned(),
                    folder: false,
                },
            });
            transfers.queue.set_online(true);
            transfers.queue.next_work(now);
            let planned = Planned {
                files: vec![PlannedFile {
                    relative: vec!["IMG_1.jpg".to_owned()],
                    source: "/srv/IMG_1.jpg".to_owned(),
                    size: 8,
                    modified: Some(1_700_000_000),
                    existing: None,
                    failed: None,
                }],
                ..Planned::default()
            };
            transfers
                .queue
                .checked(row, planned, Vec::new(), Some(false), now);
            let work = transfers.queue.next_work(now);
            let Some(Work::File(job)) = work.first() else {
                panic!("the file starts: {work:?}");
            };
            // The download stopped after writing half its part file on this PC.
            job.track.set_part(PartFile {
                path: local_part.to_string_lossy().into_owned(),
                size: 8,
                modified: Some(1_700_000_000),
            });
            transfers.pause(row);
            assert!(local_part.exists(), "Pause keeps the part file");
            // An upload part a cancelled job could not remove waits for the clean-up too.
            lock(&transfers.pool)
                .leftovers
                .push("/srv/.a.jpg.penssh-part".to_owned());

            transfers.cancel(row);
            assert_eq!(
                transfers.orphans,
                vec!["/srv/.a.jpg.penssh-part".to_owned()],
                "not connected: the clean-up waits for the next connection"
            );
            assert!(!transfers.cleaning);
            for _ in 0..100 {
                if !local_part.exists() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            assert!(!local_part.exists(), "Cancel deletes the part file");
            std::fs::remove_dir_all(&temp).unwrap();
        });
    }

    #[test]
    fn fifty_plain_files_of_one_folder_are_one_row() {
        let temp =
            std::env::temp_dir().join(format!("penssh-rows-test-{}", crate::profiles::new_id(&[])));
        std::fs::create_dir_all(temp.join("sub")).unwrap();
        let mut paths = vec![temp.join("sub")];
        for index in 0..50 {
            let path = temp.join(format!("f{index:02}.txt"));
            std::fs::write(&path, b"x").unwrap();
            paths.push(path);
        }
        let to = Folder::remote(vec!["srv".to_owned()]);
        let rows = upload_rows(&paths, &to);
        let few = upload_rows(&paths[..40], &to);
        let _ = std::fs::remove_dir_all(&temp);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].label,
            RowLabel::One {
                name: "sub".to_owned(),
                folder: true
            }
        );
        assert_eq!(rows[1].label, RowLabel::Files(50));
        assert_eq!(rows[1].sources.len(), 50);
        assert_eq!(few.len(), 40);
    }

    /// A batch of three files under /srv.
    fn batch(overwrite: bool, recheck: bool) -> TarJob {
        let file = |name: &str| StreamFile {
            relative: vec![name.to_owned()],
            source: format!("D:\\{name}"),
            size: 10,
            modified: Some(1_000),
            mode: None,
        };
        TarJob {
            job: 1,
            row: 1,
            destination: "/srv".to_owned(),
            folders: Vec::new(),
            files: vec![file("a"), file("b"), file("c")],
            sent: Vec::new(),
            existing_folders: vec!["/srv".to_owned()],
            overwrite,
            recheck,
            progress: Arc::new(AtomicU64::new(0)),
            unpacking: Arc::new(AtomicBool::new(false)),
            report: Default::default(),
        }
    }

    #[test]
    fn a_batch_sorts_what_it_finds_at_its_paths() {
        let found = |name: &str, folder: bool, size: u64| DestEntry {
            name: name.to_owned(),
            folder,
            size,
            modified: Some(1_000),
            permissions: None,
        };
        let present = vec![
            (0, found("a", false, 10)),
            (1, found("b", false, 4)),
            (2, found("c", true, 0)),
        ];
        // A first try: anything there asks or fails.
        let (clashes, already) = classify(&batch(false, false), present.clone());
        assert_eq!(
            clashes.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert!(already.is_empty());
        // A restart: the same size and time is done.
        let (clashes, already) = classify(&batch(false, true), present.clone());
        assert_eq!(already, [0]);
        assert_eq!(
            clashes.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            [1, 2]
        );
        // An overwrite batch replaces files, never a folder.
        let (clashes, already) = classify(&batch(true, false), present);
        assert!(already.is_empty());
        assert_eq!(
            clashes.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            [2]
        );
    }

    #[test]
    fn a_failed_unpack_cleans_up_only_the_files_tar_named() {
        let job = batch(false, false);
        let sent: Vec<SentFile> = ["a", "b", "c"]
            .iter()
            .map(|name| SentFile {
                path: format!("/srv/{name}"),
                size: 10,
                modified: Some(1_000),
                original: None,
            })
            .collect();
        // "a" appeared in the destination after the batch listed /srv: tar -k refused it.
        // "b" was written. tar never got to "c".
        *job.report.lock().unwrap() = TarReport::new(
            b"a\nb\n",
            b"tar: a: Cannot open: File exists\ntar: Exiting with failure status due to previous errors\n",
        );
        let touched = written_files(&job, &[0, 1, 2], &sent);
        assert_eq!(
            touched
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            ["/srv/b"]
        );
        // The indexes are those of the job's files: a file left out of the archive is skipped.
        let touched = written_files(&job, &[1, 2], &sent[1..]);
        assert_eq!(touched.len(), 1);
        assert_eq!(touched[0].path, "/srv/b");
        // tar printed nothing (it never ran): nothing is touched.
        *job.report.lock().unwrap() = TarReport::default();
        assert!(written_files(&job, &[0, 1, 2], &sent).is_empty());
    }

    #[test]
    fn transfers_start_once_the_server_is_prepared() {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        transfers.queue.set_ready(false);
        // An answer for an older connection is ignored.
        transfers.prepared(7, Some(true), Ok("/home/a/.penssh-tmp".to_owned()));
        assert!(lock(&transfers.pool).temp.is_none());
        assert!(transfers.logs.is_empty());

        transfers.prepared(0, Some(true), Ok("/home/a/.penssh-tmp".to_owned()));
        assert_eq!(
            lock(&transfers.pool).temp.as_deref(),
            Some("/home/a/.penssh-tmp")
        );
        assert_eq!(
            transfers.logs,
            vec![(LogLevel::Info, "tar found on the server".to_owned())]
        );

        transfers.logs.clear();
        transfers.prepared(0, None, Err("Permission denied.".to_owned()));
        assert!(lock(&transfers.pool).temp.is_none());
        assert_eq!(
            transfers.logs,
            vec![(
                LogLevel::Warning,
                "Could not use the server temp folder ~/.penssh-tmp/: Permission denied. Tar \
                 batches and part files go to the destination folders."
                    .to_owned()
            )]
        );
    }
}
