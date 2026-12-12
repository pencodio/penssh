//! The SFTP windows' work in core (docs/spec.md, Milestone 6): each window has an [`SftpHandle`]
//! with a shared [`SftpSnapshot`] (connection state, both pane listings, prompts, the Log) and
//! sends [`SftpCommand`]s. The connection, the remote and the local folders run as one task on
//! the engine thread (`task.rs`); the UI never waits on the network or the disk.
//!
//! Previews and UI tests use [`SftpHandle::fixtures`], which answers from
//! `crate::fixtures` at once and changes only its copy in memory (`fake.rs`).

pub mod completion;
mod fake;
pub mod link;
pub mod permissions;
pub mod remote;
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

/// The most Log lines a window keeps.
pub const MAX_LOG_LINES: usize = 1000;

/// A folder of one of the panes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Folder {
    /// "D:" for the local pane; empty for the remote pane.
    pub drive: String,
    /// The path parts after the drive or after `/`.
    pub parts: Vec<String>,
}

impl Folder {
    /// A local folder.
    ///
    /// @param drive "D:".
    /// @param parts the path parts.
    /// @return the folder.
    pub fn local(drive: &str, parts: Vec<String>) -> Folder {
        Folder {
            drive: drive.to_owned(),
            parts,
        }
    }

    /// A remote folder.
    ///
    /// @param parts the path parts after `/`.
    /// @return the folder.
    pub fn remote(parts: Vec<String>) -> Folder {
        Folder {
            drive: String::new(),
            parts,
        }
    }

    /// Reads a remote path: `/var/www` → ["var", "www"].
    ///
    /// @param path an absolute path.
    /// @return the folder.
    pub fn from_remote_path(path: &str) -> Folder {
        Folder::remote(
            path.split('/')
                .filter(|part| !part.is_empty() && *part != ".")
                .map(str::to_owned)
                .collect(),
        )
    }

    /// Reads a local path: `C:\Users\me` → C: ["Users", "me"].
    ///
    /// @param path an absolute path with a drive letter.
    /// @return the folder, or None without a drive letter.
    pub fn from_local_path(path: &std::path::Path) -> Option<Folder> {
        let text = path.to_string_lossy().replace('/', "\\");
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => Some(Folder::local(
                &format!("{}:", letter.to_ascii_uppercase()),
                text.get(2..)
                    .unwrap_or("")
                    .split('\\')
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned)
                    .collect(),
            )),
            _ => None,
        }
    }

    /// Tells whether this is a local folder.
    ///
    /// @return true with a drive.
    pub fn is_local(&self) -> bool {
        !self.drive.is_empty()
    }

    /// The folder as the path box shows it: "D:\Photos\2026" or "/var/www/shop".
    ///
    /// @return the text.
    pub fn text(&self) -> String {
        if self.is_local() {
            format!("{}\\{}", self.drive, self.parts.join("\\"))
        } else {
            format!("/{}", self.parts.join("/"))
        }
    }

    /// The full path of an entry in this folder.
    ///
    /// @param name the entry name.
    /// @return the path text.
    pub fn path_of(&self, name: &str) -> String {
        let folder = self.text();
        let separator = if self.is_local() { '\\' } else { '/' };
        if folder.ends_with(separator) {
            format!("{folder}{name}")
        } else {
            format!("{folder}{separator}{name}")
        }
    }

    /// The local path, for `std::fs`.
    ///
    /// @return the path.
    pub fn local_path(&self) -> PathBuf {
        PathBuf::from(self.text())
    }
}

/// Why a listing was asked for, which the pane needs for its Back history and selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    /// Opening a folder: Back can return to the one before.
    Open,
    /// Going Back: nothing is added to the history.
    Back,
    /// The same folder again (Refresh, after an operation, after reconnecting): the selection
    /// is kept by name.
    Refresh,
}

/// A folder listing, handed over in one piece.
#[derive(Debug, Clone)]
pub struct Listing {
    /// Counts the listings of the pane; a higher number is newer.
    pub serial: u64,
    pub folder: Folder,
    pub entries: Arc<Vec<Entry>>,
    pub kind: ListKind,
    /// An entry to select (a new folder, a renamed entry).
    pub select: Option<String>,
}

/// One pane as core sees it.
#[derive(Debug, Clone, Default)]
pub struct PaneSnapshot {
    /// The newest listing.
    pub listing: Option<Listing>,
    /// A listing was asked for and has not arrived.
    pub loading: bool,
    /// The start folder being tried while the pane has none (the window opens, or reconnects):
    /// the address bar shows it until a listing arrives. None otherwise, also once the user asks
    /// for another folder.
    pub opening: Option<Folder>,
    /// A delete or a permissions change runs (the footer spinner).
    pub busy: bool,
    /// The answers to [`SftpCommand::ListFolders`] for the path suggestions (screen 2.14),
    /// oldest first, at most [`MAX_FOLDER_NAMES`].
    pub folder_names: Vec<FolderNames>,
    /// Counts the listings of the pane that ended without a listing (the folder did not open):
    /// the address bar then shows the pane's folder again instead of the one asked for.
    pub failed_lists: u64,
    /// The home folder that `~` names in a typed path: the Windows user folder, or the login
    /// folder once connected. None while unknown.
    pub home: Option<Folder>,
}

impl PaneSnapshot {
    /// Adds an answer for the path suggestions, dropping the oldest past the limit.
    ///
    /// @param folder the folder that was asked for, as asked.
    /// @param names its folder names, or None when it could not be read.
    pub fn add_folder_names(&mut self, folder: Folder, names: Option<Vec<String>>) {
        let serial = self.folder_names.last().map_or(1, |last| last.serial + 1);
        self.folder_names.push(FolderNames {
            serial,
            folder,
            names: names.map(Arc::new),
        });
        if self.folder_names.len() > MAX_FOLDER_NAMES {
            let extra = self.folder_names.len() - MAX_FOLDER_NAMES;
            self.folder_names.drain(..extra);
        }
    }
}

/// The most answers for the path suggestions a pane snapshot keeps.
pub const MAX_FOLDER_NAMES: usize = 16;

/// The folder names of one folder, for the path suggestions (screen 2.14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderNames {
    /// Counts the answers of the pane; a higher number is newer.
    pub serial: u64,
    /// The folder as it was asked for.
    pub folder: Folder,
    /// Its folders and links to folders, sorted by name ignoring case; None when it could not be
    /// read (or the window can never connect: a window that could not start).
    pub names: Option<Arc<Vec<String>>>,
}

/// The red error banner (screen 2.1e).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorBanner {
    /// "Could not delete config.php."
    pub title: String,
    pub reason: String,
}

/// A question shown over the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPrompt {
    /// Sent back with the answer, so a late answer to an older question is ignored.
    pub serial: u64,
    pub prompt: Prompt,
}

/// One Log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// "14:30:02".
    pub time: String,
    pub level: LogLevel,
    pub text: String,
}

/// Everything an SFTP window shows.
#[derive(Debug, Clone)]
pub struct SftpSnapshot {
    /// The profile or host name.
    pub title: String,
    /// `user@host:port` of the destination.
    pub address: String,
    /// The first jump host, for "Connecting … via bastion".
    pub via: Option<String>,
    pub connection: ConnectionState,
    pub prompt: Option<OpenPrompt>,
    pub local: PaneSnapshot,
    pub remote: PaneSnapshot,
    pub error: Option<ErrorBanner>,
    /// The Log tab's lines (shared, so a copy of the snapshot does not copy them).
    pub log: Arc<Vec<LogEntry>>,
    /// The drives of the drive list.
    pub drives: Vec<Drive>,
    /// The Queue tab's rows in order (shared, so a copy of the snapshot does not copy them).
    pub queue: Arc<Vec<QueueRow>>,
    /// The summary next to the Queue tab; None while the queue is empty.
    pub queue_summary: Option<QueueSummary>,
    /// The open file-exists question (screen 2.2).
    pub file_exists: Option<FileExistsQuestion>,
    /// The open "changed on the server" question of an opened file (screen 2.2b).
    pub edit_changed: Option<EditChangedQuestion>,
    /// What closing the window would stop (screens 2.10 and 1.5).
    pub busy: BusyCounts,
    /// Rows taken back from an earlier journal and not resumed yet (the banner of 2.1h).
    pub restored: usize,
    /// The permissions change that runs (screen 2.12c); None when none does. While one runs,
    /// "Permissions…" is off.
    pub permissions: Option<ChmodProgress>,
}

impl SftpSnapshot {
    /// An empty snapshot for a window that starts connecting.
    ///
    /// @param plan what the window connects to.
    /// @return the snapshot.
    pub fn starting(plan: &Plan) -> SftpSnapshot {
        SftpSnapshot {
            title: plan.title.clone(),
            address: plan
                .destination()
                .map(crate::ssh::plan::Hop::address)
                .unwrap_or_default(),
            via: plan.first_jump().map(str::to_owned),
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
            busy: BusyCounts::default(),
            restored: 0,
            permissions: None,
        }
    }

    /// One of the panes.
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    pub fn pane(&self, local: bool) -> &PaneSnapshot {
        if local { &self.local } else { &self.remote }
    }

    /// One of the panes, to change.
    ///
    /// @param local true for the local pane.
    /// @return the pane.
    pub fn pane_mut(&mut self, local: bool) -> &mut PaneSnapshot {
        if local {
            &mut self.local
        } else {
            &mut self.remote
        }
    }

    /// Adds a Log line with the current time, dropping the oldest past the limit.
    ///
    /// @param level how serious it is.
    /// @param text the line; never a secret.
    pub fn add_log(&mut self, level: LogLevel, text: &str) {
        // Copies the lines only when a published snapshot still shares them.
        let log = Arc::make_mut(&mut self.log);
        log.push(LogEntry {
            time: crate::time::local_time_of_day(),
            level,
            text: text.to_owned(),
        });
        if log.len() > MAX_LOG_LINES {
            let extra = log.len() - MAX_LOG_LINES;
            log.drain(..extra);
        }
    }

    /// Shows the error banner and logs it.
    ///
    /// @param title "Could not delete config.php."
    /// @param reason the sentence.
    pub fn show_error(&mut self, title: &str, reason: &str) {
        self.add_log(LogLevel::Error, &format!("{title} {reason}"));
        self.error = Some(ErrorBanner {
            title: title.to_owned(),
            reason: reason.to_owned(),
        });
    }
}

/// What the window asks core to do.
#[derive(Debug, Clone)]
pub enum SftpCommand {
    /// List a folder of a pane.
    List {
        local: bool,
        folder: Folder,
        kind: ListKind,
    },
    /// Read the folder names of a folder for the path suggestions (screen 2.14). The answer goes
    /// to [`PaneSnapshot::folder_names`]; the pane's folder, history, loading state and banner
    /// do not change.
    ListFolders { local: bool, folder: Folder },
    /// Make a folder, then list the folder again with it selected.
    NewFolder {
        local: bool,
        folder: Folder,
        name: String,
    },
    /// Rename an entry (never over another), then list the folder again.
    Rename {
        local: bool,
        folder: Folder,
        from: String,
        to: String,
    },
    /// Delete entries (local: to the Recycle Bin; remote: for good), then list again.
    Delete {
        local: bool,
        folder: Folder,
        names: Vec<String>,
    },
    /// Change the permissions of remote entries (screens 2.12, 2.12b), then list the remote
    /// folder again. Ignored while another change of the window runs.
    ChangePermissions {
        folder: Folder,
        names: Vec<String>,
        change: ModeChange,
        /// None: only the selected entries; Some: also everything inside the selected folders.
        recursive: Option<Scope>,
    },
    /// Answer the open prompt.
    Answer { serial: u64, answer: PromptAnswer },
    /// Retry (2.1d), Reconnect (2.5) or Reconnect now (2.5b).
    Reconnect,
    /// Stop (2.5b).
    StopReconnecting,
    /// Empty the Log tab.
    ClearLog,
    /// Close the error banner.
    DismissError,
    /// Show an error found by the window itself (a check before a command).
    ReportError { title: String, reason: String },
    /// Read the drive list again.
    Drives,
    /// Upload local files, folders and links (the local selection, rows dragged onto the
    /// remote pane, or files dropped from Explorer) to a remote folder.
    Upload { paths: Vec<PathBuf>, to: Folder },
    /// Download entries of a remote folder to a local folder.
    Download {
        from: Folder,
        names: Vec<String>,
        to: Folder,
    },
    /// Cancel a queue row (also Cancel upload / Cancel download in the file-exists dialog):
    /// its work stops and its part files are deleted.
    CancelRow { row: RowId },
    /// Pause a queue row (screen 2.1g): its files stop and keep their part files.
    PauseRow { row: RowId },
    /// Resume a paused queue row: it goes back to Waiting at its place.
    ResumeRow { row: RowId },
    /// Pause all (the Queue tab's header).
    PauseAll,
    /// Resume all (the Queue tab's header, and the banner of 2.1h).
    ResumeAll,
    /// Discard (2.1h, after its confirmation): removes the rows taken back from an earlier
    /// journal that were not resumed, and deletes their part files.
    DiscardRestored,
    /// Cut the connection as if the network dropped it (real-server tests of resuming; the app
    /// never sends it; only with the `test-hooks` feature).
    #[cfg(feature = "test-hooks")]
    DropConnectionForTests,
    /// Retry a failed queue row.
    RetryRow { row: RowId },
    /// Retry failed (the Queue tab's header).
    RetryFailed,
    /// Clear finished (the Queue tab's header).
    ClearFinished,
    /// Answer the open file-exists question.
    AnswerFileExists {
        serial: u64,
        answer: ClashAnswer,
        /// "Do the same for the other files that already exist".
        same_for_others: bool,
    },
    /// Open a local file with its Windows app (Open, Enter, double-click in the local pane).
    OpenLocal { path: PathBuf },
    /// Open a remote file for editing: download it to a temp copy, open the copy with its
    /// Windows app and upload its saves. A path opened already opens its copy again.
    OpenRemote { folder: Folder, name: String },
    /// Stop on an Editing row: ends the watch, removes the row and deletes the copy.
    StopEditing { row: RowId },
    /// Answer the open "changed on the server" question.
    AnswerEditChanged { serial: u64, answer: EditAnswer },
    /// Bookmark a folder of a pane, or remove its bookmark (screen 2.13, Ctrl+D). The Log says
    /// "Bookmarked <path>" or "Removed the bookmark <path>"; a failure shows the error banner.
    Bookmark {
        local: bool,
        /// The folder as the path box shows it.
        path: String,
        /// True to add, false to remove.
        add: bool,
    },
}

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
    /// @param local true for the local pane.
    /// @return the list, or None for the remote pane of a window without a host key.
    pub fn list(&self, local: bool) -> Option<BookmarkList> {
        if local {
            Some(BookmarkList::Local)
        } else {
            self.host.clone().map(BookmarkList::Host)
        }
    }

    /// Adds or removes a bookmark. Blocks when the store writes a file.
    ///
    /// @param local the pane.
    /// @param path the folder.
    /// @param add true to add.
    /// @return true when the list changed; or why not.
    pub fn change_bookmark(&self, local: bool, path: &str, add: bool) -> Result<bool, PlacesError> {
        let Some(list) = self.list(local) else {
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
/// @param local the pane.
/// @param folder the folder that was asked for.
/// @param result its folder names, or why it could not be read.
pub(crate) fn report_folder_names(
    snapshot: &mut SftpSnapshot,
    local: bool,
    folder: Folder,
    result: Result<Vec<String>, String>,
) {
    match result {
        Ok(names) => snapshot
            .pane_mut(local)
            .add_folder_names(folder, Some(names)),
        Err(reason) => {
            snapshot.add_log(
                LogLevel::Info,
                &format!("Could not read {} for suggestions: {reason}", folder.text()),
            );
            snapshot.pane_mut(local).add_folder_names(folder, None);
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
    /// @param local true for the local pane.
    /// @return the bookmarks in the order they were added, or None when the window keeps none
    ///   for that pane.
    pub fn bookmarks(&self, local: bool) -> Option<Vec<String>> {
        let places = self.places.as_ref()?;
        let list = places.list(local)?;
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
    /// @param local the pane.
    /// @param path the folder.
    /// @param add true to add.
    fn fake_bookmark(&mut self, local: bool, path: String, add: bool) {
        let Some(places) = self.places.clone() else {
            return;
        };
        if !places.store.writes_file() {
            let result = places.change_bookmark(local, &path, add);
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
                let result = places.change_bookmark(local, &path, add);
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
    /// @param local the pane.
    /// @param folder the folder.
    fn real_disk_folder_names(&mut self, local: bool, folder: Folder) {
        if !local {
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
                    report_folder_names(&mut shared.snapshot, true, folder, result);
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
            && let SftpCommand::Bookmark { local, path, add } = command
        {
            self.fake_bookmark(local, path, add);
            return;
        }
        if self.fake.as_ref().is_some_and(fake::Fake::reads_real_disk)
            && let SftpCommand::ListFolders { local, folder } = command
        {
            self.real_disk_folder_names(local, folder);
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
