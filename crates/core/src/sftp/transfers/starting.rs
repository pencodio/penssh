//! How the transfers start work: pumping the queue and starting a tar batch, a file check, a file,
//! the folders and the times.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use super::{
    Direction, FileJob, Instant, JobId, RowId, RowRequest, SentFile, Stop, TarJob, TransferDone,
    Transfers, Work, checking, delete_half_copies, lock, pipelined, run_batch, run_file, watch,
};

impl Transfers {
    /// Starts what the queue says can start now, after the part files nothing goes on from
    /// are deleted.
    pub(super) fn pump(&mut self) {
        self.drop_parts();
        // Archive jobs run outside the slots and without the connection's readiness.
        self.jobs_pump();
        if self.cleaning {
            return;
        }
        for work in self.queue.next_work(Instant::now()) {
            match work {
                Work::Check {
                    row,
                    request,
                    found,
                } => self.start_check(row, request, found),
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
    pub(super) fn start_tar(&mut self, job: TarJob) {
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
    pub(super) fn start_tar_cleanup(&mut self, job: JobId, files: Vec<SentFile>) {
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
    /// @param found counts the files the check finds, for the Queue tab.
    pub(super) fn start_check(&mut self, row: RowId, request: RowRequest, found: Arc<AtomicUsize>) {
        let main = lock(&self.pool).main.clone();
        let done = self.done.clone();
        self.check_serial += 1;
        let serial = self.check_serial;
        let task = tokio::spawn(async move {
            let result = match main {
                Some(sftp) => checking::check(&sftp, request, found).await,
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
    pub(super) fn start_file(&mut self, job: FileJob) {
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
    pub(super) fn start_folders(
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
    pub(super) fn start_times(
        &mut self,
        job: JobId,
        direction: Direction,
        times: Vec<(String, i64)>,
    ) {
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
}
