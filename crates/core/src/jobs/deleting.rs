//! Delete rows on the server (docs/spec.md, Milestone 16, "Queue rows" and "When a job ends"):
//! how a delete row ends (Done, Failed with its items, Cancelled with what was deleted), and
//! its name, note, bar and buttons in the Queue tab (screen 2.22). A delete row has Cancel while
//! it waits or runs and no button once it ended: it is never retried.

use std::sync::Arc;
use std::time::Instant;

use super::row::{JobRow, Phase};
use super::{JobList, JobRequest, ON_THE_SERVER};
use crate::archive::JobProgress;
use crate::delete::{DeleteDone, connection_lost, failure_line};
use crate::jobs::progress::DeleteWay;
use crate::paste::items_text;
use crate::ssh::LogLevel;
use crate::transfer::queue::{
    self, QueueRow, RowButton, RowIcon, RowId, RowState, group_thousands,
};

/// The most Error lines a failed delete writes, one per failed item.
const LOGGED_FAILURES: usize = 20;
/// The end of a cancelled delete row's note and Log line.
const STAYS_DELETED: &str = "what was deleted stays deleted";

impl JobList {
    /// A delete on the server ended: Done, or Failed when items failed or were refused (the
    /// note names the first; the Log gets one Error line per item). A row cancelled meanwhile
    /// stays Cancelled.
    ///
    /// @param row the row.
    /// @param done what was deleted and each item that failed.
    /// @param now the time.
    pub fn deleted(&mut self, row: RowId, done: &DeleteDone, now: Instant) {
        self.release(row);
        let items = self
            .rows
            .iter()
            .find(|candidate| candidate.id == row)
            .map_or(0, JobRow::delete_items);
        let note = failure_note(&done.failures, items);
        let phase = if note.is_some() {
            Phase::Failed
        } else {
            Phase::Done
        };
        let Some((found, took)) = self.end(row, phase, now) else {
            return;
        };
        found.done_files = done
            .deleted
            .unwrap_or_else(|| u64::try_from(items).unwrap_or(u64::MAX));
        found.reason.clone_from(&note);
        let name = found.log_name();
        let count = items_text(usize::try_from(found.done_files).unwrap_or(usize::MAX));
        let mut lines: Vec<(LogLevel, String)> = done
            .failures
            .iter()
            .take(LOGGED_FAILURES)
            .map(|(path, reason)| (LogLevel::Error, failure_line(path, reason)))
            .collect();
        if done.failures.len() > LOGGED_FAILURES {
            lines.push((
                LogLevel::Error,
                format!(
                    "… and {} more errors",
                    group_thousands(done.failures.len() - LOGGED_FAILURES)
                ),
            ));
        }
        lines.push(match note {
            Some(note) => (LogLevel::Warning, format!("Failed {name}: {note}")),
            None => (
                LogLevel::Info,
                format!(
                    "Done deleting {} in {} ({count})",
                    name.strip_prefix("Delete ").unwrap_or(&name),
                    queue::format_duration(took)
                ),
            ),
        });
        self.logs.extend(lines);
    }

    /// Cancel on a delete row: it stays, as Cancelled. A running job is told to stop and
    /// keeps its side until its task ended; the row then takes the job's last counts and the
    /// Log line (`delete_cancel_ended`).
    ///
    /// @param index the row's place in the list (a row that has not ended).
    /// @return the stop flag of its try (already told to stop).
    pub(super) fn cancel_delete(&mut self, index: usize) -> Option<Arc<JobProgress>> {
        let found = self.rows.get_mut(index)?;
        found.progress.stop();
        let busy = found.busy();
        found.last = Some(found.progress.counts());
        found.phase = Phase::Cancelled;
        found.samples.clear();
        let (id, side, progress) = (found.id, found.side, found.progress.clone());
        if busy {
            self.cancelled.push((id, side));
        } else {
            self.delete_cancel_ended(id);
        }
        Some(progress)
    }

    /// The job of a cancelled delete row ended (or it never started): the row keeps the
    /// job's last counts and the Log says how far it got.
    ///
    /// @param row the row.
    pub(super) fn delete_cancel_ended(&mut self, row: RowId) {
        let Some(found) = self
            .rows
            .iter_mut()
            .find(|candidate| candidate.id == row && candidate.phase == Phase::Cancelled)
        else {
            return;
        };
        found.last = Some(found.progress.counts());
        let line = match found.delete_count() {
            Some(count) => format!(
                "Cancelled {} after {}. What was deleted stays deleted.",
                found.log_name(),
                items_text(usize::try_from(count).unwrap_or(usize::MAX))
            ),
            None => format!(
                "Cancelled {}. What was deleted stays deleted.",
                found.log_name()
            ),
        };
        self.logs.push((LogLevel::Info, line));
    }
}

/// A delete row's failure note: one item: its reason; several: "2 of 3 items failed: <first
/// reason>".
///
/// @param failures each failed item with its reason.
/// @param items the row's items.
/// @return the note without its full stop, or None when nothing failed.
fn failure_note(failures: &[(String, String)], items: usize) -> Option<String> {
    let (_, first) = failures.first()?;
    let first = queue::without_full_stop(first);
    Some(if items <= 1 {
        first
    } else {
        format!(
            "{} of {} failed: {first}",
            group_thousands(failures.len()),
            items_text(items)
        )
    })
}

impl JobRow {
    /// The number of items a delete row was asked to delete.
    ///
    /// @return the count; 0 for other rows.
    pub(super) fn delete_items(&self) -> usize {
        match &self.request {
            JobRequest::Delete { names, .. } => names.len(),
            _ => 0,
        }
    }

    /// "Delete logs/ in /var/www/shop".
    ///
    /// @return the name without counts.
    pub(super) fn delete_base(&self) -> String {
        match &self.request {
            JobRequest::Delete { folder, what, .. } => {
                format!("Delete {what} in {}", folder.text())
            }
            _ => String::new(),
        }
    }

    /// The phase a delete row shows: Checking until it starts deleting, then Running.
    ///
    /// @return the phase.
    fn delete_phase(&self) -> Phase {
        if self.phase == Phase::Checking && self.progress.delete_way().is_some() {
            Phase::Running
        } else {
            self.phase
        }
    }

    /// The entries a delete deleted so far, when they are counted (over SFTP, or `rm -v`).
    ///
    /// @return the count, or None.
    pub(super) fn delete_count(&self) -> Option<u64> {
        match self.progress.delete_way()? {
            DeleteWay::Rm { counted: false } => None,
            DeleteWay::Rm { counted: true } | DeleteWay::Sftp => Some(self.counts().files_done),
        }
    }

    /// The reason of a delete row whose connection broke.
    ///
    /// @return the sentence, or None for other rows.
    pub(super) fn delete_connection_lost(&self) -> Option<String> {
        if !self.request.is_delete() {
            return None;
        }
        let rm = matches!(self.progress.delete_way(), Some(DeleteWay::Rm { .. }));
        Some(connection_lost(self.delete_count(), rm))
    }

    /// The delete row's name: "Delete logs/ in /var/www/shop (4,210 of 10,312 items)" with a
    /// total and a count, "(1,980 items deleted)" with a count only, "(1 of 3 items)" without
    /// a count for several items, "(10,312 items)" when Done; Failed and Cancelled rows keep
    /// the count they had.
    ///
    /// @return the name.
    pub(super) fn delete_name(&self) -> String {
        let base = self.delete_base();
        let suffix = match self.delete_phase() {
            Phase::Waiting | Phase::Checking => String::new(),
            Phase::Done => format!(
                " ({})",
                items_text(usize::try_from(self.done_files).unwrap_or(usize::MAX))
            ),
            Phase::Running | Phase::Failed | Phase::Cancelled => self.delete_progress_text(),
        };
        format!("{base}{suffix}")
    }

    /// The count part of a delete row's name while it runs (and after it failed or stopped).
    ///
    /// @return " (4,210 of 10,312 items)" and the like, or empty.
    fn delete_progress_text(&self) -> String {
        if self.progress.delete_way().is_none() {
            return String::new();
        }
        let total = self.counts().files_total;
        let as_usize = |count: u64| usize::try_from(count).unwrap_or(usize::MAX);
        match (self.delete_count(), total) {
            (Some(count), Some(total)) => format!(
                " ({} of {})",
                group_thousands(as_usize(count)),
                items_text(as_usize(total))
            ),
            (Some(count), None) => format!(" ({} deleted)", items_text(as_usize(count))),
            (None, _) if self.delete_items() > 1 => format!(
                " ({} of {})",
                group_thousands(as_usize(self.progress.items_done())),
                items_text(self.delete_items())
            ),
            (None, _) => String::new(),
        }
    }

    /// The delete row's note: "on the server", " · over SFTP", the failure reason, or "stopped
    /// after 3,870 items; what was deleted stays deleted".
    ///
    /// @return the note.
    pub(super) fn delete_note(&self) -> String {
        let mut parts = vec![ON_THE_SERVER.to_owned()];
        if self.progress.delete_way() == Some(DeleteWay::Sftp) {
            parts.push("over SFTP".to_owned());
        }
        if self.phase == Phase::Cancelled {
            parts.push(match self.delete_count() {
                Some(count) => format!(
                    "stopped after {}; {STAYS_DELETED}",
                    items_text(usize::try_from(count).unwrap_or(usize::MAX))
                ),
                None => format!("stopped; {STAYS_DELETED}"),
            });
        }
        if let Some(reason) = &self.reason {
            parts.push(reason.clone());
        }
        parts.join(" · ")
    }

    /// The delete row as the Queue tab shows it: the trash icon, no size or speed, a bar of
    /// the count against the total (hatched while it runs without one), Cancel while it waits
    /// or runs and no button once it ended.
    ///
    /// @return the row.
    pub(super) fn delete_view(&self) -> QueueRow {
        let phase = self.delete_phase();
        let state = match phase {
            Phase::Waiting => RowState::Waiting,
            Phase::Checking => RowState::Checking,
            Phase::Running => RowState::Running,
            Phase::Done => RowState::Done,
            Phase::Failed => RowState::Failed,
            Phase::Cancelled => RowState::Cancelled,
        };
        let status = match state {
            RowState::Checking => "Checking…",
            RowState::Running => "Deleting…",
            RowState::Done => "Done",
            RowState::Failed => "Failed",
            RowState::Cancelled => "Cancelled",
            _ => "Waiting",
        };
        let count = self.delete_count();
        let total = self.counts().files_total;
        let measured = count.is_some() && total.is_some();
        let progress = match (count, total) {
            _ if state == RowState::Done => 1.0,
            (Some(count), Some(total)) => queue::fraction(count, total, false),
            _ => 0.0,
        };
        let as_usize = |value: u64| usize::try_from(value).unwrap_or(usize::MAX);
        QueueRow {
            id: self.id,
            icon: RowIcon::Delete,
            name: self.delete_name(),
            note: self.delete_note(),
            state,
            status: status.to_owned(),
            progress,
            size: String::new(),
            speed: String::new(),
            buttons: match state {
                RowState::Checking | RowState::Waiting | RowState::Running => {
                    vec![RowButton::Cancel]
                }
                _ => Vec::new(),
            },
            bytes_done: 0,
            bytes_total: 0,
            speed_bytes: 0,
            files_done: as_usize(count.unwrap_or(0)),
            files_total: as_usize(total.unwrap_or(0)),
            files_known: total.is_some(),
            files_skipped: 0,
            files_failed: 0,
            files_progress: 0,
            files_found: 0,
            in_batch: false,
            waiting_for_connection: false,
            hatched: state == RowState::Running && !measured,
        }
    }
}

#[cfg(test)]
mod tests;
