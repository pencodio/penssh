//! An SFTP window without a connection, answering at once: with the fixture folders of the
//! design screens (previews and UI tests), or with the real local disk for a window that could
//! not start connecting.

use std::collections::HashMap;
use std::sync::Arc;

use super::{
    ConnectionState, Folder, ListKind, Listing, LogEntry, PaneSnapshot, SftpCommand, SftpSnapshot,
};
use crate::entry::{Entry, EntryKind, sort_by_name};
use crate::fixtures;
use crate::local::{self, Drive};
use crate::ssh::{LogLevel, PromptAnswer};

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
        log: Vec::new(),
        drives: Vec::new(),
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
        }
    }

    /// The snapshot of screen 2.1: connected, `D:\Photos\2026` and `/var/www/shop`.
    ///
    /// @param title the window title.
    /// @return the snapshot.
    pub(super) fn start_snapshot(&mut self, title: &str) -> SftpSnapshot {
        let mut snapshot = empty_snapshot(title, fixtures::REMOTE_ADDRESS);
        snapshot.connection = ConnectionState::Connected;
        snapshot.drives = fixtures::DRIVES
            .iter()
            .map(|(letter, label)| Drive {
                letter: (*letter).to_owned(),
                label: (*label).to_owned(),
            })
            .collect();
        snapshot.log = fixtures::log_lines()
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
            .collect();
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
                if !self.list(snapshot, local, &folder, kind, None) {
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
            SftpCommand::ClearLog => snapshot.log.clear(),
            SftpCommand::ReportError { title, reason } => snapshot.show_error(&title, &reason),
            SftpCommand::Drives => {
                if self.source == Source::RealDisk {
                    snapshot.drives = local::drives();
                }
            }
        }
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

/// Copies fixed path parts.
///
/// @param parts the parts.
/// @return owned parts.
fn owned(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}
