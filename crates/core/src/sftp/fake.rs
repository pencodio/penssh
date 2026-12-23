//! An SFTP window without a connection, answering at once: with the fixture folders of the
//! design screens (previews and UI tests), or with the real local disk for a window that could
//! not start connecting.

use std::collections::HashMap;
use std::sync::Arc;

use super::permissions::{ChmodOutcome, ModeChange, Scope};
use super::{
    ConnectionState, Folder, ListKind, Listing, LogEntry, PaneSnapshot, SftpCommand, SftpSnapshot,
    Side,
};
use crate::entry::{Entry, EntryKind, sort_by_name};
use crate::fixtures;
use crate::local::{self, Drive};
use crate::ssh::{LogLevel, PromptAnswer};
use crate::transfer::queue::RowId;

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
    /// The compress and extract rows that run, by row; they end at the next command.
    archives: HashMap<RowId, archives::FakeJob>,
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
        archive_tools: crate::archive::ArchiveTools::Unknown,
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
            archives: HashMap::new(),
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
            archives: HashMap::new(),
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
        snapshot.archive_tools =
            crate::archive::ArchiveTools::Found(crate::archive::ToolSet::all());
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
        self.list(&mut snapshot, Side::Local, &local, ListKind::Open, None);
        self.list(&mut snapshot, Side::Remote, &remote, ListKind::Open, None);
        snapshot
    }

    /// Handles a command at once.
    ///
    /// @param snapshot the window's snapshot.
    /// @param command the command.
    pub(super) fn handle(&mut self, snapshot: &mut SftpSnapshot, command: SftpCommand) {
        self.finish_archives(snapshot, &command);
        match command {
            SftpCommand::List { side, folder, kind } => {
                // As in the task: the user's folder replaces a start folder being tried.
                snapshot.pane_mut(side).opening = None;
                if !self.list(snapshot, side, &folder, kind, None) {
                    snapshot.pane_mut(side).failed_lists += 1;
                    snapshot.show_error(
                        &format!("Could not open {}.", folder.text()),
                        crate::errors::NOT_FOUND,
                    );
                }
            }
            SftpCommand::NewFolder { side, folder, name } => {
                let result = self.create_folder(side, &folder, &name);
                self.after(
                    snapshot,
                    side,
                    &folder,
                    result,
                    &format!("Could not create {name}."),
                    Some(name),
                );
            }
            SftpCommand::Rename {
                side,
                folder,
                from,
                to,
            } => {
                let result = self.rename(side, &folder, &from, &to);
                self.after(
                    snapshot,
                    side,
                    &folder,
                    result,
                    &format!("Could not rename {from}."),
                    Some(to),
                );
            }
            SftpCommand::Delete {
                side,
                folder,
                names,
            } => {
                let title = match names.as_slice() {
                    [one] => format!("Could not delete {one}."),
                    _ => format!(
                        "Could not delete {}.",
                        crate::paste::items_text(names.len())
                    ),
                };
                if self.start_delete(snapshot, side, &folder, &names) {
                    return;
                }
                let result = self.delete(side, &folder, &names);
                self.after(snapshot, side, &folder, result, &title, None);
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
            SftpCommand::AddLog { level, text } => snapshot.add_log(level, &text),
            SftpCommand::Drives => {
                if self.source == Source::RealDisk {
                    snapshot.drives = local::drives();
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
            command @ (SftpCommand::Upload { .. }
            | SftpCommand::Download { .. }
            | SftpCommand::CancelRow { .. }
            | SftpCommand::PauseRow { .. }
            | SftpCommand::ResumeRow { .. }
            | SftpCommand::PauseAll
            | SftpCommand::ResumeAll
            | SftpCommand::DiscardRestored
            | SftpCommand::RetryRow { .. }
            | SftpCommand::RetryFailed
            | SftpCommand::ClearFinished
            | SftpCommand::AnswerFileExists { .. }
            | SftpCommand::OpenRemote { .. }
            | SftpCommand::StopEditing { .. }
            | SftpCommand::AnswerEditChanged { .. }) => self.handle_queue(snapshot, command),
            #[cfg(feature = "test-hooks")]
            SftpCommand::DropConnectionForTests => {}
            command @ (SftpCommand::Compress { .. } | SftpCommand::Extract { .. }) => {
                self.start_archives(snapshot, command);
            }
            SftpCommand::Paste {
                side,
                to,
                items,
                cut,
                clash,
            } => self.paste(snapshot, side, to, items, cut, clash),
            // The handle saves bookmarks itself (`SftpHandle::fake_bookmark`).
            SftpCommand::Bookmark { .. } => {}
            // A real-disk fake reads on a thread of the handle (`real_disk_folder_names`).
            SftpCommand::ListFolders { side, folder } => {
                let result = self
                    .read(side, &folder)
                    .map(|(_, entries)| super::completion::folder_names(&entries))
                    .ok_or_else(|| crate::errors::NOT_FOUND.to_owned());
                super::report_folder_names(snapshot, side, folder, result);
            }
        }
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
        let _ = self.change(Side::Remote, folder, |entries| {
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
            let _ = self.change(Side::Remote, &next, |entries| {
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
        self.list(snapshot, Side::Remote, folder, ListKind::Refresh, None);
    }

    /// Lists a folder again after an operation, showing the error banner when it failed.
    ///
    /// @param snapshot the window's snapshot.
    /// @param side the pane.
    /// @param folder the folder.
    /// @param result the operation's result.
    /// @param title the banner title for a failure.
    /// @param select the entry to select after.
    fn after(
        &mut self,
        snapshot: &mut SftpSnapshot,
        side: Side,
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
        self.list(snapshot, side, folder, ListKind::Refresh, select);
    }

    /// Puts a listing in a pane.
    ///
    /// @param snapshot the window's snapshot.
    /// @param side the pane.
    /// @param folder the folder.
    /// @param kind why.
    /// @param select an entry to select.
    /// @return false when the folder does not exist.
    fn list(
        &mut self,
        snapshot: &mut SftpSnapshot,
        side: Side,
        folder: &Folder,
        kind: ListKind,
        select: Option<String>,
    ) -> bool {
        let Some((folder, entries)) = self.read(side, folder) else {
            return false;
        };
        self.serial += 1;
        let pane = snapshot.pane_mut(side);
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
    /// @param side the pane.
    /// @param folder the folder.
    /// @return the folder with its real names and the entries, or None.
    fn read(&self, side: Side, folder: &Folder) -> Option<(Folder, Vec<Entry>)> {
        if self.source == Source::RealDisk {
            if side == Side::Remote {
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
            let entries = self.fixture(side, &real)?;
            let found = entries.into_iter().find(|entry| {
                entry.kind != EntryKind::File
                    && if side.is_local() {
                        entry.name.eq_ignore_ascii_case(part)
                    } else {
                        entry.name == *part
                    }
            })?;
            real.parts.push(found.name);
        }
        let entries = self.fixture(side, &real)?;
        Some((real, entries))
    }

    /// A fixture folder with the changes made to it.
    ///
    /// @param side the pane.
    /// @param folder the folder with its real names.
    /// @return the entries, or None when it does not exist.
    fn fixture(&self, side: Side, folder: &Folder) -> Option<Vec<Entry>> {
        if let Some(changed) = self.changed.get(folder) {
            return Some(changed.clone());
        }
        let parts: Vec<&str> = folder.parts.iter().map(String::as_str).collect();
        if side.is_local() {
            fixtures::local_folder(&folder.drive, &parts)
        } else {
            fixtures::remote_folder(&parts)
        }
    }

    /// Changes a fixture folder in memory.
    ///
    /// @param side the pane.
    /// @param folder the folder.
    /// @param change what to do with its entries.
    /// @return the change's result.
    fn change(
        &mut self,
        side: Side,
        folder: &Folder,
        change: impl FnOnce(&mut Vec<Entry>) -> Result<(), String>,
    ) -> Result<(), String> {
        let Some((real, mut entries)) = self.read(side, folder) else {
            return Err(crate::errors::NOT_FOUND.to_owned());
        };
        change(&mut entries)?;
        sort_by_name(&mut entries);
        self.changed.insert(real, entries);
        Ok(())
    }

    /// New folder.
    ///
    /// @param side the pane.
    /// @param folder the folder.
    /// @param name the new name.
    /// @return the reason when it failed.
    fn create_folder(&mut self, side: Side, folder: &Folder, name: &str) -> Result<(), String> {
        if self.source == Source::RealDisk {
            return local::create_folder(&folder.local_path().join(name));
        }
        let now = crate::time::now_unix();
        self.change(side, folder, |entries| {
            entries.push(Entry::new(name, EntryKind::Folder, 0, Some(now)));
            Ok(())
        })
    }

    /// Rename.
    ///
    /// @param side the pane.
    /// @param folder the folder.
    /// @param from the current name.
    /// @param to the new name.
    /// @return the reason when it failed.
    fn rename(&mut self, side: Side, folder: &Folder, from: &str, to: &str) -> Result<(), String> {
        if self.source == Source::RealDisk {
            let path = folder.local_path();
            return local::rename(&path.join(from), &path.join(to));
        }
        self.change(side, folder, |entries| {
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
    /// @param side the pane.
    /// @param folder the folder.
    /// @param names the entries.
    /// @return the reason when it failed.
    fn delete(&mut self, side: Side, folder: &Folder, names: &[String]) -> Result<(), String> {
        if self.source == Source::RealDisk {
            let path = folder.local_path();
            let paths: Vec<_> = names.iter().map(|name| path.join(name)).collect();
            return local::recycle(&paths);
        }
        self.change(side, folder, |entries| {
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

mod archives;
mod paste;
mod queue;

#[cfg(test)]
mod tests;
