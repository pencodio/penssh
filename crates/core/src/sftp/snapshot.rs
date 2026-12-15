//! What an SFTP window shows and what it can be told: folders, listings, the snapshot the window
//! reads each frame, and the commands the window sends.

use super::{
    Arc, BusyCounts, ChmodProgress, ClashAnswer, ConnectionState, Drive, EditAnswer,
    EditChangedQuestion, Entry, FileExistsQuestion, LogLevel, MAX_LOG_LINES, ModeChange, PathBuf,
    Plan, Prompt, PromptAnswer, QueueRow, QueueSummary, RowId, Scope,
};
use crate::archive::ArchiveTools;
use crate::paste::{ClashChoice, PasteItems};

/// One of the two panes of an SFTP window: this PC on the left, the server on the right.
/// The default is the local pane, the one active when a window opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Side {
    #[default]
    Local,
    Remote,
}

impl Side {
    /// Tells whether this is the local pane.
    ///
    /// @return true for [`Side::Local`].
    pub fn is_local(self) -> bool {
        self == Side::Local
    }
}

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
    /// The same folder again, listed on its own (the folder changed on disk, or an upload into
    /// it ended): like Refresh, but the view does not scroll to the cursor and the window may
    /// hold it while the user presses, drags or has a menu open.
    Changed,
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
    /// The server's tools for compress and extract (Milestone 12); [`ArchiveTools::Unknown`]
    /// until the probe answered.
    pub archive_tools: ArchiveTools,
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
            archive_tools: ArchiveTools::Unknown,
        }
    }

    /// One of the panes.
    ///
    /// @param side which pane.
    /// @return the pane.
    pub fn pane(&self, side: Side) -> &PaneSnapshot {
        match side {
            Side::Local => &self.local,
            Side::Remote => &self.remote,
        }
    }

    /// One of the panes, to change.
    ///
    /// @param side which pane.
    /// @return the pane.
    pub fn pane_mut(&mut self, side: Side) -> &mut PaneSnapshot {
        match side {
            Side::Local => &mut self.local,
            Side::Remote => &mut self.remote,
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
        side: Side,
        folder: Folder,
        kind: ListKind,
    },
    /// Read the folder names of a folder for the path suggestions (screen 2.14). The answer goes
    /// to [`PaneSnapshot::folder_names`]; the pane's folder, history, loading state and banner
    /// do not change.
    ListFolders { side: Side, folder: Folder },
    /// Make a folder, then list the folder again with it selected.
    NewFolder {
        side: Side,
        folder: Folder,
        name: String,
    },
    /// Rename an entry (never over another), then list the folder again.
    Rename {
        side: Side,
        folder: Folder,
        from: String,
        to: String,
    },
    /// Delete entries (local: to the Recycle Bin; remote: for good), then list again.
    Delete {
        side: Side,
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
    /// Add a line to the Log tab for something the app did outside core (a terminal opened
    /// from a pane). The text is never a secret.
    AddLog { level: LogLevel, text: String },
    /// Read the drive list again.
    Drives,
    /// Upload local files, folders and links (the local selection, rows dragged onto the
    /// remote pane, files dropped from Explorer, or local items pasted into the remote pane) to
    /// a remote folder.
    Upload {
        paths: Vec<PathBuf>,
        to: Folder,
        /// A pasted cut: each row's sources go to the Recycle Bin once it ended Done with no
        /// file failed or skipped.
        remove_sources: bool,
    },
    /// Download entries of a remote folder to a local folder.
    Download {
        from: Folder,
        names: Vec<String>,
        to: Folder,
        /// A pasted cut: each row's sources are deleted on the server once it ended Done with
        /// no file failed or skipped.
        remove_sources: bool,
    },
    /// Paste cut or copied items into a folder of their own pane (Milestone 13; build it with
    /// `paste::paste_command`, which turns a paste into the other pane into an Upload or a
    /// Download). A copy takes free names where names exist; a cut is a rename per item when it
    /// can be, otherwise a move job. Jobs are Queue rows with the copy or move icon. Items of
    /// the other pane are uploaded or downloaded as by `paste::paste_command`.
    Paste {
        /// The pane pasted into.
        side: Side,
        /// The folder the pane shows.
        to: Folder,
        items: PasteItems,
        /// The items were cut: their sources are removed once they arrived.
        cut: bool,
        /// What to do with names that exist in `to` (screen 2.20); items from `to` itself
        /// always take free names.
        clash: ClashChoice,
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
        side: Side,
        /// The folder as the path box shows it.
        path: String,
        /// True to add, false to remove.
        add: bool,
    },
    /// Pack the selected entries of a pane's folder into a new archive in that folder
    /// (screen 2.17): a queue row with the archive icon. The format comes from the archive's
    /// ending (`.zip` or `.tar.gz`).
    Compress {
        side: Side,
        folder: Folder,
        names: Vec<String>,
        /// The new archive's file name.
        archive: String,
    },
    /// Unpack selected archives of a pane's folder (Extract here, or screen 2.18): one queue
    /// row per archive. Files that exist are kept, never replaced.
    Extract {
        side: Side,
        folder: Folder,
        /// The selected archives.
        names: Vec<String>,
        /// None: into the pane's folder (Extract here). Some: into this folder for one archive,
        /// or into `<into>/<stem>` for each of several.
        into: Option<Folder>,
    },
}
