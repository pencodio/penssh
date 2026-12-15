//! The job list of one SFTP window (compress and extract; copy and move join it in Milestone
//! 13): its queue rows (docs/spec.md, Milestone 12, "Queue rows" and "When a job ends"): what
//! each row asked for, its state, its counters, its
//! Log lines, and how the Queue tab shows it (screen 2.19).
//!
//! Like the transfer queue, this is plain state without I/O: the window's task
//! (`sftp/transfers/jobs.rs`) starts what [`JobList::start`] hands out and tells the
//! list how each job ended. At most one local and one remote job run at a time; the others wait.
//! Archive rows are never paused, journaled or resumed after a restart.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::remote::CONNECTION_LOST;
use super::{CompressDone, ExtractDone, JobProgress, ProgressCounts};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::{
    self, QueueRow, RowButton, RowIcon, RowId, RowState, SPEED_WINDOW, files_text,
    files_text_grouped, group_thousands,
};

/// The note part of a row that runs on the server.
pub const ON_THE_SERVER: &str = "on the server";

/// What one archive row does.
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
}

impl JobRequest {
    /// The archive's file name.
    ///
    /// @return the name.
    pub fn archive(&self) -> &str {
        match self {
            JobRequest::Compress { archive, .. } | JobRequest::Extract { archive, .. } => archive,
        }
    }

    /// Tells whether this is an extract.
    ///
    /// @return true for an extract.
    pub fn is_extract(&self) -> bool {
        matches!(self, JobRequest::Extract { .. })
    }
}

/// Where a row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting for its side to be free.
    Waiting,
    /// A compress walks its sources.
    Checking,
    Running,
    Done,
    Failed,
}

/// One job row (compress or extract; step 2 of Milestone 13 adds copy and move).
#[derive(Debug)]
pub struct JobRow {
    pub id: RowId,
    pub side: Side,
    pub request: JobRequest,
    phase: Phase,
    /// The counters and stop flag of the try that runs (a new one for each try).
    progress: Arc<JobProgress>,
    /// The files and bytes Checking found (a compress).
    checked: Option<(u64, u64)>,
    /// The files of a Done row.
    done_files: u64,
    /// Files an extract kept because they existed.
    kept: u64,
    /// Members an extract skipped.
    skipped: usize,
    /// Why a Failed row failed, without its full stop.
    reason: Option<String>,
    /// When the try started.
    started: Option<Instant>,
    /// (time, bytes done) over the last 3 s while Running, for the speed.
    samples: VecDeque<(Instant, u64)>,
    /// The counters when the try ended (a Done or Failed row keeps its bar).
    last: Option<ProgressCounts>,
    /// A job on the server whose try was cut (a lost connection): its part file or the file
    /// the tool named last, which the next try deletes first.
    leftover: Option<String>,
}

impl JobRow {
    /// Tells whether the row's job is Checking or Running.
    ///
    /// @return true while it holds its side.
    fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Running)
    }

    /// Tells whether the row ended.
    ///
    /// @return true when Done or Failed.
    fn finished(&self) -> bool {
        matches!(self.phase, Phase::Done | Phase::Failed)
    }

    /// The counters to show: the running try's, or the last ones of an ended try.
    ///
    /// @return the counts.
    fn counts(&self) -> ProgressCounts {
        match self.last {
            Some(last) if !self.busy() => last,
            _ => self.progress.counts(),
        }
    }

    /// The number of files of the row, once known: the job's own count, else Checking's.
    ///
    /// @param counts the counters.
    /// @return the count, or None while it is not known (a tar extract).
    fn files_total(&self, counts: &ProgressCounts) -> Option<u64> {
        counts
            .files_total
            .or_else(|| self.checked.map(|(files, _)| files))
    }

    /// The bytes of the row in all: the sources' total (a compress) or the archive's size (an
    /// extract).
    ///
    /// @param counts the counters.
    /// @return the bytes, 0 while unknown.
    fn bytes_total(&self, counts: &ProgressCounts) -> u64 {
        let known = match &self.request {
            JobRequest::Compress { .. } => self.checked.map_or(0, |(_, bytes)| bytes),
            JobRequest::Extract { size, .. } => size.unwrap_or(0),
        };
        counts.bytes_total.max(known)
    }

    /// The bar has no known end: an extract on the server while it runs.
    ///
    /// @return true when the bar is drawn hatched.
    fn hatched(&self) -> bool {
        self.side == Side::Remote && self.request.is_extract() && self.phase == Phase::Running
    }

    /// The row's name: "Compress to Holiday.zip (37 of 128 files)", "Extract site.zip (86
    /// files)", "Extract backup.tar.gz (1 204 files)" while the total is not known.
    ///
    /// @return the name.
    pub fn name(&self) -> String {
        let counts = self.counts();
        let base = match &self.request {
            JobRequest::Compress { archive, .. } => format!("Compress to {archive}"),
            JobRequest::Extract { archive, .. } => format!("Extract {archive}"),
        };
        let files_done = usize::try_from(counts.files_done).unwrap_or(usize::MAX);
        let suffix = match self.phase {
            Phase::Running => match self.files_total(&counts) {
                Some(total) => format!(
                    " ({} of {})",
                    group_thousands(files_done),
                    files_text_grouped(usize::try_from(total).unwrap_or(usize::MAX))
                ),
                None if files_done > 0 => format!(" ({})", files_text_grouped(files_done)),
                None => String::new(),
            },
            Phase::Done => format!(
                " ({})",
                files_text_grouped(usize::try_from(self.done_files).unwrap_or(usize::MAX))
            ),
            Phase::Waiting | Phase::Checking | Phase::Failed => String::new(),
        };
        format!("{base}{suffix}")
    }

    /// The note after the name: "on the server", "kept 3 files that already existed", "skipped
    /// 2 entries" and a Failed row's reason, joined with " · ".
    ///
    /// @return the note.
    fn note(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.side == Side::Remote {
            parts.push(ON_THE_SERVER.to_owned());
        }
        if self.kept > 0 {
            parts.push(if self.kept == 1 {
                "kept 1 file that already existed".to_owned()
            } else {
                format!(
                    "kept {} files that already existed",
                    group_thousands(usize::try_from(self.kept).unwrap_or(usize::MAX))
                )
            });
        }
        if self.skipped > 0 {
            parts.push(if self.skipped == 1 {
                "skipped 1 entry".to_owned()
            } else {
                format!("skipped {} entries", group_thousands(self.skipped))
            });
        }
        if let Some(reason) = &self.reason {
            parts.push(reason.clone());
        }
        parts.join(" · ")
    }

    /// Bytes per second over the last 3 s while Running.
    ///
    /// @param now the time.
    /// @return the speed, 0 without enough samples.
    fn speed(&self, now: Instant) -> u64 {
        let Some(&(since, done_then)) = self.samples.front() else {
            return 0;
        };
        let span = now.saturating_duration_since(since);
        if span < Duration::from_millis(200) {
            return 0;
        }
        let moved = self.progress.counts().bytes_done.saturating_sub(done_then);
        let millis = u64::try_from(span.as_millis()).unwrap_or(u64::MAX).max(1);
        moved.saturating_mul(1000) / millis
    }

    /// The row as the Queue tab shows it.
    ///
    /// @param now the time.
    /// @return the row.
    fn view(&self, now: Instant) -> QueueRow {
        let counts = self.counts();
        let state = match self.phase {
            Phase::Waiting => RowState::Waiting,
            Phase::Checking => RowState::Checking,
            Phase::Running => RowState::Running,
            Phase::Done => RowState::Done,
            Phase::Failed => RowState::Failed,
        };
        let hatched = self.hatched();
        let bytes_total = self.bytes_total(&counts);
        // A Done row shows a full bar.
        let bytes_done = if state == RowState::Done {
            bytes_total
        } else {
            counts.bytes_done.min(bytes_total)
        };
        let speed_bytes = if state == RowState::Running && !hatched {
            self.speed(now)
        } else {
            0
        };
        let working = if self.request.is_extract() {
            "Extracting…"
        } else {
            "Compressing…"
        };
        let status = match state {
            RowState::Checking => "Checking…".to_owned(),
            RowState::Running if hatched => working.to_owned(),
            RowState::Running => {
                match queue::seconds_left(bytes_total.saturating_sub(bytes_done), speed_bytes) {
                    Some(seconds) => queue::format_time_left(seconds),
                    None => working.to_owned(),
                }
            }
            RowState::Done => "Done".to_owned(),
            RowState::Failed => "Failed".to_owned(),
            _ => "Waiting".to_owned(),
        };
        let files_total = self.files_total(&counts);
        QueueRow {
            id: self.id,
            icon: RowIcon::Archive,
            name: self.name(),
            note: self.note(),
            state,
            status,
            progress: if hatched {
                0.0
            } else {
                queue::fraction(bytes_done, bytes_total, state == RowState::Done)
            },
            size: if bytes_total > 0 || state == RowState::Done {
                queue::format_size(bytes_total)
            } else {
                String::new()
            },
            speed: if speed_bytes > 0 {
                queue::format_speed(speed_bytes)
            } else {
                String::new()
            },
            buttons: job_buttons_for(state),
            bytes_done,
            bytes_total,
            speed_bytes,
            files_done: usize::try_from(counts.files_done).unwrap_or(usize::MAX),
            files_total: files_total.map_or(0, |total| usize::try_from(total).unwrap_or(0)),
            files_known: files_total.is_some(),
            waiting_for_connection: false,
            hatched,
        }
    }
}

/// The buttons of an archive row: Cancel while it waits or runs, Retry when it failed, none
/// when done. Archive rows have no Pause or Resume.
///
/// @param state the state.
/// @return the buttons in order.
pub fn job_buttons_for(state: RowState) -> Vec<RowButton> {
    match state {
        RowState::Checking | RowState::Waiting | RowState::Running => vec![RowButton::Cancel],
        RowState::Failed => vec![RowButton::Retry],
        _ => Vec::new(),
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
    /// A file on the server an earlier try left cut, to delete before this try runs.
    pub cleanup: Option<String>,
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
            reason: None,
            started: None,
            samples: VecDeque::new(),
            last: None,
            leftover: None,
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
            row.started = Some(now);
            row.samples.clear();
            started.push(JobStart {
                row: row.id,
                side,
                request: row.request.clone(),
                progress: row.progress.clone(),
                cleanup: row.leftover.take(),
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
            self.failed(*row, CONNECTION_LOST, now);
        }
        ended.extend(
            self.cancelled
                .iter()
                .filter(|(_, side)| *side == Side::Remote)
                .map(|(row, _)| *row),
        );
        self.cancelled.retain(|(_, side)| *side != Side::Remote);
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
        found.leftover = found.progress.leftover();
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
                    format!(", kept {}", done.kept)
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
            found.name(),
            found.reason.as_deref().unwrap_or("")
        );
        self.logs.push((LogLevel::Warning, line));
    }

    /// A job stopped: after Cancel its side is free again; without Cancel (the window
    /// closes) its row goes.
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
        let removed = self.rows.remove(index);
        removed.progress.stop();
        if removed.busy() {
            self.cancelled.push((removed.id, removed.side));
        }
        self.logs
            .push((LogLevel::Info, format!("Cancelled {}", removed.name())));
        Some(removed.progress)
    }

    /// The task of a job ended: a cancelled job frees its side.
    ///
    /// @param row the row.
    fn release(&mut self, row: RowId) {
        self.cancelled.retain(|(cancelled, _)| *cancelled != row);
    }

    /// Retry on a Failed row: it waits for its side again.
    ///
    /// @param row the row.
    pub fn retry(&mut self, row: RowId) {
        if let Some(found) = self
            .row_mut(row)
            .filter(|found| found.phase == Phase::Failed)
        {
            found.phase = Phase::Waiting;
            found.reason = None;
            found.kept = 0;
            found.skipped = 0;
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

    /// Clear finished: removes the Done rows.
    pub fn clear_finished(&mut self) {
        self.rows.retain(|row| row.phase != Phase::Done);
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
mod tests;
