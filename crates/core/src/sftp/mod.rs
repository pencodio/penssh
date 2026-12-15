//! The SFTP windows' work in core (docs/spec.md, Milestone 6): each window has an [`SftpHandle`]
//! with a shared [`SftpSnapshot`] (connection state, both pane listings, prompts, the Log) and
//! sends [`SftpCommand`]s. The connection, the remote and the local folders run as one task on
//! the engine thread (`task.rs`); the UI never waits on the network or the disk.
//!
//! Previews and UI tests use [`SftpHandle::fixtures`], which answers from
//! `crate::fixtures` at once and changes only its copy in memory (`fake.rs`).

pub mod completion;
mod fake;
#[cfg(test)]
pub mod fake_fs;
#[cfg(test)]
pub mod fake_server;
pub mod in_flight;
pub mod link;
pub mod permissions;
pub mod remote;
mod snapshot;
mod task;
mod transfers;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc;

use crate::agent::{AgentKeys, Notify};
use crate::engine::Engine;
use crate::entry::Entry;
use crate::local::Drive;
use crate::places::{BookmarkList, Places, PlacesError};
use crate::ssh::plan::Plan;
use crate::ssh::{LogLevel, Prompt, PromptAnswer, Settings};
use crate::transfer::conflict::{ClashAnswer, FileExistsQuestion};
use crate::transfer::edit::{EditAnswer, EditChangedQuestion};
use crate::transfer::queue::{BusyCounts, QueueRow, QueueSummary, RowId};

pub use link::ConnectionState;
pub use permissions::{ChmodProgress, ModeChange, Scope};
pub use snapshot::*;

/// The most Log lines a window keeps.
pub const MAX_LOG_LINES: usize = 1000;

/// The places of one window: the app's store and the window's host key.
#[derive(Debug, Clone)]
pub(crate) struct WindowPlaces {
    pub store: Places,
    /// `profile/<id>` or `config/<name>`; None for a window without a plan, which has only the
    /// local bookmarks and remembers no last folders.
    pub host: Option<String>,
}

impl WindowPlaces {
    /// The bookmark list of a pane.
    ///
    /// @param side which pane.
    /// @return the list, or None for the remote pane of a window without a host key.
    pub fn list(&self, side: Side) -> Option<BookmarkList> {
        match side {
            Side::Local => Some(BookmarkList::Local),
            Side::Remote => self.host.clone().map(BookmarkList::Host),
        }
    }

    /// Adds or removes a bookmark. Blocks when the store writes a file.
    ///
    /// @param side the pane.
    /// @param path the folder.
    /// @param add true to add.
    /// @return true when the list changed; or why not.
    pub fn change_bookmark(&self, side: Side, path: &str, add: bool) -> Result<bool, PlacesError> {
        let Some(list) = self.list(side) else {
            return Ok(false);
        };
        if add {
            self.store.add_bookmark(&list, path)
        } else {
            self.store.remove_bookmark(&list, path)
        }
    }
}

/// Shows what a bookmark change did: a Log line, or the error banner.
///
/// @param snapshot the window's snapshot.
/// @param path the folder.
/// @param add true when it was added.
/// @param result what the store answered.
pub(crate) fn report_bookmark(
    snapshot: &mut SftpSnapshot,
    path: &str,
    add: bool,
    result: &Result<bool, PlacesError>,
) {
    match result {
        Ok(true) if add => snapshot.add_log(LogLevel::Info, &format!("Bookmarked {path}")),
        Ok(true) => snapshot.add_log(LogLevel::Info, &format!("Removed the bookmark {path}")),
        Ok(false) => {}
        Err(error) => snapshot.show_error(BOOKMARK_FAILED, &error.reason()),
    }
}

/// Hands the folder names read for the path suggestions to a pane; a folder that could not be
/// read logs a line and offers nothing (no banner).
///
/// @param snapshot the window's snapshot.
/// @param side the pane.
/// @param folder the folder that was asked for.
/// @param result its folder names, or why it could not be read.
pub(crate) fn report_folder_names(
    snapshot: &mut SftpSnapshot,
    side: Side,
    folder: Folder,
    result: Result<Vec<String>, String>,
) {
    match result {
        Ok(names) => snapshot
            .pane_mut(side)
            .add_folder_names(folder, Some(names)),
        Err(reason) => {
            snapshot.add_log(
                LogLevel::Info,
                &format!("Could not read {} for suggestions: {reason}", folder.text()),
            );
            snapshot.pane_mut(side).add_folder_names(folder, None);
        }
    }
}

/// Reads the folder names of a local folder for the path suggestions. Blocks (a network drive
/// may be slow): call it off the UI thread and off the async loop.
///
/// @param folder the folder.
/// @return its folder names, or why it could not be read.
pub(crate) fn local_folder_names(folder: &Folder) -> Result<Vec<String>, String> {
    let entries = crate::local::list(&folder.local_path())?;
    Ok(completion::folder_names(&entries))
}

/// The banner title of a bookmark that was not saved.
pub const BOOKMARK_FAILED: &str = "Could not save the bookmark.";

/// The snapshot and a counter of its changes.
#[derive(Debug)]
struct Shared {
    version: u64,
    snapshot: SftpSnapshot,
}

/// The UI's handle on one SFTP window's work. Dropping it ends the connection.
pub struct SftpHandle {
    shared: Arc<Mutex<Shared>>,
    commands: Option<mpsc::UnboundedSender<SftpCommand>>,
    fake: Option<fake::Fake>,
    /// The window's bookmarks and last folders; None for a window that keeps none.
    places: Option<WindowPlaces>,
    /// Wakes the window after a change made outside a task (a fake window's saved bookmark).
    notify: Option<Notify>,
}

impl SftpHandle {
    /// Starts connecting a window on the engine thread. Dropping the handle closes the window:
    /// its task pauses the transfers (their part files stay, to be resumed later), and a
    /// stopping engine waits for that (at most [`crate::engine::QUIT_WAIT`]).
    ///
    /// @param engine the engine thread.
    /// @param plan what to connect to.
    /// @param agent the unlocked keys.
    /// @param settings `known_hosts` and Credential Manager.
    /// @param notify called after each change.
    /// @return the handle.
    pub fn start(
        engine: &Engine,
        plan: Plan,
        agent: AgentKeys,
        settings: Settings,
        notify: Notify,
    ) -> SftpHandle {
        let shared = Arc::new(Mutex::new(Shared {
            version: 1,
            snapshot: SftpSnapshot::starting(&plan),
        }));
        let (sender, receiver) = mpsc::unbounded_channel();
        let places = WindowPlaces {
            store: settings.places.clone(),
            host: Some(crate::places::host_key(&plan.target)),
        };
        engine.spawn_kept(task::run(
            task::Setup {
                plan,
                agent,
                settings,
                notify,
            },
            receiver,
            shared.clone(),
        ));
        SftpHandle {
            shared,
            commands: Some(sender),
            fake: None,
            places: Some(places),
            notify: None,
        }
    }

    /// A window that could not start (no engine thread, or a plan that cannot be made). It
    /// keeps no last folders; the local bookmarks work when a store is given.
    ///
    /// @param title the window title.
    /// @param reason why, for the 2.1d banner.
    /// @param places the app's store, or None.
    /// @param notify wakes the window after a bookmark was saved, or None.
    /// @return the handle; the local pane still works through the fixtures-free fake.
    pub fn failed(
        title: &str,
        reason: &str,
        places: Option<Places>,
        notify: Option<Notify>,
    ) -> SftpHandle {
        let mut snapshot = fake::empty_snapshot(title, "");
        snapshot.local.home =
            crate::paths::home_dir().and_then(|home| Folder::from_local_path(&home));
        snapshot.connection = ConnectionState::Failed {
            reason: reason.to_owned(),
        };
        snapshot.add_log(LogLevel::Error, reason);
        let handle = SftpHandle {
            shared: Arc::new(Mutex::new(Shared {
                version: 1,
                snapshot,
            })),
            commands: None,
            fake: Some(fake::Fake::real_disk()),
            places: places.map(|store| WindowPlaces { store, host: None }),
            notify,
        };
        handle.log_places_problem();
        handle
    }

    /// Logs a places file that could not be read, as every window that opens does: at once for
    /// a store in memory, else once its first read ends, on a thread of its own.
    fn log_places_problem(&self) {
        let Some(places) = self.places.as_ref() else {
            return;
        };
        let store = places.store.clone();
        let shared = self.shared.clone();
        let notify = self.notify.clone();
        let work = move || {
            let Some(problem) = store.read_problem() else {
                return;
            };
            {
                let mut shared = match shared.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                shared.snapshot.add_log(
                    LogLevel::Warning,
                    &crate::places::read_problem_text(&problem),
                );
                shared.version += 1;
            }
            if let Some(notify) = notify {
                notify();
            }
        };
        if !places.store.writes_file() {
            work();
            return;
        }
        let _ = std::thread::Builder::new()
            .name(format!("{}-places-problem", crate::APP_NAME))
            .spawn(work);
    }

    /// A window filled with the fixture data of screen 2.1, connected, with the bookmarks of
    /// screen 2.13 in a store in memory.
    ///
    /// @param title the window title; the host key is that of a profile with this id.
    /// @return the handle.
    pub fn fixtures(title: &str) -> SftpHandle {
        let mut fake = fake::Fake::fixtures();
        let snapshot = fake.start_snapshot(title);
        let host = crate::places::host_key(&crate::ssh::plan::HostRef::Profile(title.to_owned()));
        SftpHandle {
            shared: Arc::new(Mutex::new(Shared {
                version: 1,
                snapshot,
            })),
            commands: None,
            fake: Some(fake),
            places: Some(WindowPlaces {
                store: Places::in_memory(crate::fixtures::places(&host)),
                host: Some(host),
            }),
            notify: None,
        }
    }

    /// The bookmarks of a pane, from memory (a change of another window of the host shows
    /// here at once).
    ///
    /// @param side which pane.
    /// @return the bookmarks in the order they were added, or None when the window keeps none
    ///   for that pane.
    pub fn bookmarks(&self, side: Side) -> Option<Vec<String>> {
        let places = self.places.as_ref()?;
        let list = places.list(side)?;
        Some(places.store.bookmarks(&list))
    }

    /// The store of the window's bookmarks (tests fill it).
    ///
    /// @return the store, or None.
    pub fn places(&self) -> Option<&Places> {
        self.places.as_ref().map(|places| &places.store)
    }

    /// Saves a bookmark change of a window without a task (fixtures, a failed window): in
    /// memory at once, or on a thread of its own when the store writes a file.
    ///
    /// @param side the pane.
    /// @param path the folder.
    /// @param add true to add.
    fn fake_bookmark(&mut self, side: Side, path: String, add: bool) {
        let Some(places) = self.places.clone() else {
            return;
        };
        if !places.store.writes_file() {
            let result = places.change_bookmark(side, &path, add);
            let mut shared = self.lock();
            report_bookmark(&mut shared.snapshot, &path, add, &result);
            shared.version += 1;
            return;
        }
        let shared = self.shared.clone();
        let notify = self.notify.clone();
        let _ = std::thread::Builder::new()
            .name(format!("{}-bookmark", crate::APP_NAME))
            .spawn(move || {
                let result = places.change_bookmark(side, &path, add);
                {
                    let mut shared = match shared.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    report_bookmark(&mut shared.snapshot, &path, add, &result);
                    shared.version += 1;
                }
                if let Some(notify) = notify {
                    notify();
                }
            });
    }

    /// Reads folder names for the path suggestions of a window without a task that lists the
    /// real disk (a failed window), on a thread of its own. Its remote pane has no folders.
    ///
    /// @param side the pane.
    /// @param folder the folder.
    fn real_disk_folder_names(&mut self, side: Side, folder: Folder) {
        if side == Side::Remote {
            let mut shared = self.lock();
            shared.snapshot.remote.add_folder_names(folder, None);
            shared.version += 1;
            return;
        }
        let shared = self.shared.clone();
        let notify = self.notify.clone();
        let _ = std::thread::Builder::new()
            .name(format!("{}-folder-names", crate::APP_NAME))
            .spawn(move || {
                let result = local_folder_names(&folder);
                {
                    let mut shared = match shared.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    report_folder_names(&mut shared.snapshot, Side::Local, folder, result);
                    shared.version += 1;
                }
                if let Some(notify) = notify {
                    notify();
                }
            });
    }

    /// Locks the snapshot, also after a panic elsewhere.
    ///
    /// @return the guard.
    fn lock(&self) -> MutexGuard<'_, Shared> {
        match self.shared.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// A copy of the current snapshot.
    ///
    /// @return the snapshot.
    pub fn snapshot(&self) -> SftpSnapshot {
        self.lock().snapshot.clone()
    }

    /// A copy of the snapshot when it changed since `seen`.
    ///
    /// @param seen the version the caller has; updated.
    /// @return the snapshot, or None when nothing changed.
    pub fn changed_since(&self, seen: &mut u64) -> Option<SftpSnapshot> {
        let shared = self.lock();
        if shared.version == *seen {
            return None;
        }
        *seen = shared.version;
        Some(shared.snapshot.clone())
    }

    /// Sends a command.
    ///
    /// @param command what to do.
    pub fn send(&mut self, command: SftpCommand) {
        if self.fake.is_some()
            && let SftpCommand::Bookmark { side, path, add } = command
        {
            self.fake_bookmark(side, path, add);
            return;
        }
        if self.fake.as_ref().is_some_and(fake::Fake::reads_real_disk)
            && let SftpCommand::ListFolders { side, folder } = command
        {
            self.real_disk_folder_names(side, folder);
            return;
        }
        if let Some(fake) = self.fake.as_mut() {
            let mut shared = match self.shared.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            fake.handle(&mut shared.snapshot, command);
            shared.version += 1;
            return;
        }
        if let Some(commands) = self.commands.as_ref() {
            // The task only ends when the handle is dropped, so a failed send changes nothing.
            let _ = commands.send(command);
        }
    }

    /// Changes the snapshot of a fixture window (design preview and tests).
    ///
    /// @param change what to change.
    pub fn edit_fixed(&mut self, change: impl FnOnce(&mut SftpSnapshot)) {
        if self.fake.is_none() {
            return;
        }
        let mut shared = self.lock();
        change(&mut shared.snapshot);
        shared.version += 1;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::fake::empty_snapshot;
    use crate::ssh::LogLevel;

    #[test]
    fn a_copy_of_the_snapshot_shares_the_log_until_a_line_is_added() {
        let mut snapshot = empty_snapshot("web-01", "web-01");
        snapshot.add_log(LogLevel::Info, "Connected");
        let published = snapshot.clone();
        assert!(Arc::ptr_eq(&published.log, &snapshot.log));
        snapshot.add_log(LogLevel::Info, "Listed /srv");
        assert_eq!(published.log.len(), 1);
        assert_eq!(snapshot.log.len(), 2);
        // Lines past the limit drop the oldest.
        for index in 0..super::MAX_LOG_LINES {
            snapshot.add_log(LogLevel::Info, &format!("line {index}"));
        }
        assert_eq!(snapshot.log.len(), super::MAX_LOG_LINES);
        assert_eq!(snapshot.log[0].text, "line 0");
    }
}
