//! The job list of one SFTP window (compress and extract, Milestone 12; copy and move of a
//! paste, Milestone 13; delete on the server, Milestone 16, `deleting.rs`): its queue rows
//! (docs/spec.md, Milestone 12, "Queue rows" and "When a job ends"; Milestone 13, "Local copy
//! and move"): what
//! each row asked for, its state, its counters and its Log lines (`row.rs`: how the Queue tab
//! shows a row, screen 2.19).
//!
//! Like the transfer queue, this is plain state without I/O: the window's task
//! (`sftp/transfers/jobs.rs`) starts what [`JobList::start`] hands out and tells the
//! list how each job ended. At most one local and one remote job run at a time; the others wait.
//! Job rows are never paused, journaled or resumed after a restart.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::archive::remote::CONNECTION_LOST;
use crate::archive::{CompressDone, ExtractDone, JobProgress};
use crate::jobs::progress::EarlierTry;
use crate::paste::{PasteDone, PasteEntry, PasteKind, not_removed_line};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::{self, QueueRow, RowId, SPEED_WINDOW, files_text};

mod deleting;
pub mod progress;
mod row;

use row::Phase;
pub use row::{JobRow, job_buttons_for};

/// The note part of a row that runs on the server.
pub const ON_THE_SERVER: &str = "on the server";

/// What one job row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobRequest {
    /// Pack entries of a folder into a new archive in that folder.
    Compress {
        /// The pane's folder.
        folder: Folder,
        /// The selected names in it.
        names: Vec<String>,
        /// The new archive's file name; its ending gives the format.
        archive: String,
    },
    /// Unpack one archive into a folder.
    Extract {
        /// The folder of the archive.
        folder: Folder,
        /// The archive's file name.
        archive: String,
        /// The destination folder (made when it does not exist).
        into: Folder,
        /// The archive's size from the listing, for the Size column before the job reads it.
        size: Option<u64>,
    },
    /// Copy or move items into a folder of their own pane (a paste).
    Paste {
        kind: PasteKind,
        /// The items with the names they get.
        entries: Vec<PasteEntry>,
        /// The destination folder.
        to: Folder,
        /// The items as the row names them: "Holiday/", "IMG_1.jpg", "3 files", "4 items".
        what: String,
        /// The names were checked when the job first started; a Retry keeps them.
        named: bool,
    },
    /// Delete items of a folder on the server (Milestone 16), after the safety rules.
    Delete {
        /// The pane's folder.
        folder: Folder,
        /// The selected names in it.
        names: Vec<String>,
        /// The selection as the row names it: "logs/", "3 items".
        what: String,
    },
}

impl JobRequest {
    /// The archive's file name (a paste: the text of its items).
    ///
    /// @return the name.
    pub fn archive(&self) -> &str {
        match self {
            JobRequest::Compress { archive, .. } | JobRequest::Extract { archive, .. } => archive,
            JobRequest::Paste { what, .. } | JobRequest::Delete { what, .. } => what,
        }
    }

    /// Tells whether this is an extract.
    ///
    /// @return true for an extract.
    pub fn is_extract(&self) -> bool {
        matches!(self, JobRequest::Extract { .. })
    }

    /// Tells whether this is a delete on the server.
    ///
    /// @return true for a delete.
    pub fn is_delete(&self) -> bool {
        matches!(self, JobRequest::Delete { .. })
    }
}

/// A job to start now.
#[derive(Debug, Clone)]
pub struct JobStart {
    pub row: RowId,
    pub side: Side,
    pub request: JobRequest,
    /// The try's counters and stop flag.
    pub progress: Arc<JobProgress>,
    /// What an earlier try left on the server, to clear before this try runs.
    pub cleanup: EarlierTry,
}

/// The job rows of one window.
#[derive(Debug, Default)]
pub struct JobList {
    rows: Vec<JobRow>,
    logs: Vec<(LogLevel, String)>,
    /// Cancelled jobs whose task has not ended yet: their side stays busy, so the next job
    /// does not meet their files.
    cancelled: Vec<(RowId, Side)>,
    /// The window is not connected: remote rows wait.
    server_offline: bool,
}

impl JobList {
    /// No rows.
    ///
    /// @return the list.
    pub fn new() -> JobList {
        JobList::default()
    }

    /// The rows in the order they were added.
    ///
    /// @return the rows.
    pub fn rows(&self) -> &[JobRow] {
        &self.rows
    }

    /// Tells whether a row is an archive row of this list.
    ///
    /// @param row the row.
    /// @return true when it is.
    pub fn has(&self, row: RowId) -> bool {
        self.rows.iter().any(|candidate| candidate.id == row)
    }

    /// Takes the Log lines written since the last call.
    ///
    /// @return the lines.
    pub fn take_logs(&mut self) -> Vec<(LogLevel, String)> {
        std::mem::take(&mut self.logs)
    }

    /// Tells whether a job holds a side (so the rows move and are published often).
    ///
    /// @return true while one is Checking or Running.
    pub fn running(&self) -> bool {
        self.rows.iter().any(JobRow::busy)
    }

    /// Adds a row; it waits for its side.
    ///
    /// @param id the row id (from the queue, so all rows keep the order they were added in).
    /// @param side the pane.
    /// @param request what to do.
    pub fn add(&mut self, id: RowId, side: Side, request: JobRequest) {
        self.rows.push(JobRow {
            id,
            side,
            request,
            phase: Phase::Waiting,
            progress: Arc::new(JobProgress::default()),
            checked: None,
            done_files: 0,
            kept: 0,
            skipped: 0,
            not_removed: Vec::new(),
            reason: None,
            started: None,
            samples: VecDeque::new(),
            last: None,
            leftover: EarlierTry::default(),
        });
    }

    /// Starts the first waiting row of each side that has no job: a compress goes Checking, an
    /// extract Running. Remote rows wait while the window is not connected.
    ///
    /// @param now the time.
    /// @return the jobs to start.
    pub fn start(&mut self, now: Instant) -> Vec<JobStart> {
        let mut started = Vec::new();
        for side in [Side::Local, Side::Remote] {
            if self.rows.iter().any(|row| row.side == side && row.busy())
                || self.cancelled.iter().any(|(_, held)| *held == side)
                || (side == Side::Remote && self.server_offline)
            {
                continue;
            }
            let Some(row) = self
                .rows
                .iter_mut()
                .find(|row| row.side == side && row.phase == Phase::Waiting)
            else {
                continue;
            };
            row.phase = if row.request.is_extract() {
                Phase::Running
            } else {
                Phase::Checking
            };
            row.progress = Arc::new(JobProgress::default());
            row.checked = None;
            row.last = None;
            row.reason = None;
            row.kept = 0;
            row.skipped = 0;
            row.not_removed.clear();
            row.started = Some(now);
            row.samples.clear();
            started.push(JobStart {
                row: row.id,
                side,
                request: row.request.clone(),
                progress: row.progress.clone(),
                cleanup: std::mem::take(&mut row.leftover),
            });
        }
        started
    }

    /// The window connected or lost its connection: remote rows wait while it is offline.
    ///
    /// @param online true while connected.
    pub fn set_server_online(&mut self, online: bool) {
        self.server_offline = !online;
    }

    /// The connection dropped: every remote row that runs fails with [`CONNECTION_LOST`] and
    /// remembers what its try may have left on the server, for a Retry. Cancelled remote jobs
    /// free their side. Remote rows that wait go on waiting.
    ///
    /// @param now the time.
    /// @return the rows whose tasks are to be stopped.
    pub fn connection_lost(&mut self, now: Instant) -> Vec<RowId> {
        self.server_offline = true;
        let mut ended: Vec<RowId> = self
            .rows
            .iter()
            .filter(|row| row.side == Side::Remote && row.busy())
            .map(|row| row.id)
            .collect();
        for row in &ended {
            let reason = self
                .rows
                .iter()
                .find(|candidate| candidate.id == *row)
                .and_then(JobRow::delete_connection_lost)
                .unwrap_or_else(|| CONNECTION_LOST.to_owned());
            self.failed(*row, &reason, now);
        }
        let cancelled: Vec<RowId> = self
            .cancelled
            .iter()
            .filter(|(_, side)| *side == Side::Remote)
            .map(|(row, _)| *row)
            .collect();
        for row in &cancelled {
            self.release(*row);
        }
        ended.extend(cancelled);
        ended
    }

    /// The row of an id, to change.
    ///
    /// @param row the row.
    /// @return the row, or None when it is gone.
    fn row_mut(&mut self, row: RowId) -> Option<&mut JobRow> {
        self.rows.iter_mut().find(|candidate| candidate.id == row)
    }

    /// A compress's Checking ended: it runs, or fails with the reason.
    ///
    /// @param row the row.
    /// @param result the files and bytes found, and the walk's Log lines; or the reason.
    /// @param now the time.
    pub fn checked(
        &mut self,
        row: RowId,
        result: Result<(u64, u64, Vec<String>), String>,
        now: Instant,
    ) {
        let Some(found) = self
            .row_mut(row)
            .filter(|found| found.phase == Phase::Checking)
        else {
            return;
        };
        match result {
            Ok((files, bytes, skipped)) => {
                found.checked = Some((files, bytes));
                found.phase = Phase::Running;
                for line in skipped {
                    self.logs.push((LogLevel::Info, line));
                }
            }
            Err(reason) => self.failed(row, &reason, now),
        }
    }

    /// Ends a try: keeps its counters for the bar.
    ///
    /// @param row the row.
    /// @param phase Done or Failed.
    /// @param now the time.
    /// @return the row and how long the try took, or None when the row is gone or did not run.
    fn end(&mut self, row: RowId, phase: Phase, now: Instant) -> Option<(&mut JobRow, Duration)> {
        let found = self.rows.iter_mut().find(|candidate| candidate.id == row)?;
        if !found.busy() {
            return None;
        }
        found.last = Some(found.progress.counts());
        found.leftover = found.progress.earlier_try();
        // A Retry of a paste on the server leaves out the items that arrived.
        let finished = found.progress.finished_items();
        if phase == Phase::Failed
            && !finished.is_empty()
            && let JobRequest::Paste { entries, .. } = &mut found.request
        {
            entries.retain(|entry| !finished.contains(&entry.source));
        }
        found.phase = phase;
        found.samples.clear();
        let took = found.started.map_or(Duration::ZERO, |started| {
            now.saturating_duration_since(started)
        });
        Some((found, took))
    }

    /// A compress ended well: the row is Done.
    ///
    /// @param row the row.
    /// @param done what was packed.
    /// @param now the time.
    pub fn compressed(&mut self, row: RowId, done: &CompressDone, now: Instant) {
        self.release(row);
        let Some((found, took)) = self.end(row, Phase::Done, now) else {
            return;
        };
        found.done_files = done.files;
        let line = format!(
            "Done {} in {} ({}, {})",
            found.request.archive(),
            queue::format_duration(took),
            files_text(usize::try_from(done.files).unwrap_or(usize::MAX)),
            queue::format_size(done.bytes)
        );
        self.logs.push((LogLevel::Info, line));
    }

    /// An extract ended: Done, or Failed when files failed. The skipped members and the failed
    /// files get their Log lines.
    ///
    /// @param row the row.
    /// @param done what was extracted.
    /// @param now the time.
    pub fn extracted(&mut self, row: RowId, done: &ExtractDone, now: Instant) {
        self.release(row);
        let note = done.failure_note();
        let phase = if note.is_some() {
            Phase::Failed
        } else {
            Phase::Done
        };
        let Some((found, took)) = self.end(row, phase, now) else {
            return;
        };
        found.done_files = done.files();
        found.kept = done.kept;
        found.skipped = done.skipped.len();
        found.reason.clone_from(&note);
        let archive = found.request.archive().to_owned();
        let name = found.name();
        let mut lines: Vec<(LogLevel, String)> = done
            .skipped
            .iter()
            .map(|line| (LogLevel::Info, line.clone()))
            .collect();
        lines.extend(
            done.failures
                .iter()
                .map(|failure| (LogLevel::Error, failure.log_line())),
        );
        match note {
            Some(note) => lines.push((LogLevel::Warning, format!("Failed {name}: {note}"))),
            None => {
                let files = files_text(usize::try_from(done.files()).unwrap_or(usize::MAX));
                let kept = if done.kept > 0 {
                    format!(
                        ", kept {}",
                        queue::group_thousands(usize::try_from(done.kept).unwrap_or(usize::MAX))
                    )
                } else {
                    String::new()
                };
                lines.push((
                    LogLevel::Info,
                    format!(
                        "Done extracting {archive} in {} ({files}{kept})",
                        queue::format_duration(took)
                    ),
                ));
            }
        }
        self.logs.extend(lines);
    }

    /// A paste job checked its names when it first started: a Retry keeps them.
    ///
    /// @param row the row.
    /// @param settled the items with their names.
    pub fn named(&mut self, row: RowId, settled: Vec<PasteEntry>) {
        if let Some(found) = self.row_mut(row)
            && let JobRequest::Paste { entries, named, .. } = &mut found.request
        {
            *entries = settled;
            *named = true;
        }
    }

    /// A paste job ended: Done, or Failed when files failed. Failed files and moved items whose
    /// source stayed get their Log lines; moved items whose source is gone leave the request, so
    /// a Retry sends only the rest.
    ///
    /// @param row the row.
    /// @param done what was copied.
    /// @param now the time.
    pub fn pasted(&mut self, row: RowId, done: &PasteDone, now: Instant) {
        self.release(row);
        let note = done.failure_note();
        let phase = if note.is_some() {
            Phase::Failed
        } else {
            Phase::Done
        };
        let Some((found, took)) = self.end(row, phase, now) else {
            return;
        };
        found.done_files = done.files;
        found.reason.clone_from(&note);
        // A Retry copies only what stayed: an item already moved has no source left.
        if let JobRequest::Paste { entries, .. } = &mut found.request {
            entries.retain(|entry| !done.removed.contains(&entry.source));
        }
        found.not_removed = done
            .not_removed
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        let name = found.name();
        // "Copied Holiday/ to E:\Backup"; only paste rows end here.
        let what = match &found.request {
            JobRequest::Paste { kind, what, to, .. } => {
                let verb = match kind {
                    PasteKind::Copy => "Copied",
                    PasteKind::Move => "Moved",
                };
                format!("{verb} {what} to {}", to.text())
            }
            other => other.archive().to_owned(),
        };
        let mut lines: Vec<(LogLevel, String)> = done
            .failures
            .iter()
            .map(|(path, reason)| (LogLevel::Error, format!("{path}: {reason}")))
            .collect();
        match note {
            Some(note) => lines.push((LogLevel::Warning, format!("Failed {name}: {note}"))),
            None => lines.push((
                LogLevel::Info,
                format!(
                    "{what} in {} ({}, {})",
                    queue::format_duration(took),
                    done.count_text(usize::try_from(done.files).unwrap_or(usize::MAX)),
                    queue::format_size(done.bytes)
                ),
            )),
        }
        lines.extend(
            done.not_removed
                .iter()
                .map(|(name, why)| (LogLevel::Warning, not_removed_line(name, why))),
        );
        self.logs.extend(lines);
    }

    /// A job failed as a whole: the row is Failed with the reason.
    ///
    /// @param row the row.
    /// @param reason the sentence.
    /// @param now the time.
    pub fn failed(&mut self, row: RowId, reason: &str, now: Instant) {
        self.release(row);
        let Some((found, _)) = self.end(row, Phase::Failed, now) else {
            return;
        };
        found.reason = Some(queue::without_full_stop(reason));
        let line = format!(
            "Failed {}: {}",
            found.log_name(),
            found.reason.as_deref().unwrap_or("")
        );
        self.logs.push((LogLevel::Warning, line));
    }

    /// A job stopped: after Cancel its side is free again (a delete row ends Cancelled with
    /// what it deleted); without Cancel (the window closes) its row goes.
    ///
    /// @param row the row.
    pub fn stopped(&mut self, row: RowId) {
        self.release(row);
        self.rows
            .retain(|candidate| candidate.id != row || !candidate.busy());
    }

    /// Cancel on a row that waits or runs: the row goes and the Log says so. A running job
    /// keeps its side until its task reports that it ended.
    ///
    /// @param row the row.
    /// @return the stop flag of its running try (already told to stop), or None when the row
    ///   is not an archive row that can be cancelled.
    pub fn cancel(&mut self, row: RowId) -> Option<Arc<JobProgress>> {
        let index = self
            .rows
            .iter()
            .position(|candidate| candidate.id == row && !candidate.finished())?;
        if self
            .rows
            .get(index)
            .is_some_and(|found| found.request.is_delete())
        {
            return self.cancel_delete(index);
        }
        let removed = self.rows.remove(index);
        removed.progress.stop();
        if removed.busy() {
            self.cancelled.push((removed.id, removed.side));
        }
        self.logs
            .push((LogLevel::Info, format!("Cancelled {}", removed.name())));
        Some(removed.progress)
    }

    /// The task of a job ended: a cancelled job frees its side, and a cancelled delete row
    /// keeps what its job deleted and writes its Log line.
    ///
    /// @param row the row.
    fn release(&mut self, row: RowId) {
        let was_cancelled = self
            .cancelled
            .iter()
            .any(|(cancelled, _)| *cancelled == row);
        self.cancelled.retain(|(cancelled, _)| *cancelled != row);
        if was_cancelled {
            self.delete_cancel_ended(row);
        }
    }

    /// Retry on a Failed row: it waits for its side again. A delete row is never retried.
    ///
    /// @param row the row.
    pub fn retry(&mut self, row: RowId) {
        if let Some(found) = self
            .row_mut(row)
            .filter(|found| found.phase == Phase::Failed && !found.request.is_delete())
        {
            found.phase = Phase::Waiting;
            found.reason = None;
            found.kept = 0;
            found.skipped = 0;
            found.not_removed.clear();
            found.last = None;
            found.checked = None;
            found.progress = Arc::new(JobProgress::default());
        }
    }

    /// Retry failed: every Failed row waits again.
    pub fn retry_failed(&mut self) {
        let failed: Vec<RowId> = self
            .rows
            .iter()
            .filter(|row| row.phase == Phase::Failed)
            .map(|row| row.id)
            .collect();
        for row in failed {
            self.retry(row);
        }
    }

    /// Clear finished: removes the Done rows, the Cancelled ones and the Failed delete rows
    /// (they have no Retry).
    pub fn clear_finished(&mut self) {
        self.rows.retain(|row| {
            !(matches!(row.phase, Phase::Done | Phase::Cancelled)
                || (row.phase == Phase::Failed && row.request.is_delete()))
        });
    }

    /// Tells every running job to stop (the window closes).
    pub fn stop_all(&self) {
        for row in self.rows.iter().filter(|row| row.busy()) {
            row.progress.stop();
        }
    }

    /// Takes a speed sample of every running row; call it a few times a second.
    ///
    /// @param now the time.
    pub fn sample(&mut self, now: Instant) {
        for row in &mut self.rows {
            if row.phase != Phase::Running {
                row.samples.clear();
                continue;
            }
            row.samples
                .push_back((now, row.progress.counts().bytes_done));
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
    pub fn views(&self, now: Instant) -> Vec<QueueRow> {
        self.rows.iter().map(|row| row.view(now)).collect()
    }
}

#[cfg(test)]
mod paste_tests;
#[cfg(test)]
mod tests;
