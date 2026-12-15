//! How the transfers take the end of a job: the outcome of a file or batch, the answer of a
//! preparation, and the clean-up that follows.

use super::{
    Instant, LogLevel, StreamEnd, TransferDone, Transfers, delete_half_copies, lock, pipelined,
    tar_stream,
};

impl Transfers {
    /// Handles a job's report.
    ///
    /// @param done the report.
    pub(in super::super) fn finished(&mut self, done: TransferDone) {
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
            TransferDone::Job(report) => self.job_finished(report, now),
            TransferDone::Removed { removal, result } => self.sources_removed(&removal, result),
        }
        self.remove_arrived_sources();
        self.dirty = true;
        self.pump();
    }

    /// The server of a connection is ready: notes its temp folder and whether it has tar, and
    /// lets transfers start.
    ///
    /// @param generation the connection the preparation ran on; an older one is ignored.
    /// @param tar whether the server has tar; None when tar batches are off in the settings.
    /// @param temp the server temp folder's full path, or why it cannot be used.
    pub(super) fn prepared(
        &mut self,
        generation: u64,
        tar: Option<bool>,
        temp: Result<String, String>,
    ) {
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
    pub(super) fn clean(&mut self) {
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
}
