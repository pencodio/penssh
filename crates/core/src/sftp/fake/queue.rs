//! The fake window's queue: upload and download rows, opened files and the row buttons, all
//! answered at once in memory.

use std::sync::Arc;

use super::Fake;
use crate::entry::Entry;
use crate::fixtures;
use crate::sftp::{ConnectionState, Folder, SftpCommand, SftpSnapshot, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::{self, QueueRow, RowButton, RowIcon, RowState};

impl Fake {
    /// Handles a command of the queue, the transfers and the opened files at once.
    ///
    /// @param snapshot the window's snapshot.
    /// @param command the command; others are ignored.
    pub(super) fn handle_queue(&mut self, snapshot: &mut SftpSnapshot, command: SftpCommand) {
        match command {
            SftpCommand::Upload {
                paths,
                to,
                remove_sources,
            } => {
                let names: Vec<String> = paths
                    .iter()
                    .map(|path| {
                        path.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string())
                    })
                    .collect();
                let from = paths
                    .first()
                    .and_then(|path| path.parent())
                    .and_then(Folder::from_local_path);
                self.add_rows(snapshot, true, from.as_ref(), &names, &to, remove_sources);
            }
            SftpCommand::Download {
                from,
                names,
                to,
                remove_sources,
            } => {
                self.add_rows(snapshot, false, Some(&from), &names, &to, remove_sources);
            }
            SftpCommand::CancelRow { row } => {
                let mut rows = (*snapshot.queue).clone();
                if self.cancel_delete(snapshot, &mut rows, row) {
                    set_rows(snapshot, rows);
                    return;
                }
                if let Some(index) = rows.iter().position(|candidate| candidate.id == row) {
                    let removed = rows.remove(index);
                    snapshot.add_log(LogLevel::Info, &format!("Cancelled {}", removed.name));
                }
                if snapshot
                    .file_exists
                    .as_ref()
                    .is_some_and(|question| question.row == row)
                {
                    snapshot.file_exists = None;
                }
                set_rows(snapshot, rows);
            }
            SftpCommand::PauseRow { row } => {
                let mut rows = (*snapshot.queue).clone();
                for candidate in rows.iter_mut().filter(|candidate| candidate.id == row) {
                    set_paused(candidate, true);
                }
                set_rows(snapshot, rows);
            }
            SftpCommand::ResumeRow { row } => {
                let mut rows = (*snapshot.queue).clone();
                for candidate in rows.iter_mut().filter(|candidate| candidate.id == row) {
                    set_paused(candidate, false);
                }
                set_rows(snapshot, rows);
                snapshot.restored = restored_rows(snapshot);
            }
            SftpCommand::PauseAll => {
                let mut rows = (*snapshot.queue).clone();
                for candidate in &mut rows {
                    set_paused(candidate, true);
                }
                set_rows(snapshot, rows);
            }
            SftpCommand::ResumeAll => {
                let mut rows = (*snapshot.queue).clone();
                for candidate in &mut rows {
                    set_paused(candidate, false);
                }
                set_rows(snapshot, rows);
                snapshot.restored = restored_rows(snapshot);
            }
            SftpCommand::DiscardRestored => {
                let rows: Vec<QueueRow> = snapshot
                    .queue
                    .iter()
                    .filter(|row| {
                        !(row.state == RowState::Paused && row.note.starts_with("interrupted"))
                    })
                    .cloned()
                    .collect();
                set_rows(snapshot, rows);
                snapshot.restored = restored_rows(snapshot);
            }
            #[cfg(feature = "test-hooks")]
            SftpCommand::DropConnectionForTests => {}
            SftpCommand::RetryRow { row } => {
                let mut rows = (*snapshot.queue).clone();
                for candidate in rows.iter_mut().filter(|candidate| candidate.id == row) {
                    back_to_waiting(candidate);
                }
                set_rows(snapshot, rows);
            }
            SftpCommand::RetryFailed => {
                let mut rows = (*snapshot.queue).clone();
                for candidate in &mut rows {
                    back_to_waiting(candidate);
                }
                set_rows(snapshot, rows);
            }
            SftpCommand::ClearFinished => {
                let mut rows = (*snapshot.queue).clone();
                // As the job list: a delete row has no Retry, so a failed one goes too.
                rows.retain(|candidate| {
                    !(matches!(candidate.state, RowState::Done | RowState::Cancelled)
                        || (candidate.state == RowState::Failed
                            && candidate.icon == RowIcon::Delete))
                });
                set_rows(snapshot, rows);
            }
            SftpCommand::AnswerFileExists { serial, .. }
                if snapshot
                    .file_exists
                    .as_ref()
                    .is_some_and(|question| question.serial == serial) =>
            {
                snapshot.file_exists = None;
            }
            SftpCommand::OpenRemote { folder, name } => self.open_remote(snapshot, &folder, &name),
            SftpCommand::StopEditing { row } => {
                let mut rows = (*snapshot.queue).clone();
                if let Some(index) = rows.iter().position(|candidate| {
                    candidate.id == row && candidate.state == RowState::Editing
                }) {
                    let removed = rows.remove(index);
                    // A fixture row (screen 2.1f) was opened in the fixture remote folder.
                    let path = self.opened.remove(&row).unwrap_or_else(|| {
                        Folder::remote(
                            fixtures::REMOTE_PATH
                                .iter()
                                .map(|part| (*part).to_owned())
                                .collect(),
                        )
                        .path_of(&removed.name)
                    });
                    snapshot.add_log(LogLevel::Info, &format!("Stopped editing {path}"));
                }
                if snapshot
                    .edit_changed
                    .as_ref()
                    .is_some_and(|question| question.row == row)
                {
                    snapshot.edit_changed = None;
                }
                set_rows(snapshot, rows);
            }
            SftpCommand::AnswerEditChanged { serial, .. }
                if snapshot
                    .edit_changed
                    .as_ref()
                    .is_some_and(|question| question.serial == serial) =>
            {
                snapshot.edit_changed = None;
            }
            _ => {}
        }
    }

    /// Opens a fixture remote file for editing: an Editing row that watches at once (nothing
    /// is downloaded or started). A file open already keeps its row.
    ///
    /// @param snapshot the window's snapshot.
    /// @param folder the remote folder.
    /// @param name the file name.
    fn open_remote(&mut self, snapshot: &mut SftpSnapshot, folder: &Folder, name: &str) {
        let path = folder.path_of(name);
        snapshot.add_log(LogLevel::Info, &format!("Opened {path} for editing"));
        let mut rows = (*snapshot.queue).clone();
        if rows
            .iter()
            .any(|row| row.state == RowState::Editing && row.name == name)
        {
            return;
        }
        let size = self
            .read(Side::Remote, folder)
            .and_then(|(_, entries)| {
                entries
                    .iter()
                    .find(|entry| entry.name == name)
                    .map(|entry| entry.size)
            })
            .unwrap_or(0);
        let id = rows.iter().map(|row| row.id).max().unwrap_or(0) + 1;
        self.opened.insert(id, path);
        rows.push(QueueRow {
            id,
            icon: RowIcon::Edit,
            name: name.to_owned(),
            note: crate::transfer::edit::NOTE.to_owned(),
            state: RowState::Editing,
            status: "Watching".to_owned(),
            progress: 1.0,
            size: queue::format_size(size),
            speed: String::new(),
            buttons: queue::buttons_for(RowState::Editing),
            bytes_done: size,
            bytes_total: size,
            speed_bytes: 0,
            files_done: 0,
            files_total: 0,
            files_known: true,
            files_skipped: 0,
            files_failed: 0,
            files_progress: 0,
            files_found: 0,
            in_batch: false,
            waiting_for_connection: false,
            hatched: false,
        });
        set_rows(snapshot, rows);
    }

    /// Adds Waiting rows for an upload or a download, one per name, with the sizes of the
    /// fixture listing.
    ///
    /// @param snapshot the window's snapshot.
    /// @param upload true for an upload.
    /// @param from the source folder, when known.
    /// @param names the picked names.
    /// @param to the destination folder.
    /// @param remove_sources a pasted cut: the rows say their sources go when done.
    fn add_rows(
        &mut self,
        snapshot: &mut SftpSnapshot,
        upload: bool,
        from: Option<&Folder>,
        names: &[String],
        to: &Folder,
        remove_sources: bool,
    ) {
        if names.is_empty() {
            return;
        }
        let source = if upload { Side::Local } else { Side::Remote };
        let entries = from
            .and_then(|folder| self.read(source, folder))
            .map(|(_, entries)| entries)
            .unwrap_or_default();
        let mut rows = (*snapshot.queue).clone();
        let first = rows.iter().map(|row| row.id).max().unwrap_or(0) + 1;
        for (next, name) in (first..).zip(names) {
            let entry = entries.iter().find(|entry| entry.name == *name);
            let folder = entry.is_some_and(Entry::opens_as_folder);
            let size = entry.map_or(0, |entry| entry.size);
            rows.push(QueueRow {
                id: next,
                icon: if upload {
                    RowIcon::Upload
                } else {
                    RowIcon::Download
                },
                name: if folder {
                    format!("{name}/")
                } else {
                    name.clone()
                },
                note: match (remove_sources, upload) {
                    (false, _) => String::new(),
                    (true, true) => "moved: removed from this PC when done".to_owned(),
                    (true, false) => "moved: removed from the server when done".to_owned(),
                },
                state: RowState::Waiting,
                status: "Waiting".to_owned(),
                progress: 0.0,
                size: if folder {
                    String::new()
                } else {
                    queue::format_size(size)
                },
                speed: String::new(),
                buttons: queue::buttons_for(RowState::Waiting),
                bytes_done: 0,
                bytes_total: size,
                speed_bytes: 0,
                files_done: 0,
                files_total: if folder { 0 } else { 1 },
                files_known: !folder,
                files_skipped: 0,
                files_failed: 0,
                files_progress: 0,
                files_found: 0,
                in_batch: true,
                waiting_for_connection: false,
                hatched: false,
            });
        }
        let what = match names {
            [one] => one.clone(),
            many => queue::files_text(many.len()),
        };
        let verb = if upload { "Upload" } else { "Download" };
        snapshot.add_log(LogLevel::Info, &format!("{verb} {what} to {}", to.text()));
        set_rows(snapshot, rows);
    }
}

/// Puts a changed row list in the snapshot with its summary and busy counts.
///
/// @param snapshot the window's snapshot.
/// @param rows the rows.
pub(super) fn set_rows(snapshot: &mut SftpSnapshot, rows: Vec<QueueRow>) {
    let paused = !matches!(snapshot.connection, ConnectionState::Connected);
    snapshot.queue_summary = queue::summarize(&rows, paused);
    snapshot.busy = queue::busy_counts(&rows);
    snapshot.queue = Arc::new(rows);
}

/// Puts a failed row back in line.
///
/// @param row the row; rows that did not fail stay as they are.
fn back_to_waiting(row: &mut QueueRow) {
    if row.state != RowState::Failed || row.icon == RowIcon::Delete {
        return;
    }
    row.state = RowState::Waiting;
    "Waiting".clone_into(&mut row.status);
    row.note.clear();
    row.buttons = if row.icon.is_job() {
        crate::jobs::job_buttons_for(RowState::Waiting)
    } else {
        queue::buttons_for(RowState::Waiting)
    };
}

/// Counts the rows taken back from an earlier run that still wait for Resume: the Paused ones
/// whose note starts with "interrupted" (the fixture rows of screen 2.1h).
///
/// @param snapshot the window's snapshot.
/// @return how many.
fn restored_rows(snapshot: &SftpSnapshot) -> usize {
    snapshot
        .queue
        .iter()
        .filter(|row| row.state == RowState::Paused && row.note.starts_with("interrupted"))
        .count()
}

/// Pauses a fake row that can be paused, or puts a paused one back to Waiting.
///
/// @param row the row.
/// @param pause true for Pause, false for Resume.
fn set_paused(row: &mut QueueRow, pause: bool) {
    let state = if pause {
        if !row.buttons.contains(&RowButton::Pause) {
            return;
        }
        RowState::Paused
    } else {
        if row.state != RowState::Paused {
            return;
        }
        RowState::Waiting
    };
    row.state = state;
    let status = if pause { "Paused" } else { "Waiting" };
    status.clone_into(&mut row.status);
    row.speed.clear();
    row.speed_bytes = 0;
    row.buttons = queue::buttons_for(state);
}
