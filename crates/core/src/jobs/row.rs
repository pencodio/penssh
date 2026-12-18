//! One job row of the Queue tab (compress, extract, copy, move): its phase, counters, name,
//! note and how the tab shows it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::progress::EarlierTry;
use super::{JobRequest, ON_THE_SERVER};
use crate::archive::{JobProgress, ProgressCounts};
use crate::paste::{PasteKind, items_text, not_removed_note, renamed_note};
use crate::sftp::Side;
use crate::transfer::queue::{
    self, QueueRow, RowButton, RowIcon, RowId, RowState, files_text_grouped, group_thousands,
};

/// Where a row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    /// Waiting for its side to be free.
    Waiting,
    /// A compress walks its sources.
    Checking,
    Running,
    Done,
    Failed,
    /// A delete on the server stopped by Cancel (Milestone 16).
    Cancelled,
}

/// One job row (compress or extract; step 2 of Milestone 13 adds copy and move).
#[derive(Debug)]
pub struct JobRow {
    pub id: RowId,
    pub side: Side,
    pub request: JobRequest,
    pub(super) phase: Phase,
    /// The counters and stop flag of the try that runs (a new one for each try).
    pub(super) progress: Arc<JobProgress>,
    /// The files and bytes Checking found (a compress).
    pub(super) checked: Option<(u64, u64)>,
    /// The files of a Done row.
    pub(super) done_files: u64,
    /// Files an extract kept because they existed.
    pub(super) kept: u64,
    /// Members an extract skipped.
    pub(super) skipped: usize,
    /// The shown names of a move's items whose sources stayed.
    pub(super) not_removed: Vec<String>,
    /// Why a Failed row failed, without its full stop.
    pub(super) reason: Option<String>,
    /// When the try started.
    pub(super) started: Option<Instant>,
    /// (time, bytes done) over the last 3 s while Running, for the speed.
    pub(super) samples: VecDeque<(Instant, u64)>,
    /// The counters when the try ended (a Done or Failed row keeps its bar).
    pub(super) last: Option<ProgressCounts>,
    /// A job on the server whose try was cut (a lost connection) or a copy with failed items:
    /// what the next try clears first.
    pub(super) leftover: EarlierTry,
}

impl JobRow {
    /// Tells whether the row's job is Checking or Running.
    ///
    /// @return true while it holds its side.
    pub(super) fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Running)
    }

    /// Tells whether the row ended.
    ///
    /// @return true when Done, Failed or Cancelled.
    pub(super) fn finished(&self) -> bool {
        matches!(self.phase, Phase::Done | Phase::Failed | Phase::Cancelled)
    }

    /// The counters to show: the running try's, or the last ones of an ended try.
    ///
    /// @return the counts.
    pub(super) fn counts(&self) -> ProgressCounts {
        match self.last {
            Some(last) if !self.busy() => last,
            _ => self.progress.counts(),
        }
    }

    /// The number of files of the row, once known: the job's own count, else Checking's.
    ///
    /// @param counts the counters.
    /// @return the count, or None while it is not known (a tar extract).
    pub(super) fn files_total(&self, counts: &ProgressCounts) -> Option<u64> {
        counts
            .files_total
            .or_else(|| self.checked.map(|(files, _)| files))
    }

    /// The bytes of the row in all: the sources' total (a compress) or the archive's size (an
    /// extract).
    ///
    /// @param counts the counters.
    /// @return the bytes, 0 while unknown.
    pub(super) fn bytes_total(&self, counts: &ProgressCounts) -> u64 {
        let known = match &self.request {
            JobRequest::Compress { .. } | JobRequest::Paste { .. } => {
                self.checked.map_or(0, |(_, bytes)| bytes)
            }
            JobRequest::Extract { size, .. } => size.unwrap_or(0),
            JobRequest::Delete { .. } => 0,
        };
        counts.bytes_total.max(known)
    }

    /// The row counts top-level items, not files: a paste on the server (docs/spec.md,
    /// Milestone 13, "Server copy and move"), whose bar and name count items and which shows
    /// no speed.
    ///
    /// @return true for a copy or move on the server.
    pub(super) fn counts_items(&self) -> bool {
        self.side == Side::Remote && matches!(self.request, JobRequest::Paste { .. })
    }

    /// "1 file", "128 files", or "3 items" for a row that counts items.
    ///
    /// @param count the count.
    /// @return the text, thousands grouped.
    fn count_text(&self, count: u64) -> String {
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        if self.counts_items() {
            items_text(count)
        } else {
            files_text_grouped(count)
        }
    }

    /// The bar has no known end: an extract on the server while it runs.
    ///
    /// @return true when the bar is drawn hatched.
    pub(super) fn hatched(&self) -> bool {
        self.side == Side::Remote && self.request.is_extract() && self.phase == Phase::Running
    }

    /// The row's name: "Compress to Holiday.zip (37 of 128 files)", "Extract site.zip (86
    /// files)", "Extract backup.tar.gz (1 204 files)" while the total is not known, "Copy
    /// Holiday/ to E:\Backup (37 of 128 files)", "Move IMG_1.jpg to D:\Photos" (one file has no
    /// count).
    ///
    /// @return the name.
    pub fn name(&self) -> String {
        let counts = self.counts();
        let base = match &self.request {
            JobRequest::Compress { archive, .. } => format!("Compress to {archive}"),
            JobRequest::Extract { archive, .. } => format!("Extract {archive}"),
            JobRequest::Paste { kind, what, to, .. } => {
                format!("{} {what} to {}", kind.verb(), to.text())
            }
            JobRequest::Delete { .. } => return self.delete_name(),
        };
        let one_file = matches!(&self.request, JobRequest::Paste { entries, .. }
            if entries.len() == 1 && entries.iter().all(|entry| !entry.folder));
        if one_file {
            return base;
        }
        let files_done = usize::try_from(counts.files_done).unwrap_or(usize::MAX);
        let suffix = match self.phase {
            Phase::Running => match self.files_total(&counts) {
                Some(total) => format!(
                    " ({} of {})",
                    group_thousands(files_done),
                    self.count_text(total)
                ),
                None if files_done > 0 => format!(" ({})", files_text_grouped(files_done)),
                None => String::new(),
            },
            Phase::Done => format!(" ({})", self.count_text(self.done_files)),
            Phase::Waiting | Phase::Checking | Phase::Failed | Phase::Cancelled => String::new(),
        };
        format!("{base}{suffix}")
    }

    /// The row's name in its Log lines: a delete row's without its count ("Delete logs/ in
    /// /var/www"), any other row's [`JobRow::name`].
    ///
    /// @return the name.
    pub(super) fn log_name(&self) -> String {
        match &self.request {
            JobRequest::Delete { .. } => self.delete_base(),
            _ => self.name(),
        }
    }

    /// The note after the name: "on the server", "pasted as index (1).php", "kept 3 files that
    /// already existed", "skipped 2 entries", a Failed row's reason and "logs/ was not removed",
    /// joined with " · ".
    ///
    /// @return the note.
    pub(super) fn note(&self) -> String {
        if self.request.is_delete() {
            return self.delete_note();
        }
        let mut parts: Vec<String> = Vec::new();
        if self.side == Side::Remote {
            parts.push(ON_THE_SERVER.to_owned());
        }
        if let JobRequest::Paste { entries, .. } = &self.request {
            parts.extend(renamed_note(entries));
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
        parts.extend(not_removed_note(&self.not_removed));
        parts.join(" · ")
    }

    /// Bytes per second over the last 3 s while Running.
    ///
    /// @param now the time.
    /// @return the speed, 0 without enough samples.
    pub(super) fn speed(&self, now: Instant) -> u64 {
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
    pub(super) fn view(&self, now: Instant) -> QueueRow {
        if self.request.is_delete() {
            return self.delete_view();
        }
        let counts = self.counts();
        let state = match self.phase {
            Phase::Waiting => RowState::Waiting,
            Phase::Checking => RowState::Checking,
            Phase::Running => RowState::Running,
            Phase::Done => RowState::Done,
            Phase::Failed => RowState::Failed,
            Phase::Cancelled => RowState::Cancelled,
        };
        let hatched = self.hatched();
        let bytes_total = self.bytes_total(&counts);
        // A Done row shows a full bar.
        let bytes_done = if state == RowState::Done {
            bytes_total
        } else {
            counts.bytes_done.min(bytes_total)
        };
        let speed_bytes = if state == RowState::Running && !hatched && !self.counts_items() {
            self.speed(now)
        } else {
            0
        };
        let (icon, working) = match &self.request {
            JobRequest::Compress { .. } => (RowIcon::Archive, "Compressing…"),
            JobRequest::Extract { .. } => (RowIcon::Archive, "Extracting…"),
            JobRequest::Paste {
                kind: PasteKind::Copy,
                ..
            } => (RowIcon::Copy, "Copying…"),
            JobRequest::Paste {
                kind: PasteKind::Move,
                ..
            } => (RowIcon::Move, "Moving…"),
            JobRequest::Delete { .. } => (RowIcon::Delete, "Deleting…"),
        };
        let status = match state {
            RowState::Checking => "Checking…".to_owned(),
            RowState::Running if hatched || self.counts_items() => working.to_owned(),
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
            icon,
            name: self.name(),
            note: self.note(),
            state,
            status,
            progress: if hatched {
                0.0
            } else if self.counts_items() {
                let total = files_total.unwrap_or(0);
                queue::fraction(counts.files_done, total, state == RowState::Done)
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
            files_skipped: 0,
            files_failed: 0,
            files_progress: 0,
            files_found: 0,
            in_batch: false,
            waiting_for_connection: false,
            hatched,
        }
    }
}

/// The buttons of a job row: Cancel while it waits or runs, Retry when it failed, none when
/// done. Job rows have no Pause or Resume. A delete row never has Retry (`deleting.rs`).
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
