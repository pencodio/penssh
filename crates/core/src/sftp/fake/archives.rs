//! The fake window's compress, extract and delete jobs (docs/spec.md, Milestone 12 and
//! Milestone 16, "Core API for the UI"): a command adds a Running row at once, and the next
//! command of any kind (except Cancel on that row) ends it Done, so previews and UI tests see
//! both states. A compress then adds the archive to the fixture folder and selects it; an
//! extract into a new folder of the pane's folder makes that folder; a remote Delete of a folder
//! (or of more than 100 items) removes the names from the fixture listing. Cancel on a running
//! delete row leaves it Cancelled. Nothing is read or written on the disk.

use super::queue::set_rows;
use super::{Fake, Source};
use crate::delete;
use crate::entry::{Entry, EntryKind};
use crate::jobs::{ON_THE_SERVER, job_buttons_for};
use crate::sftp::transfers::{extract_destination, selection_text};
use crate::sftp::{Folder, ListKind, SftpCommand, SftpSnapshot, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::{self, QueueRow, RowIcon, RowId, RowState};

/// A fake archive row that runs until the next command.
#[derive(Debug, Clone)]
pub(super) struct FakeJob {
    side: Side,
    /// The pane's folder (where a compress puts its archive).
    folder: Folder,
    archive: String,
    /// Some(destination) for an extract.
    into: Option<Folder>,
    /// The files a compress packs (the selected names; the fixture folders are not walked).
    files: usize,
    bytes: u64,
    /// A delete: the names it deletes in `folder`, and the selection's text (`archive` is
    /// unused).
    delete: Option<(Vec<String>, String)>,
}

impl Fake {
    /// Compress or Extract: a Running row per job, with the Log line of a real window.
    ///
    /// @param snapshot the window's snapshot.
    /// @param command `Compress` or `Extract`; others are ignored.
    pub(super) fn start_archives(&mut self, snapshot: &mut SftpSnapshot, command: SftpCommand) {
        if self.source != Source::Fixtures {
            return;
        }
        let mut jobs: Vec<FakeJob> = Vec::new();
        match command {
            SftpCommand::Compress {
                side,
                folder,
                names,
                archive,
            } => {
                let entries = self.listed(side, &folder);
                let picked: Vec<(String, bool)> = names
                    .iter()
                    .map(|name| {
                        let folder_entry = entries
                            .iter()
                            .any(|entry| entry.name == *name && entry.opens_as_folder());
                        (name.clone(), folder_entry)
                    })
                    .collect();
                let bytes = entries
                    .iter()
                    .filter(|entry| names.contains(&entry.name))
                    .map(|entry| entry.size)
                    .sum();
                snapshot.add_log(
                    LogLevel::Info,
                    &format!(
                        "Compress {} in {} to {archive}",
                        selection_text(&picked),
                        folder.text()
                    ),
                );
                jobs.push(FakeJob {
                    side,
                    folder,
                    archive,
                    into: None,
                    files: names.len(),
                    bytes,
                    delete: None,
                });
            }
            SftpCommand::Extract {
                side,
                folder,
                names,
                into,
            } => {
                let entries = self.listed(side, &folder);
                let several = names.len() > 1;
                for archive in names {
                    let destination =
                        extract_destination(&folder, &archive, into.as_ref(), several);
                    snapshot.add_log(
                        LogLevel::Info,
                        &format!("Extract {archive} to {}", destination.text()),
                    );
                    let bytes = entries
                        .iter()
                        .find(|entry| entry.name == archive)
                        .map_or(0, |entry| entry.size);
                    jobs.push(FakeJob {
                        side,
                        folder: folder.clone(),
                        archive,
                        into: Some(destination),
                        files: 0,
                        bytes,
                        delete: None,
                    });
                }
            }
            _ => return,
        }
        self.add_jobs(snapshot, jobs);
    }

    /// Adds Running rows for fake jobs.
    ///
    /// @param snapshot the window's snapshot.
    /// @param jobs the jobs.
    fn add_jobs(&mut self, snapshot: &mut SftpSnapshot, jobs: Vec<FakeJob>) {
        let mut rows = (*snapshot.queue).clone();
        let first = rows.iter().map(|row| row.id).max().unwrap_or(0) + 1;
        for (id, job) in (first..).zip(jobs) {
            rows.push(fake_row(id, &job, RowState::Running));
            self.archives.insert(id, job);
        }
        set_rows(snapshot, rows);
    }

    /// A Delete in the remote pane of the fixtures that a real window runs as a job row (a
    /// folder, or more than 100 items): a Running delete row, with the Log line of a real
    /// window.
    ///
    /// @param snapshot the window's snapshot.
    /// @param side the pane.
    /// @param folder the pane's folder.
    /// @param names the selected names.
    /// @return true when a row was added (else the delete happens at once, as before).
    pub(super) fn start_delete(
        &mut self,
        snapshot: &mut SftpSnapshot,
        side: Side,
        folder: &Folder,
        names: &[String],
    ) -> bool {
        if self.source != Source::Fixtures || side != Side::Remote {
            return false;
        }
        let entries = self.listed(side, folder);
        let picked: Vec<&Entry> = entries
            .iter()
            .filter(|entry| names.contains(&entry.name))
            .collect();
        if !delete::needs_job(picked.iter().copied()) {
            return false;
        }
        let paths: Vec<String> = names.iter().map(|name| folder.path_of(name)).collect();
        snapshot.add_log(LogLevel::Info, &format!("Delete: {}", paths.join(", ")));
        let what: Vec<(String, bool)> = names
            .iter()
            .map(|name| {
                let is_folder = picked
                    .iter()
                    .any(|entry| entry.name == *name && entry.kind == EntryKind::Folder);
                (name.clone(), is_folder)
            })
            .collect();
        let job = FakeJob {
            side,
            folder: folder.clone(),
            archive: String::new(),
            into: None,
            files: names.len(),
            bytes: 0,
            delete: Some((names.to_vec(), selection_text(&what))),
        };
        self.add_jobs(snapshot, vec![job]);
        true
    }

    /// Cancel on a running fake delete row: it stays, Cancelled, and nothing more is deleted.
    ///
    /// @param snapshot the window's snapshot.
    /// @param rows the rows to change.
    /// @param row the row.
    /// @return true when the row was a running delete row.
    pub(super) fn cancel_delete(
        &mut self,
        snapshot: &mut SftpSnapshot,
        rows: &mut [QueueRow],
        row: RowId,
    ) -> bool {
        let running = self
            .archives
            .get(&row)
            .is_some_and(|job| job.delete.is_some());
        let Some(found) = rows.iter_mut().find(|candidate| candidate.id == row) else {
            return false;
        };
        if !running {
            return false;
        }
        let Some(job) = self.archives.remove(&row) else {
            return false;
        };
        *found = fake_row(row, &job, RowState::Cancelled);
        snapshot.add_log(
            LogLevel::Info,
            &format!(
                "Cancelled {}. What was deleted stays deleted.",
                delete_base(&job)
            ),
        );
        true
    }

    /// Ends the running fake archive rows before a command is handled: each goes Done, logs
    /// as a real window does and lists its pane again when it shows the job's folder. Cancel
    /// on a running row leaves that row to the Cancel.
    ///
    /// @param snapshot the window's snapshot.
    /// @param command the command about to be handled.
    pub(super) fn finish_archives(&mut self, snapshot: &mut SftpSnapshot, command: &SftpCommand) {
        if self.archives.is_empty() {
            return;
        }
        let cancelled = match command {
            SftpCommand::CancelRow { row } => Some(*row),
            _ => None,
        };
        let ending: Vec<RowId> = self
            .archives
            .keys()
            .copied()
            .filter(|row| Some(*row) != cancelled)
            .collect();
        let mut rows = (*snapshot.queue).clone();
        for id in ending {
            let Some(job) = self.archives.remove(&id) else {
                continue;
            };
            // A row cleared or cancelled meanwhile has nothing left to end.
            let Some(row) = rows
                .iter_mut()
                .find(|row| row.id == id && row.state == RowState::Running)
            else {
                continue;
            };
            *row = fake_row(id, &job, RowState::Done);
            self.end_job(snapshot, &job);
        }
        set_rows(snapshot, rows);
    }

    /// What a fake job leaves: the archive (compress) or the destination folder (extract),
    /// the Log line and a new listing of the pane when it shows the folder.
    ///
    /// @param snapshot the window's snapshot.
    /// @param job the job.
    fn end_job(&mut self, snapshot: &mut SftpSnapshot, job: &FakeJob) {
        let side = job.side;
        let shown = snapshot
            .pane(side)
            .listing
            .as_ref()
            .map(|listing| listing.folder.clone());
        if let Some((names, _)) = &job.delete {
            let _ = self.change(side, &job.folder, |entries| {
                entries.retain(|entry| !names.contains(&entry.name));
                Ok(())
            });
            snapshot.add_log(
                LogLevel::Info,
                &format!(
                    "Done deleting {} in 1 s ({})",
                    delete_target(job),
                    crate::paste::items_text(job.files)
                ),
            );
            if shown.as_ref() == Some(&job.folder) {
                self.list(snapshot, side, &job.folder, ListKind::Refresh, None);
            }
            return;
        }
        let select = match &job.into {
            None => {
                let now = crate::time::now_unix();
                let archive = job.archive.clone();
                let bytes = job.bytes;
                let _ = self.change(side, &job.folder, |entries| {
                    if !entries.iter().any(|entry| entry.name == archive) {
                        entries.push(Entry::new(&archive, EntryKind::File, bytes, Some(now)));
                    }
                    Ok(())
                });
                snapshot.add_log(
                    LogLevel::Info,
                    &format!(
                        "Done {} in 1 s ({}, {})",
                        job.archive,
                        queue::files_text(job.files),
                        queue::format_size(job.bytes)
                    ),
                );
                Some(job.archive.clone())
            }
            Some(into) => {
                let mut parent = into.clone();
                if let Some(name) = parent.parts.pop()
                    && parent == job.folder
                {
                    let now = crate::time::now_unix();
                    let _ = self.change(side, &job.folder, |entries| {
                        if !entries.iter().any(|entry| entry.name == name) {
                            entries.push(Entry::new(&name, EntryKind::Folder, 0, Some(now)));
                        }
                        Ok(())
                    });
                }
                snapshot.add_log(
                    LogLevel::Info,
                    &format!("Done extracting {} in 1 s (0 files)", job.archive),
                );
                None
            }
        };
        if shown.as_ref() == Some(&job.folder) {
            self.list(snapshot, side, &job.folder, ListKind::Refresh, select);
        }
    }

    /// The fixture entries of a pane's folder.
    ///
    /// @param side the pane.
    /// @param folder the folder.
    /// @return its entries, empty when it does not exist.
    pub(super) fn listed(&self, side: Side, folder: &Folder) -> Vec<Entry> {
        self.read(side, folder)
            .map(|(_, entries)| entries)
            .unwrap_or_default()
    }
}

/// "logs/ in /var/www/shop".
///
/// @param job a fake delete job.
/// @return what it deletes, and where.
fn delete_target(job: &FakeJob) -> String {
    let what = job.delete.as_ref().map_or("", |(_, what)| what.as_str());
    format!("{what} in {}", job.folder.text())
}

/// "Delete logs/ in /var/www/shop".
///
/// @param job a fake delete job.
/// @return the row's name without counts.
fn delete_base(job: &FakeJob) -> String {
    format!("Delete {}", delete_target(job))
}

/// A fake delete row: Running over the server's rm without counts (a hatched bar), Done with
/// its items, or Cancelled.
///
/// @param id the row id.
/// @param job the delete job.
/// @param state `Running`, `Done` or `Cancelled`.
/// @return the row.
fn fake_delete_row(id: RowId, job: &FakeJob, state: RowState) -> QueueRow {
    let done = state == RowState::Done;
    let (name, status, note) = match state {
        RowState::Done => (
            format!(
                "{} ({})",
                delete_base(job),
                crate::paste::items_text(job.files)
            ),
            "Done",
            ON_THE_SERVER.to_owned(),
        ),
        RowState::Cancelled => (
            delete_base(job),
            "Cancelled",
            format!("{ON_THE_SERVER} · stopped; what was deleted stays deleted"),
        ),
        _ => (delete_base(job), "Deleting…", ON_THE_SERVER.to_owned()),
    };
    let buttons = if state == RowState::Running {
        job_buttons_for(state)
    } else {
        Vec::new()
    };
    QueueRow {
        id,
        icon: RowIcon::Delete,
        name,
        note,
        state,
        status: status.to_owned(),
        progress: if done { 1.0 } else { 0.0 },
        size: String::new(),
        speed: String::new(),
        buttons,
        bytes_done: 0,
        bytes_total: 0,
        speed_bytes: 0,
        files_done: 0,
        files_total: 0,
        files_known: false,
        files_skipped: 0,
        files_failed: 0,
        files_progress: 0,
        files_found: 0,
        in_batch: false,
        waiting_for_connection: false,
        hatched: state == RowState::Running,
    }
}

/// A fake job row in a state: Running (no counts yet) or Done; a delete also Cancelled.
///
/// @param id the row id.
/// @param job the job.
/// @param state `Running` or `Done`.
/// @return the row.
fn fake_row(id: RowId, job: &FakeJob, state: RowState) -> QueueRow {
    if job.delete.is_some() {
        return fake_delete_row(id, job, state);
    }
    let done = state == RowState::Done;
    let extract = job.into.is_some();
    let base = if extract {
        format!("Extract {}", job.archive)
    } else {
        format!("Compress to {}", job.archive)
    };
    let name = if done && !extract {
        format!("{base} ({})", queue::files_text_grouped(job.files))
    } else {
        base
    };
    let hatched = !done && extract && job.side == Side::Remote;
    let status = match (done, extract) {
        (true, _) => "Done",
        (false, true) => "Extracting…",
        (false, false) => "Compressing…",
    };
    QueueRow {
        id,
        icon: RowIcon::Archive,
        name,
        note: if job.side == Side::Remote {
            ON_THE_SERVER.to_owned()
        } else {
            String::new()
        },
        state,
        status: status.to_owned(),
        progress: if done { 1.0 } else { 0.0 },
        size: queue::format_size(job.bytes),
        speed: String::new(),
        buttons: job_buttons_for(state),
        bytes_done: if done { job.bytes } else { 0 },
        bytes_total: job.bytes,
        speed_bytes: 0,
        files_done: if done { job.files } else { 0 },
        files_total: job.files,
        files_known: !extract,
        files_skipped: 0,
        files_failed: 0,
        files_progress: 0,
        files_found: 0,
        in_batch: false,
        waiting_for_connection: false,
        hatched,
    }
}
