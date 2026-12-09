//! The transfers of one SFTP window's task (docs/spec.md, Milestone 7): runs what the queue
//! (`transfer::queue`) asks for on the engine thread, gives each running file an SFTP session
//! of its own on the window's connection, and fills the snapshot's queue rows at most 10 times
//! a second.
//!
//! - **Slots**: each running file takes a session from a pool. A new session is a channel of
//!   its own (so one channel's SSH window does not cap all transfers together); sessions idle
//!   for 30 s are closed. If the server refuses another channel, transfers share the window's
//!   first session. The pane listings and Checking keep the first session.
//! - **Cancel and disconnect** tell the running jobs to stop; each job then deletes its part
//!   file and gives its session back.
//! - **Tar**: after each connection `tar --version` is probed once; a row the queue sends as a
//!   tar stream runs on an exec channel of its own (`transfer::tar_stream`). A stream that
//!   stops early deletes its half copies itself, or the queue has them deleted after the
//!   reconnect.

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
use crate::transfer::tar_stream::{self, StreamEnd, StreamFile, StreamResult};
use crate::transfer::walk::{self, WalkEntry, WalkKind, Walked};

/// A slot session without work for this long is closed.
const IDLE_SESSION: Duration = Duration::from_secs(30);
/// The rows are published at most this often while transfers run.
pub(super) const PUBLISH_EVERY: Duration = Duration::from_millis(100);
/// An upload of at least this many plain files from one folder is one row ("412 files").
const FILES_ROW: usize = 50;
/// Deleting the half copies of a stopped tar stream may take this long.
const TAR_CLEANUP_WAIT: Duration = Duration::from_secs(10);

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
        /// Half copies of cancelled tar streams that could not be deleted.
        tar_left: Vec<Vec<(String, u64)>>,
    },
    /// The `tar --version` probe of a connection answered.
    Probe {
        /// The connection it ran on; an older one's answer is ignored.
        generation: u64,
        found: bool,
    },
    /// A tar stream ended.
    Tar {
        job: JobId,
        row: RowId,
        outcome: TarOutcome,
        /// (full remote path, source size) of the files that went into the stream, for a
        /// clean-up when the row is gone and the stream could not delete its half copies.
        files: Vec<(String, u64)>,
    },
    /// The clean-up of a stopped tar stream ended.
    TarCleaned {
        job: JobId,
        done: bool,
    },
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
    /// Upload part files a stopped job could not remove (the connection was gone), with their
    /// rows. A restart of the row removes them; Cancel of the row hands them to the clean-up.
    leftovers: Vec<(RowId, String)>,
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

/// Waits until a job is told to stop (or its window is gone).
///
/// @param stop the job's stop flag.
async fn stopped(stop: &mut watch::Receiver<bool>) {
    loop {
        if *stop.borrow() {
            return;
        }
        if stop.changed().await.is_err() {
            return;
        }
    }
}

/// The transfers of one window.
pub(super) struct Transfers {
    queue: Queue,
    parallel: usize,
    pool: SharedPool,
    done: mpsc::UnboundedSender<TransferDone>,
    /// The stop flags and tasks of the running jobs.
    jobs: std::collections::HashMap<JobId, (watch::Sender<bool>, JoinHandle<()>)>,
    /// The running check and its serial.
    checking: Option<(u64, JoinHandle<()>)>,
    check_serial: u64,
    /// Part files of cancelled rows still to remove on the server.
    orphans: Vec<String>,
    /// Half copies of cancelled rows' tar streams still to delete: (full path, source size).
    tar_orphans: Vec<Vec<(String, u64)>>,
    /// The task that removes the orphans.
    cleaner: Option<JoinHandle<()>>,
    /// Use the tar stream when the server has tar.
    tar_stream: bool,
    /// The local part files of running downloads, removed at the latest when the window closes.
    download_parts: std::collections::HashMap<JobId, PathBuf>,
    /// The orphans are being removed: no job starts meanwhile, so none can make a part file
    /// of the same name.
    cleaning: bool,
    /// Log lines of the transfers that are not the queue's.
    logs: Vec<(LogLevel, String)>,
    /// The rows changed since the last publish.
    dirty: bool,
    last_publish: Instant,
}

impl Transfers {
    /// The transfers of a new window.
    ///
    /// @param parallel the parallel limit from `settings.toml`.
    /// @param tar_stream use the tar stream when the server has tar.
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
            checking: None,
            check_serial: 0,
            orphans: Vec::new(),
            tar_orphans: Vec::new(),
            cleaner: None,
            tar_stream,
            download_parts: std::collections::HashMap::new(),
            cleaning: false,
            logs: Vec::new(),
            dirty: false,
            last_publish: Instant::now(),
        }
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
            pool.main = Some(main);
            pool.idle.clear();
            pool.open = 0;
            pool.refused = false;
            pool.generation
        };
        if self.tar_stream {
            // Rows that could go as a tar stream wait for the probe's answer.
            self.queue.set_tar_found(None);
            let done = self.done.clone();
            tokio::spawn(async move {
                let found = tar_stream::probe(&connection).await;
                let _ = done.send(TransferDone::Probe { generation, found });
            });
        } else {
            self.queue.set_tar_found(Some(false));
        }
        self.queue.set_online(true);
        self.dirty = true;
        self.clean();
        self.pump();
    }

    /// The connection dropped: Checking and Running rows pause and their jobs stop.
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
        self.stop_jobs(&jobs, stop_check);
        self.dirty = true;
    }

    /// Stops every job (the window closes).
    ///
    /// @return the tasks, which delete their part files (and a tar stream its half copies)
    ///   before they end, and the clean-up of cancelled rows when it runs.
    pub(super) fn stop_all(&mut self) -> Vec<JoinHandle<()>> {
        if let Some((_, checking)) = self.checking.take() {
            checking.abort();
        }
        let mut tasks: Vec<JoinHandle<()>> = self
            .jobs
            .drain()
            .map(|(_, (stop, task))| {
                let _ = stop.send(true);
                task
            })
            .collect();
        tasks.extend(self.cleaner.take());
        tasks
    }

    /// The local part files of the running downloads.
    ///
    /// @return their paths.
    pub(super) fn local_parts(&self) -> Vec<PathBuf> {
        self.download_parts.values().cloned().collect()
    }

    /// Tells jobs to stop.
    ///
    /// @param jobs the jobs.
    /// @param stop_check also stop the running check.
    fn stop_jobs(&mut self, jobs: &[JobId], stop_check: bool) {
        for job in jobs {
            if let Some((stop, _)) = self.jobs.remove(job) {
                let _ = stop.send(true);
            }
        }
        if stop_check && let Some((_, checking)) = self.checking.take() {
            checking.abort();
        }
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
            self.stop_jobs(&jobs, stop_check);
        }
        {
            let mut pool = lock(&self.pool);
            let (cancelled, kept): (Vec<_>, Vec<_>) = pool
                .leftovers
                .drain(..)
                .partition(|(owner, _)| *owner == row);
            pool.leftovers = kept;
            self.orphans
                .extend(cancelled.into_iter().map(|(_, part)| part));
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
                self.download_parts.remove(&job);
                self.queue.file_finished(job, outcome, now);
            }
            TransferDone::Probe { generation, found } => {
                if lock(&self.pool).generation != generation {
                    return;
                }
                self.queue.set_tar_found(Some(found));
                let line = if found {
                    "tar found on the server"
                } else {
                    "tar not found on the server: files go one by one"
                };
                self.logs.push((LogLevel::Info, line.to_owned()));
            }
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
        }
        self.dirty = true;
        self.pump();
    }

    /// Removes the part files and tar half copies of cancelled rows with the first session,
    /// when connected.
    fn clean(&mut self) {
        if self.cleaning || (self.orphans.is_empty() && self.tar_orphans.is_empty()) {
            return;
        }
        let Some(main) = lock(&self.pool).main.clone() else {
            return;
        };
        self.cleaning = true;
        let parts = std::mem::take(&mut self.orphans);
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

    /// Starts what the queue says can start now.
    fn pump(&mut self) {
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
    }

    /// Starts a tar stream.
    ///
    /// @param job the stream.
    fn start_tar(&mut self, job: TarJob) {
        let (stop, mut stop_receiver) = watch::channel(false);
        let pool = self.pool.clone();
        let done = self.done.clone();
        let id = job.job;
        let task = tokio::spawn(async move {
            let (outcome, files) = run_tar(&pool, &job, &mut stop_receiver).await;
            let _ = done.send(TransferDone::Tar {
                job: job.job,
                row: job.row,
                outcome,
                files,
            });
        });
        self.jobs.insert(id, (stop, task));
    }

    /// Starts deleting the half copies of a stopped tar stream.
    ///
    /// @param job the job.
    /// @param files (full remote path, source size) of the stream's files.
    fn start_tar_cleanup(&mut self, job: JobId, files: Vec<(String, u64)>) {
        let (stop, _) = watch::channel(false);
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
        if job.direction == Direction::Upload {
            // The job removes an old part file of its own before it sends.
            let part = pipelined::upload_part_path(&job);
            lock(&self.pool)
                .leftovers
                .retain(|(_, leftover)| *leftover != part);
        } else {
            let (_, part) = pipelined::download_paths(&job);
            self.download_parts.insert(job.job, part);
        }
        let (stop, mut stop_receiver) = watch::channel(false);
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
        let (stop, _) = watch::channel(false);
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
        let (stop, _) = watch::channel(false);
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
        let moving = self.queue.running_jobs() > 0;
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
        let rows = self.queue.rows(now);
        snapshot.queue_summary = queue::summarize(&rows, !connected && self.queue.active());
        snapshot.busy = queue::busy_counts(&rows);
        snapshot.queue = Arc::new(rows);
        snapshot.file_exists = self.queue.question();
        self.dirty = false;
        self.last_publish = now;
    }
}

/// Runs one file: takes a session, sends the file, gives the session back. A stop lets a
/// protected step finish (see [`pipelined::Protect`]), then deletes the part file.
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
    stop: &mut watch::Receiver<bool>,
) -> FileOutcome {
    let lease = tokio::select! {
        lease = acquire(pool, limit) => lease,
        () = stopped(stop) => {
            if job.direction == Direction::Download {
                pipelined::remove_download_part(job).await;
            }
            return FileOutcome::Cancelled;
        }
    };
    let lease = match lease {
        Ok(lease) => lease,
        Err(reason) => return FileOutcome::Failed(reason),
    };
    let (protect, mut protected) = pipelined::Protect::new();
    let finished = {
        let mut sending = std::pin::pin!(transfer(&lease.session, job, &protect));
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
    match job.direction {
        Direction::Upload => {
            // The slot's channel still carries the writes that were in flight, so the part
            // file is removed through the first session, and the slot session is closed
            // instead of given back.
            let main = lock(pool).main.clone();
            let cleaner = main.unwrap_or_else(|| lease.session.clone());
            if !pipelined::remove_upload_part(&cleaner, job).await {
                lock(pool)
                    .leftovers
                    .push((job.row, pipelined::upload_part_path(job)));
            }
            discard(pool, lease);
        }
        Direction::Download => {
            pipelined::remove_download_part(job).await;
            discard(pool, lease);
        }
    }
    FileOutcome::Cancelled
}

/// Runs a tar stream: lists the folders that existed at Checking again (a file that appeared
/// since then goes through the dialog instead), streams the rest, and after an early stop
/// deletes the half copies while the connection is there.
///
/// @param pool the sessions.
/// @param job the stream.
/// @param stop the stop flag.
/// @return how it ended, and (full path, source size) of the files that went into the stream.
async fn run_tar(
    pool: &SharedPool,
    job: &TarJob,
    stop: &mut watch::Receiver<bool>,
) -> (TarOutcome, Vec<(String, u64)>) {
    let (connection, main, generation) = {
        let pool = lock(pool);
        (pool.connection.clone(), pool.main.clone(), pool.generation)
    };
    let (Some(connection), Some(main)) = (connection, main) else {
        let outcome = TarOutcome {
            end: StreamEnd::Failed(tar_stream::stopped_text(crate::errors::RESET)),
            clashes: Vec::new(),
            unreadable: Vec::new(),
            whole: None,
        };
        return (outcome, Vec::new());
    };
    let clashes = present_before(&main, job).await;
    let kept: Vec<usize> = (0..job.files.len())
        .filter(|index| clashes.iter().all(|(clash, _)| clash != index))
        .collect();
    let files: Vec<StreamFile> = kept
        .iter()
        .filter_map(|index| job.files.get(*index).cloned())
        .collect();
    let paths: Vec<(String, u64)> = files
        .iter()
        .map(|file| (job.remote_path(file), file.size))
        .collect();
    let result: StreamResult = tar_stream::send(
        &connection,
        &job.destination,
        job.folders.clone(),
        files,
        job.progress.clone(),
        stopped(stop),
    )
    .await;
    let unreadable = result
        .unreadable
        .iter()
        .filter_map(|(position, reason)| kept.get(*position).map(|index| (*index, reason.clone())))
        .collect();
    let whole = if result.end == StreamEnd::Finished {
        None
    } else {
        // After a lost connection the pool has no session of this connection any more.
        let main_now = {
            let pool = lock(pool);
            if pool.generation == generation {
                pool.main.clone()
            } else {
                None
            }
        };
        match main_now {
            Some(main) => delete_half_copies(&main, &paths).await.map(|whole_paths| {
                kept.iter()
                    .zip(&paths)
                    .filter(|(_, (path, _))| whole_paths.contains(path))
                    .map(|(index, _)| *index)
                    .collect()
            }),
            None => None,
        }
    };
    let outcome = TarOutcome {
        end: result.end,
        clashes,
        unreadable,
        whole,
    };
    (outcome, paths)
}

/// Lists the folders of a stream that existed at Checking and finds the stream's files that
/// are there now.
///
/// @param sftp the window's first session.
/// @param job the stream.
/// @return (index in the job's files, what is there).
async fn present_before(sftp: &SftpSession, job: &TarJob) -> Vec<(usize, DestEntry)> {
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

/// Deletes the half copies a stopped tar stream left, within [`TAR_CLEANUP_WAIT`].
///
/// @param sftp a session on the window's connection.
/// @param files (full remote path, source size) of the stream's files.
/// @return the paths of the whole files, or None when it could not run.
async fn delete_half_copies(
    sftp: &SftpSession,
    files: &[(String, u64)],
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
/// @param protect marks the steps a stop lets finish.
/// @return how it ended.
async fn transfer(sftp: &SftpSession, job: &FileJob, protect: &pipelined::Protect) -> FileOutcome {
    job.progress.store(0, Ordering::Relaxed);
    match job.direction {
        Direction::Upload => pipelined::upload(sftp, job, protect).await,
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

    use super::{TransferDone, Transfers, lock, upload_rows};
    use crate::sftp::Folder;
    use crate::transfer::Direction;
    use crate::transfer::queue::{RowLabel, RowRequest, RowState};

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
    fn cancel_hands_the_part_files_of_its_row_to_the_clean_up() {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        lock(&transfers.pool).leftovers = vec![
            (1, "/srv/.a.jpg.penssh-part".to_owned()),
            (2, "/srv/.b.jpg.penssh-part".to_owned()),
        ];
        transfers.cancel(1);
        assert_eq!(
            transfers.orphans,
            vec!["/srv/.a.jpg.penssh-part".to_owned()]
        );
        assert_eq!(
            lock(&transfers.pool).leftovers,
            vec![(2, "/srv/.b.jpg.penssh-part".to_owned())]
        );
        // Not connected: the clean-up waits for the next connection.
        assert!(!transfers.cleaning);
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
}
