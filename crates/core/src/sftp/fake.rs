//! An SFTP window without a connection, answering at once: with the fixture folders of the
//! design screens (previews and UI tests), or with the real local disk for a window that could
//! not start connecting.

use std::collections::HashMap;
use std::sync::Arc;

use super::permissions::{ChmodOutcome, ModeChange, Scope};
use super::{
    ConnectionState, Folder, ListKind, Listing, LogEntry, PaneSnapshot, SftpCommand, SftpSnapshot,
};
use crate::entry::{Entry, EntryKind, sort_by_name};
use crate::fixtures;
use crate::local::{self, Drive};
use crate::ssh::{LogLevel, PromptAnswer};
use crate::transfer::queue::{self, QueueRow, RowButton, RowIcon, RowId, RowState};

/// Where the fake reads folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Fixtures,
    RealDisk,
}

/// The fake's state: folders changed by New folder, Rename and Delete.
pub(super) struct Fake {
    source: Source,
    changed: HashMap<Folder, Vec<Entry>>,
    serial: u64,
    /// The remote paths of the files opened for editing, by row.
    opened: HashMap<RowId, String>,
}

/// A snapshot with nothing listed.
///
/// @param title the window title.
/// @param address the status address.
/// @return the snapshot.
pub(super) fn empty_snapshot(title: &str, address: &str) -> SftpSnapshot {
    SftpSnapshot {
        title: title.to_owned(),
        address: address.to_owned(),
        via: None,
        connection: ConnectionState::Connecting,
        prompt: None,
        local: PaneSnapshot::default(),
        remote: PaneSnapshot::default(),
        error: None,
        log: Arc::new(Vec::new()),
        drives: Vec::new(),
        queue: Arc::new(Vec::new()),
        queue_summary: None,
        file_exists: None,
        edit_changed: None,
        busy: crate::transfer::queue::BusyCounts::default(),
        restored: 0,
        permissions: None,
    }
}

impl Fake {
    /// A fake with the fixture folders.
    ///
    /// @return the fake.
    pub(super) fn fixtures() -> Fake {
        Fake {
            source: Source::Fixtures,
            changed: HashMap::new(),
            serial: 0,
            opened: HashMap::new(),
        }
    }

    /// A fake that lists the real local disk (the remote pane stays empty).
    ///
    /// @return the fake.
    pub(super) fn real_disk() -> Fake {
        Fake {
            source: Source::RealDisk,
            changed: HashMap::new(),
            serial: 0,
            opened: HashMap::new(),
        }
    }

    /// Tells whether the fake lists the real local disk (a window that could not start).
    ///
    /// @return true for the real disk.
    pub(super) fn reads_real_disk(&self) -> bool {
        self.source == Source::RealDisk
    }

    /// The snapshot of screen 2.1: connected, `D:\Photos\2026` and `/var/www/shop`.
    ///
    /// @param title the window title.
    /// @return the snapshot.
    pub(super) fn start_snapshot(&mut self, title: &str) -> SftpSnapshot {
        let mut snapshot = empty_snapshot(title, fixtures::REMOTE_ADDRESS);
        snapshot.connection = ConnectionState::Connected;
        snapshot.local.home = Some(Folder::local("C:", owned(&["Users", "Public"])));
        snapshot.remote.home = Some(Folder::from_remote_path("/home/deploy"));
        snapshot.drives = fixtures::DRIVES
            .iter()
            .map(|(letter, label)| Drive {
                letter: (*letter).to_owned(),
                label: (*label).to_owned(),
            })
            .collect();
        snapshot.log = Arc::new(
            fixtures::log_lines()
                .into_iter()
                .map(|line| LogEntry {
                    time: line.time.to_owned(),
                    level: match line.level {
                        0 => LogLevel::Info,
                        1 => LogLevel::Warning,
                        _ => LogLevel::Error,
                    },
                    text: line.text.to_owned(),
                })
                .collect(),
        );
        let local = Folder::local("D:", owned(&fixtures::LOCAL_PATH));
        let remote = Folder::remote(owned(&fixtures::REMOTE_PATH));
        self.list(&mut snapshot, true, &local, ListKind::Open, None);
        self.list(&mut snapshot, false, &remote, ListKind::Open, None);
        snapshot
    }

    /// Handles a command at once.
    ///
    /// @param snapshot the window's snapshot.
    /// @param command the command.
    pub(super) fn handle(&mut self, snapshot: &mut SftpSnapshot, command: SftpCommand) {
        match command {
            SftpCommand::List {
                local,
                folder,
                kind,
            } => {
                // As in the task: the user's folder replaces a start folder being tried.
                snapshot.pane_mut(local).opening = None;
                if !self.list(snapshot, local, &folder, kind, None) {
                    snapshot.pane_mut(local).failed_lists += 1;
                    snapshot.show_error(
                        &format!("Could not open {}.", folder.text()),
                        crate::errors::NOT_FOUND,
                    );
                }
            }
            SftpCommand::NewFolder {
                local,
                folder,
                name,
            } => {
                let result = self.create_folder(local, &folder, &name);
                self.after(
                    snapshot,
                    local,
                    &folder,
                    result,
                    &format!("Could not create {name}."),
                    Some(name),
                );
            }
            SftpCommand::Rename {
                local,
                folder,
                from,
                to,
            } => {
                let result = self.rename(local, &folder, &from, &to);
                self.after(
                    snapshot,
                    local,
                    &folder,
                    result,
                    &format!("Could not rename {from}."),
                    Some(to),
                );
            }
            SftpCommand::Delete {
                local,
                folder,
                names,
            } => {
                let title = match names.as_slice() {
                    [one] => format!("Could not delete {one}."),
                    _ => format!("Could not delete {} items.", names.len()),
                };
                let result = self.delete(local, &folder, &names);
                self.after(snapshot, local, &folder, result, &title, None);
            }
            SftpCommand::ChangePermissions {
                folder,
                names,
                change,
                recursive,
            } => self.change_permissions(snapshot, &folder, &names, change, recursive),
            SftpCommand::Answer { answer, .. } => {
                snapshot.prompt = None;
                if matches!(answer, PromptAnswer::Cancel) {
                    snapshot.connection = ConnectionState::Failed {
                        reason: "Host key not trusted.".to_owned(),
                    };
                }
            }
            SftpCommand::Reconnect => {
                if self.source == Source::Fixtures {
                    snapshot.connection = ConnectionState::Connected;
                    snapshot.add_log(LogLevel::Info, "Reconnected");
                }
            }
            SftpCommand::StopReconnecting => {
                if let ConnectionState::Reconnecting {
                    lost_at,
                    reason,
                    attempts,
                    ..
                } = snapshot.connection.clone()
                {
                    snapshot.connection = ConnectionState::Disconnected {
                        lost_at,
                        reason,
                        attempts,
                    };
                }
            }
            SftpCommand::DismissError => snapshot.error = None,
            SftpCommand::ClearLog => snapshot.log = Arc::new(Vec::new()),
            SftpCommand::ReportError { title, reason } => snapshot.show_error(&title, &reason),
            SftpCommand::Drives => {
                if self.source == Source::RealDisk {
                    snapshot.drives = local::drives();
                }
            }
            SftpCommand::Upload { paths, to } => {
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
                self.add_rows(snapshot, true, from.as_ref(), &names, &to);
            }
            SftpCommand::Download { from, names, to } => {
                self.add_rows(snapshot, false, Some(&from), &names, &to);
            }
            SftpCommand::CancelRow { row } => {
                let mut rows = (*snapshot.queue).clone();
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
                rows.retain(|candidate| candidate.state != RowState::Done);
                set_rows(snapshot, rows);
            }
            SftpCommand::AnswerFileExists { serial, .. } => {
                if snapshot
                    .file_exists
                    .as_ref()
                    .is_some_and(|question| question.serial == serial)
                {
                    snapshot.file_exists = None;
                }
            }
            SftpCommand::OpenLocal { path } => {
                // Fixture paths are not on this PC: nothing is started for them.
                if self.source == Source::RealDisk
                    && let Err(reason) = local::open_with_app(&path)
                {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    snapshot.show_error(&format!("Could not open {name}."), &reason);
                }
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
            SftpCommand::AnswerEditChanged { serial, .. } => {
                if snapshot
                    .edit_changed
                    .as_ref()
                    .is_some_and(|question| question.serial == serial)
                {
                    snapshot.edit_changed = None;
                }
            }
            // The handle saves bookmarks itself (`SftpHandle::fake_bookmark`).
            SftpCommand::Bookmark { .. } => {}
            // A real-disk fake reads on a thread of the handle (`real_disk_folder_names`).
            SftpCommand::ListFolders { local, folder } => {
                let result = self
                    .read(local, &folder)
                    .map(|(_, entries)| super::completion::folder_names(&entries))
                    .ok_or_else(|| crate::errors::NOT_FOUND.to_owned());
                super::report_folder_names(snapshot, local, folder, result);
            }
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
            .read(false, folder)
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
            waiting_for_connection: false,
        });
        set_rows(snapshot, rows);
    }

    /// Changes the permissions of fixture remote entries at once, inside the selected folders
    /// too when asked (links are skipped), logs as a real window does and lists the folder
    /// again.
    ///
    /// @param snapshot the window's snapshot.
    /// @param folder the folder of the entries.
    /// @param names the selected entries.
    /// @param change the masks.
    /// @param recursive the scope inside the selected folders, or None.
    fn change_permissions(
        &mut self,
        snapshot: &mut SftpSnapshot,
        folder: &Folder,
        names: &[String],
        change: ModeChange,
        recursive: Option<Scope>,
    ) {
        if self.source != Source::Fixtures {
            return;
        }
        let mut outcome = ChmodOutcome::default();
        let mut inside: Vec<Folder> = Vec::new();
        let _ = self.change(false, folder, |entries| {
            for entry in entries
                .iter_mut()
                .filter(|entry| names.contains(&entry.name))
            {
                if entry.kind == EntryKind::Symlink {
                    outcome.skipped_links.push(entry.name.clone());
                    continue;
                }
                if recursive.is_some() && entry.kind == EntryKind::Folder {
                    let mut child = folder.clone();
                    child.parts.push(entry.name.clone());
                    inside.push(child);
                }
                if recursive.is_none_or(|scope| scope.includes(entry.kind)) {
                    change_entry(entry, change, &mut outcome);
                }
            }
            Ok(())
        });
        let scope = recursive.unwrap_or_default();
        while let Some(next) = inside.pop() {
            let _ = self.change(false, &next, |entries| {
                for entry in entries.iter_mut() {
                    if entry.kind == EntryKind::Folder {
                        let mut child = next.clone();
                        child.parts.push(entry.name.clone());
                        inside.push(child);
                    }
                    if scope.includes(entry.kind) {
                        change_entry(entry, change, &mut outcome);
                    }
                }
                Ok(())
            });
        }
        let messages = outcome.messages(&folder.text());
        for line in &messages.info {
            snapshot.add_log(LogLevel::Info, line);
        }
        self.list(snapshot, false, folder, ListKind::Refresh, None);
    }

    /// Adds Waiting rows for an upload or a download, one per name, with the sizes of the
    /// fixture listing.
    ///
    /// @param snapshot the window's snapshot.
    /// @param upload true for an upload.
    /// @param from the source folder, when known.
    /// @param names the picked names.
    /// @param to the destination folder.
    fn add_rows(
        &mut self,
        snapshot: &mut SftpSnapshot,
        upload: bool,
        from: Option<&Folder>,
        names: &[String],
        to: &Folder,
    ) {
        if names.is_empty() {
            return;
        }
        let entries = from
            .and_then(|folder| self.read(upload, folder))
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
                note: String::new(),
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
                waiting_for_connection: false,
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

    /// Lists a folder again after an operation, showing the error banner when it failed.
    ///
    /// @param snapshot the window's snapshot.
    /// @param local the pane.
    /// @param folder the folder.
    /// @param result the operation's result.
    /// @param title the banner title for a failure.
    /// @param select the entry to select after.
    fn after(
        &mut self,
        snapshot: &mut SftpSnapshot,
        local: bool,
        folder: &Folder,
        result: Result<(), String>,
        title: &str,
        select: Option<String>,
    ) {
        let select = match result {
            Ok(()) => select,
            Err(reason) => {
                snapshot.show_error(title, &reason);
                None
            }
        };
        self.list(snapshot, local, folder, ListKind::Refresh, select);
    }

    /// Puts a listing in a pane.
    ///
    /// @param snapshot the window's snapshot.
    /// @param local the pane.
    /// @param folder the folder.
    /// @param kind why.
    /// @param select an entry to select.
    /// @return false when the folder does not exist.
    fn list(
        &mut self,
        snapshot: &mut SftpSnapshot,
        local: bool,
        folder: &Folder,
        kind: ListKind,
        select: Option<String>,
    ) -> bool {
        let Some((folder, entries)) = self.read(local, folder) else {
            return false;
        };
        self.serial += 1;
        let pane = snapshot.pane_mut(local);
        pane.loading = false;
        pane.listing = Some(Listing {
            serial: self.serial,
            folder,
            entries: Arc::new(entries),
            kind,
            select,
        });
        true
    }

    /// Reads a folder, matching the names of a typed path in any letter case on the local side.
    ///
    /// @param local the pane.
    /// @param folder the folder.
    /// @return the folder with its real names and the entries, or None.
    fn read(&self, local: bool, folder: &Folder) -> Option<(Folder, Vec<Entry>)> {
        if self.source == Source::RealDisk {
            if !local {
                return None;
            }
            let entries = local::list(&folder.local_path()).ok()?;
            return Some((folder.clone(), entries));
        }
        let mut real = Folder {
            drive: folder.drive.to_uppercase(),
            parts: Vec::new(),
        };
        for part in &folder.parts {
            let entries = self.fixture(local, &real)?;
            let found = entries.into_iter().find(|entry| {
                entry.kind != EntryKind::File
                    && if local {
                        entry.name.eq_ignore_ascii_case(part)
                    } else {
                        entry.name == *part
                    }
            })?;
            real.parts.push(found.name);
        }
        let entries = self.fixture(local, &real)?;
        Some((real, entries))
    }

    /// A fixture folder with the changes made to it.
    ///
    /// @param local the pane.
    /// @param folder the folder with its real names.
    /// @return the entries, or None when it does not exist.
    fn fixture(&self, local: bool, folder: &Folder) -> Option<Vec<Entry>> {
        if let Some(changed) = self.changed.get(folder) {
            return Some(changed.clone());
        }
        let parts: Vec<&str> = folder.parts.iter().map(String::as_str).collect();
        if local {
            fixtures::local_folder(&folder.drive, &parts)
        } else {
            fixtures::remote_folder(&parts)
        }
    }

    /// Changes a fixture folder in memory.
    ///
    /// @param local the pane.
    /// @param folder the folder.
    /// @param change what to do with its entries.
    /// @return the change's result.
    fn change(
        &mut self,
        local: bool,
        folder: &Folder,
        change: impl FnOnce(&mut Vec<Entry>) -> Result<(), String>,
    ) -> Result<(), String> {
        let Some((real, mut entries)) = self.read(local, folder) else {
            return Err(crate::errors::NOT_FOUND.to_owned());
        };
        change(&mut entries)?;
        sort_by_name(&mut entries);
        self.changed.insert(real, entries);
        Ok(())
    }

    /// New folder.
    ///
    /// @param local the pane.
    /// @param folder the folder.
    /// @param name the new name.
    /// @return the reason when it failed.
    fn create_folder(&mut self, local: bool, folder: &Folder, name: &str) -> Result<(), String> {
        if self.source == Source::RealDisk {
            return local::create_folder(&folder.local_path().join(name));
        }
        let now = crate::time::now_unix();
        self.change(local, folder, |entries| {
            entries.push(Entry::new(name, EntryKind::Folder, 0, Some(now)));
            Ok(())
        })
    }

    /// Rename.
    ///
    /// @param local the pane.
    /// @param folder the folder.
    /// @param from the current name.
    /// @param to the new name.
    /// @return the reason when it failed.
    fn rename(&mut self, local: bool, folder: &Folder, from: &str, to: &str) -> Result<(), String> {
        if self.source == Source::RealDisk {
            let path = folder.local_path();
            return local::rename(&path.join(from), &path.join(to));
        }
        self.change(local, folder, |entries| {
            match entries.iter_mut().find(|entry| entry.name == from) {
                Some(entry) => {
                    to.clone_into(&mut entry.name);
                    Ok(())
                }
                None => Err(crate::errors::NOT_FOUND.to_owned()),
            }
        })
    }

    /// Delete.
    ///
    /// @param local the pane.
    /// @param folder the folder.
    /// @param names the entries.
    /// @return the reason when it failed.
    fn delete(&mut self, local: bool, folder: &Folder, names: &[String]) -> Result<(), String> {
        if self.source == Source::RealDisk {
            let path = folder.local_path();
            let paths: Vec<_> = names.iter().map(|name| path.join(name)).collect();
            return local::recycle(&paths);
        }
        self.change(local, folder, |entries| {
            entries.retain(|entry| !names.contains(&entry.name));
            Ok(())
        })
    }
}

/// Applies a permissions change to one fixture entry and counts it.
///
/// @param entry the entry.
/// @param change the masks.
/// @param outcome the counts so far.
fn change_entry(entry: &mut Entry, change: ModeChange, outcome: &mut ChmodOutcome) {
    let mode = change.apply(entry.permissions.unwrap_or(0));
    entry.permissions = Some(mode);
    outcome.total += 1;
    if outcome.first.is_none() {
        outcome.first = Some((entry.name.clone(), mode));
    }
}

/// Copies fixed path parts.
///
/// @param parts the parts.
/// @return owned parts.
fn owned(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

/// Puts a changed row list in the snapshot with its summary and busy counts.
///
/// @param snapshot the window's snapshot.
/// @param rows the rows.
fn set_rows(snapshot: &mut SftpSnapshot, rows: Vec<QueueRow>) {
    let paused = !matches!(snapshot.connection, ConnectionState::Connected);
    snapshot.queue_summary = queue::summarize(&rows, paused);
    snapshot.busy = queue::busy_counts(&rows);
    snapshot.queue = Arc::new(rows);
}

/// Puts a failed row back in line.
///
/// @param row the row; rows that did not fail stay as they are.
fn back_to_waiting(row: &mut QueueRow) {
    if row.state != RowState::Failed {
        return;
    }
    row.state = RowState::Waiting;
    "Waiting".clone_into(&mut row.status);
    row.note.clear();
    row.buttons = queue::buttons_for(RowState::Waiting);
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use crate::fixtures;
    use crate::sftp::{Folder, SftpCommand, SftpHandle};
    use crate::transfer::Direction;
    use crate::transfer::conflict::ClashAnswer;
    use crate::transfer::queue::{RowIcon, RowState};

    #[test]
    fn a_failed_window_saves_local_bookmarks_on_a_thread_of_its_own() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-fake-places-{}",
            crate::profiles::new_id(&[])
        ));
        let file = folder.join("places.toml");
        let places = crate::places::Places::open(Some(file.clone()));
        let (sender, woken) = std::sync::mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        let notify: crate::agent::Notify = Arc::new(move || {
            let _ = sender.lock().unwrap().send(());
        });
        let mut handle = SftpHandle::failed("web-01", "No such host.", Some(places), Some(notify));
        // A window without a plan has no remote list.
        assert_eq!(handle.bookmarks(false), None);
        assert_eq!(handle.bookmarks(true), Some(Vec::new()));
        handle.send(SftpCommand::Bookmark {
            local: true,
            path: r"D:\Photos".to_owned(),
            add: true,
        });
        woken
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the window is woken after the save");
        let log = handle.snapshot().log;
        assert_eq!(
            log.last().map(|line| line.text.as_str()),
            Some(r"Bookmarked D:\Photos")
        );
        assert_eq!(handle.bookmarks(true), Some(vec![r"D:\Photos".to_owned()]));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains(r"D:\Photos"), "{text}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_failed_window_logs_a_places_file_that_could_not_be_read() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-fake-broken-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("places.toml");
        std::fs::write(&file, "not toml [").unwrap();
        let places = crate::places::Places::open(Some(file));
        let (sender, woken) = std::sync::mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        let notify: crate::agent::Notify = Arc::new(move || {
            let _ = sender.lock().unwrap().send(());
        });
        let handle = SftpHandle::failed("web-01", "No such host.", Some(places), Some(notify));
        woken
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the window is woken after the read");
        let log = handle.snapshot().log;
        assert!(
            log.iter().any(|line| line
                .text
                .starts_with("Bookmarks and last folders could not be read: ")),
            "{log:?}"
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_fixture_window_answers_folder_names_without_changing_the_pane() {
        let mut handle = SftpHandle::fixtures("web-01");
        let before = handle.snapshot();
        handle.send(SftpCommand::ListFolders {
            local: false,
            folder: Folder::from_remote_path("/var/www/shop"),
        });
        handle.send(SftpCommand::ListFolders {
            local: false,
            folder: Folder::from_remote_path("/nowhere"),
        });
        let after = handle.snapshot();
        let answers = &after.remote.folder_names;
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0].folder.text(), "/var/www/shop");
        let names: Vec<&str> = answers[0]
            .names
            .as_ref()
            .unwrap()
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(names, ["current", "html", "logs", "uploads"]);
        assert_eq!(answers[1].names, None);
        assert!(answers[1].serial > answers[0].serial);
        assert!(
            after.log.last().is_some_and(|line| line
                .text
                .starts_with("Could not read /nowhere for suggestions: ")),
            "{:?}",
            after.log
        );
        // The pane's folder, history and banner stay as they were.
        assert_eq!(after.error, None);
        assert_eq!(
            after.remote.listing.as_ref().map(|listing| listing.serial),
            before.remote.listing.as_ref().map(|listing| listing.serial)
        );
        assert!(!after.remote.loading);
        assert_eq!(
            after.remote.home.as_ref().map(Folder::text).as_deref(),
            Some("/home/deploy")
        );
    }

    #[test]
    fn a_pane_keeps_the_newest_sixteen_folder_answers() {
        let mut pane = crate::sftp::PaneSnapshot::default();
        for index in 0..20 {
            pane.add_folder_names(Folder::from_remote_path(&format!("/f{index}")), None);
        }
        assert_eq!(pane.folder_names.len(), crate::sftp::MAX_FOLDER_NAMES);
        assert_eq!(pane.folder_names[0].folder.text(), "/f4");
        assert_eq!(pane.folder_names[15].serial, 20);
    }

    #[test]
    fn a_failed_window_reads_local_folder_names_on_a_thread_of_its_own() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-fake-names-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(folder.join("Beta")).unwrap();
        std::fs::create_dir_all(folder.join("alpha")).unwrap();
        std::fs::write(folder.join("file.txt"), "x").unwrap();
        let (sender, woken) = std::sync::mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        let notify: crate::agent::Notify = Arc::new(move || {
            let _ = sender.lock().unwrap().send(());
        });
        let mut handle = SftpHandle::failed("web-01", "No such host.", None, Some(notify));
        let asked = Folder::from_local_path(&folder).unwrap();
        handle.send(SftpCommand::ListFolders {
            local: true,
            folder: asked.clone(),
        });
        woken
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the window is woken after the read");
        let answers = handle.snapshot().local.folder_names;
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].folder, asked);
        assert_eq!(
            answers[0].names.as_deref(),
            Some(&vec!["alpha".to_owned(), "Beta".to_owned()])
        );
        // Its remote pane has no folders, at once.
        handle.send(SftpCommand::ListFolders {
            local: false,
            folder: Folder::from_remote_path("/"),
        });
        assert_eq!(handle.snapshot().remote.folder_names[0].names, None);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_fixture_window_answers_the_queue_commands_in_memory() {
        let mut handle = SftpHandle::fixtures("web-01");
        assert!(handle.snapshot().queue.is_empty());
        assert_eq!(handle.snapshot().queue_summary, None);
        handle.send(SftpCommand::Upload {
            paths: vec![
                PathBuf::from(r"D:\Photos\2026\Holiday"),
                PathBuf::from(r"D:\Photos\2026\IMG_20261124_181502.jpg"),
            ],
            to: Folder::from_remote_path("/var/www/shop"),
        });
        let snapshot = handle.snapshot();
        let names: Vec<&str> = snapshot.queue.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["Holiday/", "IMG_20261124_181502.jpg"]);
        assert!(snapshot.queue.iter().all(|row| row.icon == RowIcon::Upload));
        assert!(
            snapshot
                .queue
                .iter()
                .all(|row| row.state == RowState::Waiting)
        );
        assert_eq!(
            snapshot.queue_summary.map(|summary| summary.counts),
            Some("0 of 2 done · 0 of 1+ files".to_owned())
        );
        assert_eq!(snapshot.busy.waiting, 2);
        assert_eq!(
            snapshot.log.last().map(|line| line.text.as_str()),
            Some("Upload 2 files to /var/www/shop")
        );

        // The screens' rows and question, then the header and row buttons.
        handle.edit_fixed(|snapshot| {
            let (rows, summary) = fixtures::queue_2_1b(false);
            snapshot.queue = Arc::new(rows);
            snapshot.queue_summary = Some(summary);
            snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Upload));
        });
        handle.send(SftpCommand::RetryFailed);
        let snapshot = handle.snapshot();
        assert!(
            snapshot
                .queue
                .iter()
                .all(|row| row.state != RowState::Failed)
        );
        assert_eq!(snapshot.queue[3].status, "Waiting");
        assert!(snapshot.queue[3].note.is_empty());
        handle.send(SftpCommand::ClearFinished);
        assert_eq!(handle.snapshot().queue.len(), 4);
        // A stale answer leaves the question; the right one closes it.
        handle.send(SftpCommand::AnswerFileExists {
            serial: 99,
            answer: ClashAnswer::Skip,
            same_for_others: false,
        });
        assert!(handle.snapshot().file_exists.is_some());
        // Cancel upload in the dialog cancels the question's row.
        handle.send(SftpCommand::CancelRow { row: 4 });
        let snapshot = handle.snapshot();
        assert_eq!(snapshot.queue.len(), 3);
        assert!(snapshot.queue.iter().all(|row| row.id != 4));
        assert!(snapshot.file_exists.is_none());
        assert_eq!(
            snapshot.log.last().map(|line| line.text.as_str()),
            Some("Cancelled IMG_20261124_181744.jpg")
        );
        handle.send(SftpCommand::Download {
            from: Folder::from_remote_path("/var/www/shop"),
            names: vec!["config.php".to_owned()],
            to: Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()]),
        });
        let snapshot = handle.snapshot();
        let last = snapshot
            .queue
            .last()
            .map(|row| (row.icon, row.name.clone()));
        assert_eq!(last, Some((RowIcon::Download, "config.php".to_owned())));
    }

    #[test]
    fn the_fixture_window_changes_permissions_in_memory() {
        use crate::sftp::permissions::{ModeChange, Scope, boxes_of_mode};
        let mut handle = SftpHandle::fixtures("web-01");
        let shop = Folder::from_remote_path("/var/www/shop");
        let mode_of = |handle: &SftpHandle, name: &str| {
            handle.snapshot().remote.listing.and_then(|listing| {
                listing
                    .entries
                    .iter()
                    .find(|entry| entry.name == name)
                    .and_then(|entry| entry.permissions)
            })
        };
        handle.send(SftpCommand::ChangePermissions {
            folder: shop.clone(),
            names: vec!["index.php".to_owned()],
            change: ModeChange::from_boxes(&boxes_of_mode(0o640)),
            recursive: None,
        });
        assert_eq!(mode_of(&handle, "index.php"), Some(0o640));
        assert_eq!(
            handle.snapshot().log.last().map(|line| line.text.clone()),
            Some("Changed the permissions of index.php to rw-r-----.".to_owned())
        );
        // A link is skipped; only the files inside the folder change.
        handle.send(SftpCommand::ChangePermissions {
            folder: shop,
            names: vec!["uploads".to_owned(), "current".to_owned()],
            change: ModeChange {
                set: 0,
                clear: 0o004,
            },
            recursive: Some(Scope::OnlyFiles),
        });
        assert_eq!(mode_of(&handle, "uploads"), Some(0o775));
        assert_eq!(mode_of(&handle, "current"), Some(0o777));
        let log: Vec<String> = handle
            .snapshot()
            .log
            .iter()
            .rev()
            .take(2)
            .map(|line| line.text.clone())
            .collect();
        assert_eq!(
            log,
            [
                "Changed the permissions of 2 items in /var/www/shop.",
                "Skipped the link current: the permissions of links are not changed."
            ]
        );
        handle.send(SftpCommand::List {
            local: false,
            folder: Folder::from_remote_path("/var/www/shop/uploads"),
            kind: crate::sftp::ListKind::Open,
        });
        let uploads = handle.snapshot().remote.listing.unwrap();
        assert!(
            uploads
                .entries
                .iter()
                .all(|entry| entry.permissions == Some(0o640))
        );
    }

    #[test]
    fn the_fixture_window_opens_and_stops_remote_files_in_memory() {
        let mut handle = SftpHandle::fixtures("web-01");
        let shop = Folder::from_remote_path("/var/www/shop");
        handle.send(SftpCommand::OpenRemote {
            folder: shop.clone(),
            name: "config.php".to_owned(),
        });
        let snapshot = handle.snapshot();
        let row = snapshot.queue.last().unwrap().clone();
        assert_eq!(row.icon, RowIcon::Edit);
        assert_eq!(row.state, RowState::Editing);
        assert_eq!(row.status, "Watching");
        assert_eq!(row.note, "open for editing, saves are uploaded");
        assert_eq!(snapshot.busy.editing, vec!["config.php".to_owned()]);
        assert_eq!(
            snapshot.log.last().map(|line| line.text.as_str()),
            Some("Opened /var/www/shop/config.php for editing")
        );
        // The same path again keeps its one row.
        handle.send(SftpCommand::OpenRemote {
            folder: shop,
            name: "config.php".to_owned(),
        });
        assert_eq!(handle.snapshot().queue.len(), snapshot.queue.len());
        handle
            .edit_fixed(|snapshot| snapshot.edit_changed = Some(fixtures::edit_changed_question()));
        handle.send(SftpCommand::AnswerEditChanged {
            serial: 99,
            answer: crate::transfer::edit::EditAnswer::KeepBoth,
        });
        assert!(handle.snapshot().edit_changed.is_some(), "a stale answer");
        handle.send(SftpCommand::StopEditing { row: row.id });
        let snapshot = handle.snapshot();
        assert!(
            snapshot
                .queue
                .iter()
                .all(|candidate| candidate.id != row.id)
        );
        assert!(snapshot.busy.editing.is_empty());
        assert!(
            snapshot.edit_changed.is_none(),
            "its question goes with the row"
        );
        assert_eq!(
            snapshot.log.last().map(|line| line.text.as_str()),
            Some("Stopped editing /var/www/shop/config.php")
        );
        // A local fixture file is not on this PC: nothing starts and nothing fails.
        handle.send(SftpCommand::OpenLocal {
            path: PathBuf::from(r"D:\Photos\2026\IMG_1.jpg"),
        });
        assert!(handle.snapshot().error.is_none());
    }
}
