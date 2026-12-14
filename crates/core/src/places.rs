//! `%APPDATA%\penssh\places.toml`: the last local and remote folder of each host and the
//! bookmarked folders (docs/spec.md, Milestone 9, "Last folders and bookmarks").
//!
//! ```toml
//! # Written by PenSSH: folders only.
//! [local]
//! bookmarks = ['D:\Photos\2026']
//!
//! [hosts."profile/3f2a9c1e"]
//! last_remote = "/var/www/shop"
//! last_local = 'D:\Photos\2026'
//! bookmarks = ["/var/www/shop", "/var/log/nginx"]
//! ```
//!
//! The app makes one [`Places`] store at start and hands it to every window. The file is read
//! on a thread of its own; the SFTP windows read the lists from memory without waiting. Every
//! change re-reads the file and changes only the entry it is about (`[local]` or one host), so
//! several PenSSH processes do not undo each other's changes; a lock file next to it
//! (`places.toml.lock`) keeps two processes from writing at the same moment. A file that cannot
//! be read or parsed is never written over in that run. The changing calls block (they wait for
//! the first read and write the file), so they run off the UI thread.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::file_write::write_replacing;
use crate::sftp::Side;
use crate::ssh::plan::HostRef;

/// The most bookmarks one list (the local list, or a host's) keeps.
pub const MAX_BOOKMARKS: usize = 50;
/// Longer paths are never saved.
pub const MAX_PATH_CHARS: usize = 4096;
/// The first line of the file.
const FILE_HEADER: &str = "# Written by PenSSH: folders only.\n";
/// Why "Bookmark this folder" is off, and why adding failed, with a full list.
pub const FULL_TEXT: &str = "50 bookmarks at most. Remove one first.";
/// Why adding failed with a path that is too long.
pub const TOO_LONG_TEXT: &str = "The path is longer than 4096 characters.";

/// The places of the local pane, shared by every host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPlaces {
    #[serde(default)]
    pub bookmarks: Vec<String>,
}

/// The places of one host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostPlaces {
    /// The remote folder the host's last closed window showed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_remote: Option<String>,
    /// The local folder the host's last closed window showed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_local: Option<String>,
    /// The host's remote bookmarks, in the order they were added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<String>,
}

impl HostPlaces {
    /// Tells whether the entry holds nothing (it is then left out of the file).
    ///
    /// @return true without last folders and bookmarks.
    fn is_empty(&self) -> bool {
        self.last_remote.is_none() && self.last_local.is_none() && self.bookmarks.is_empty()
    }
}

/// Everything the file holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacesData {
    #[serde(default)]
    pub local: LocalPlaces,
    /// By host key: `profile/<id>` or `config/<name>` (see [`host_key`]).
    #[serde(default)]
    pub hosts: BTreeMap<String, HostPlaces>,
}

impl PlacesData {
    /// The bookmarks of a list.
    ///
    /// @param list the list.
    /// @return the bookmarks, in the order they were added.
    fn bookmarks(&self, list: &BookmarkList) -> &[String] {
        match list {
            BookmarkList::Local => &self.local.bookmarks,
            BookmarkList::Host(host) => self
                .hosts
                .get(host)
                .map_or(&[], |entry| entry.bookmarks.as_slice()),
        }
    }

    /// The bookmarks of a list, to change. A host entry is made when needed.
    ///
    /// @param list the list.
    /// @return the bookmarks.
    fn bookmarks_mut(&mut self, list: &BookmarkList) -> &mut Vec<String> {
        match list {
            BookmarkList::Local => &mut self.local.bookmarks,
            BookmarkList::Host(host) => &mut self.hosts.entry(host.clone()).or_default().bookmarks,
        }
    }

    /// Drops host entries that hold nothing.
    fn drop_empty_hosts(&mut self) {
        self.hosts.retain(|_, entry| !entry.is_empty());
    }

    /// Copies one entry from another copy of the file: `[local]`, or one host (which is
    /// removed when the other copy has none).
    ///
    /// @param from the other copy.
    /// @param entry the entry.
    fn take_entry(&mut self, from: &PlacesData, entry: &Entry) {
        match entry {
            Entry::Local => self.local = from.local.clone(),
            Entry::Host(host) => match from.hosts.get(host) {
                Some(places) => {
                    self.hosts.insert(host.clone(), places.clone());
                }
                None => {
                    self.hosts.remove(host);
                }
            },
        }
    }
}

/// One list of bookmarks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BookmarkList {
    /// The local pane's list, shared by every host.
    Local,
    /// A host's remote list, by host key.
    Host(String),
}

impl BookmarkList {
    /// The file entry the list lives in.
    ///
    /// @return the entry.
    fn entry(&self) -> Entry {
        match self {
            BookmarkList::Local => Entry::Local,
            BookmarkList::Host(host) => Entry::Host(host.clone()),
        }
    }

    /// Tells whether two paths of this list name the same folder: local paths ignore letter
    /// case (Windows), remote paths do not.
    ///
    /// @param first a path.
    /// @param second another path.
    /// @return true for the same folder.
    pub fn same_path(&self, first: &str, second: &str) -> bool {
        let side = match self {
            BookmarkList::Local => Side::Local,
            BookmarkList::Host(_) => Side::Remote,
        };
        same_folder(side, first, second)
    }
}

/// Tells whether two paths of a pane name the same folder: local paths ignore letter case
/// (Windows), remote paths do not.
///
/// @param side the pane the paths belong to.
/// @param first a path.
/// @param second another path.
/// @return true for the same folder.
pub fn same_folder(side: Side, first: &str, second: &str) -> bool {
    match side {
        Side::Local => first.to_lowercase() == second.to_lowercase(),
        Side::Remote => first == second,
    }
}

/// One entry of the file: what a change is about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Local,
    Host(String),
}

/// The last folders of a host, as the file has them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LastFolders {
    pub remote: Option<String>,
    pub local: Option<String>,
}

/// Why a change was not saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacesError {
    /// The list has [`MAX_BOOKMARKS`] bookmarks.
    Full,
    /// The path is longer than [`MAX_PATH_CHARS`].
    TooLong,
    /// The file could not be read or parsed (at start or now), so it is not written over.
    NotRead(String),
    /// Writing the file failed.
    Write(String),
}

impl PlacesError {
    /// The sentence for the banner or the Log.
    ///
    /// @return the reason.
    pub fn reason(&self) -> String {
        match self {
            PlacesError::Full => FULL_TEXT.to_owned(),
            PlacesError::TooLong => TOO_LONG_TEXT.to_owned(),
            PlacesError::NotRead(problem) => read_problem_text(problem),
            PlacesError::Write(reason) => reason.clone(),
        }
    }
}

/// The Log line of a file that could not be read.
///
/// @param problem why.
/// @return "Bookmarks and last folders could not be read: <problem>".
pub fn read_problem_text(problem: &str) -> String {
    format!("Bookmarks and last folders could not be read: {problem}")
}

/// The host key of a profile or config host: `profile/<id>` or `config/<name>`, the same as the
/// queue journals use.
///
/// @param host the profile or config host.
/// @return the key.
pub fn host_key(host: &HostRef) -> String {
    crate::transfer::journal::host_key(host)
}

/// What the store knows.
#[derive(Debug, Default)]
struct State {
    /// The first read of the file has ended.
    loaded: bool,
    /// Why the file could not be read at start; it is then never written in this run.
    problem: Option<String>,
    data: PlacesData,
    /// Hosts whose profile was deleted in this run: their windows that are still open save
    /// nothing for them any more.
    forgotten: std::collections::HashSet<String>,
}

/// The store's shared parts.
#[derive(Debug)]
struct Inner {
    /// The file, or None for a store in memory only (design preview, tests).
    path: Option<PathBuf>,
    state: Mutex<State>,
    /// Signalled when the first read ends.
    loaded: Condvar,
    /// Held while a change reads and writes the file, so changes of this process take turns.
    writing: Mutex<()>,
}

/// The one store of last folders and bookmarks of the app. Clones share it.
#[derive(Debug, Clone)]
pub struct Places {
    inner: Arc<Inner>,
}

/// Locks a mutex, also after a panic elsewhere.
///
/// @param mutex the mutex.
/// @return the guard.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl Places {
    /// The store of the app: reads the file on a thread of its own.
    ///
    /// @param path the file, or None when `APPDATA` is not set (nothing is then saved).
    /// @return the store; the calls that need the file's content wait for the read.
    pub fn open(path: Option<PathBuf>) -> Places {
        let places = Places {
            inner: Arc::new(Inner {
                path: path.clone(),
                state: Mutex::new(State::default()),
                loaded: Condvar::new(),
                writing: Mutex::new(()),
            }),
        };
        let Some(path) = path else {
            places.finish_load(Ok(PlacesData::default()));
            return places;
        };
        let reader = places.clone();
        let started = std::thread::Builder::new()
            .name(format!("{}-places", crate::APP_NAME))
            .spawn(move || reader.finish_load(read_locked(&path)));
        if let Err(error) = started {
            places.finish_load(Err(format!("the reading thread did not start: {error}.")));
        }
        places
    }

    /// A store in memory only, which never reads or writes a file (design preview, tests).
    ///
    /// @param data what it starts with.
    /// @return the store.
    pub fn in_memory(data: PlacesData) -> Places {
        let places = Places {
            inner: Arc::new(Inner {
                path: None,
                state: Mutex::new(State::default()),
                loaded: Condvar::new(),
                writing: Mutex::new(()),
            }),
        };
        places.finish_load(Ok(data));
        places
    }

    /// Ends the first read.
    ///
    /// @param read the file's content, or why it could not be read.
    fn finish_load(&self, read: Result<PlacesData, String>) {
        let mut state = lock(&self.inner.state);
        match read {
            Ok(data) => state.data = data,
            Err(problem) => state.problem = Some(problem),
        }
        state.loaded = true;
        drop(state);
        self.inner.loaded.notify_all();
    }

    /// Waits for the first read, then locks the state. Blocks.
    ///
    /// @return the guard.
    fn loaded_state(&self) -> MutexGuard<'_, State> {
        let mut state = lock(&self.inner.state);
        while !state.loaded {
            state = match self.inner.loaded.wait(state) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
        state
    }

    /// Tells whether changes go to a file (otherwise they stay in memory and never block).
    ///
    /// @return true for the app's store.
    pub fn writes_file(&self) -> bool {
        self.inner.path.is_some()
    }

    /// Why the file could not be read at start. Blocks until the first read ends.
    ///
    /// @return the reason, or None when it was read (or was missing).
    pub fn read_problem(&self) -> Option<String> {
        self.loaded_state().problem.clone()
    }

    /// The bookmarks of a list, from memory, without waiting: empty until the first read ends.
    ///
    /// @param list the list.
    /// @return the bookmarks, in the order they were added.
    pub fn bookmarks(&self, list: &BookmarkList) -> Vec<String> {
        lock(&self.inner.state).data.bookmarks(list).to_vec()
    }

    /// The last folders of a host. Blocks: it waits for the first read and reads the file again,
    /// so a folder another PenSSH saved since is found.
    ///
    /// @param host the host key.
    /// @return the folders, or none when the file holds none (or could not be read).
    pub fn last_folders(&self, host: &str) -> LastFolders {
        {
            // Changes of this process wait meanwhile, so the copy from the file never undoes
            // one that is being saved.
            let _writing = lock(&self.inner.writing);
            if let Some(path) = self.inner.path.as_deref()
                && self.read_problem().is_none()
                && let Ok(fresh) = read_file(path)
            {
                let mut state = self.loaded_state();
                state.data.take_entry(&fresh, &Entry::Host(host.to_owned()));
                state.data.take_entry(&fresh, &Entry::Local);
            }
        }
        let state = self.loaded_state();
        let entry = state.data.hosts.get(host);
        LastFolders {
            remote: entry.and_then(|entry| entry.last_remote.clone()),
            local: entry.and_then(|entry| entry.last_local.clone()),
        }
    }

    /// Adds a bookmark at the end of a list and saves it. Blocks.
    ///
    /// @param list the list.
    /// @param path the folder.
    /// @return true when it was added, false when the list has it already; or why not.
    pub fn add_bookmark(&self, list: &BookmarkList, path: &str) -> Result<bool, PlacesError> {
        if path.chars().count() > MAX_PATH_CHARS {
            return Err(PlacesError::TooLong);
        }
        if let BookmarkList::Host(host) = list
            && self.is_forgotten(host)
        {
            return Ok(false);
        }
        self.change(&list.entry(), |data| {
            let bookmarks = data.bookmarks_mut(list);
            if bookmarks.iter().any(|saved| list.same_path(saved, path)) {
                return Ok(false);
            }
            if bookmarks.len() >= MAX_BOOKMARKS {
                return Err(PlacesError::Full);
            }
            bookmarks.push(path.to_owned());
            Ok(true)
        })
    }

    /// Removes a bookmark from a list and saves it. Blocks.
    ///
    /// @param list the list.
    /// @param path the folder.
    /// @return true when it was removed, false when the list did not have it; or why not.
    pub fn remove_bookmark(&self, list: &BookmarkList, path: &str) -> Result<bool, PlacesError> {
        self.change(&list.entry(), |data| {
            let bookmarks = data.bookmarks_mut(list);
            let before = bookmarks.len();
            bookmarks.retain(|saved| !list.same_path(saved, path));
            let removed = bookmarks.len() != before;
            data.drop_empty_hosts();
            Ok(removed)
        })
    }

    /// Saves the last folders of a host (a window of it closes). Blocks.
    ///
    /// @param host the host key.
    /// @param remote the remote folder, or None to leave the saved one (the remote pane never
    ///   listed); a path over [`MAX_PATH_CHARS`] also leaves it.
    /// @param local the local folder, or None to leave the saved one.
    /// @return why it was not saved.
    pub fn save_last_folders(
        &self,
        host: &str,
        remote: Option<&str>,
        local: Option<&str>,
    ) -> Result<(), PlacesError> {
        let remote = remote.filter(|path| path.chars().count() <= MAX_PATH_CHARS);
        let local = local.filter(|path| path.chars().count() <= MAX_PATH_CHARS);
        // A window of a deleted profile does not bring its entry back.
        if (remote.is_none() && local.is_none()) || self.is_forgotten(host) {
            return Ok(());
        }
        self.change(&Entry::Host(host.to_owned()), |data| {
            let entry = data.hosts.entry(host.to_owned()).or_default();
            let mut changed = false;
            if let Some(remote) = remote
                && entry.last_remote.as_deref() != Some(remote)
            {
                entry.last_remote = Some(remote.to_owned());
                changed = true;
            }
            if let Some(local) = local
                && entry.last_local.as_deref() != Some(local)
            {
                entry.last_local = Some(local.to_owned());
                changed = true;
            }
            Ok(changed)
        })
        .map(|_| ())
    }

    /// Removes a host's entry (its profile was deleted). Blocks.
    ///
    /// @param host the host key.
    /// @return why it was not saved.
    pub fn forget_host(&self, host: &str) -> Result<(), PlacesError> {
        lock(&self.inner.state).forgotten.insert(host.to_owned());
        self.change(&Entry::Host(host.to_owned()), |data| {
            Ok(data.hosts.remove(host).is_some())
        })
        .map(|_| ())
    }

    /// Tells whether a host's profile was deleted in this run.
    ///
    /// @param host the host key.
    /// @return true after [`Places::forget_host`] for it.
    fn is_forgotten(&self, host: &str) -> bool {
        lock(&self.inner.state).forgotten.contains(host)
    }

    /// Removes a host's entry on a thread of its own (a profile is deleted from the UI). A
    /// failure is not reported: the entry only holds folders.
    ///
    /// @param host the host key.
    pub fn forget_host_in_background(&self, host: String) {
        // At once, so a window of the host that closes before the thread runs saves nothing.
        lock(&self.inner.state).forgotten.insert(host.clone());
        if !self.writes_file() {
            let _ = self.forget_host(&host);
            return;
        }
        let places = self.clone();
        let _ = std::thread::Builder::new()
            .name(format!("{}-places-forget", crate::APP_NAME))
            .spawn(move || places.forget_host(&host));
    }

    /// Changes one entry: reads the file again, changes the entry there, writes the file when
    /// it changed, and takes the entry as written into memory. Without a file only memory
    /// changes. Blocks.
    ///
    /// @param entry the entry the change is about.
    /// @param edit the change; true when it changed something, or why it cannot be made.
    /// @return what `edit` returned, or why the file was not written.
    fn change(
        &self,
        entry: &Entry,
        edit: impl FnOnce(&mut PlacesData) -> Result<bool, PlacesError>,
    ) -> Result<bool, PlacesError> {
        let _writing = lock(&self.inner.writing);
        if let Some(problem) = self.read_problem() {
            return Err(PlacesError::NotRead(problem));
        }
        let Some(path) = self.inner.path.as_deref() else {
            let mut state = self.loaded_state();
            let changed = edit(&mut state.data)?;
            state.data.drop_empty_hosts();
            return Ok(changed);
        };
        let _file_lock = FileLock::take(path).map_err(PlacesError::Write)?;
        let mut fresh = read_file(path).map_err(PlacesError::NotRead)?;
        let changed = edit(&mut fresh)?;
        fresh.drop_empty_hosts();
        if changed {
            write_replacing(path, &to_text(&fresh)?)
                .map_err(|error| PlacesError::Write(crate::errors::io_text(&error)))?;
        }
        self.loaded_state().data.take_entry(&fresh, entry);
        Ok(changed)
    }
}

/// The lock file of a change, held while the file is read and written, so two PenSSH processes
/// take turns. Unlocked when dropped.
struct FileLock {
    _file: std::fs::File,
}

impl FileLock {
    /// Takes the lock, waiting while another process holds it.
    ///
    /// @param path the places file; the lock is `<path>.lock`.
    /// @return the lock, or why it could not be taken.
    fn take(path: &Path) -> Result<FileLock, String> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|error| crate::errors::io_text(&error))?;
        }
        let mut name = path.as_os_str().to_owned();
        name.push(".lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(PathBuf::from(name))
            .map_err(|error| crate::errors::io_text(&error))?;
        file.lock()
            .map_err(|error| crate::errors::io_text(&error))?;
        Ok(FileLock { _file: file })
    }
}

/// How often a read that the system refused is tried before it counts as failed.
const READ_TRIES: u32 = 10;
/// The wait between two tries.
const READ_RETRY_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

/// Reads the file. A missing file is empty, not an error. A read the system refuses (another
/// program has the file open for a moment) is tried again for half a second; a file that does
/// not parse is not.
///
/// @param path the file.
/// @return its content, or why it could not be read.
fn read_file(path: &Path) -> Result<PlacesData, String> {
    let mut tries = 0;
    loop {
        tries += 1;
        match std::fs::read_to_string(path) {
            Ok(text) => {
                return from_text(&text).map_err(|reason| format!("{}: {reason}", path.display()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(PlacesData::default());
            }
            Err(_) if tries < READ_TRIES => std::thread::sleep(READ_RETRY_WAIT),
            Err(error) => {
                return Err(format!(
                    "{}: {}",
                    path.display(),
                    crate::errors::io_text(&error)
                ));
            }
        }
    }
}

/// Reads the file at start, holding the lock file so a write of another PenSSH is not met half
/// way. Without the lock (a folder that cannot be written) it reads anyway.
///
/// @param path the file.
/// @return its content, or why it could not be read.
fn read_locked(path: &Path) -> Result<PlacesData, String> {
    let _file_lock = FileLock::take(path).ok();
    read_file(path)
}

/// Reads the file's text.
///
/// @param text the TOML text.
/// @return the content, or why it cannot be read.
pub fn from_text(text: &str) -> Result<PlacesData, String> {
    toml::from_str(text).map_err(|error: toml::de::Error| error.message().trim().to_owned())
}

/// Writes the content as the file's text, with its first line.
///
/// @param data the content.
/// @return the TOML text, or why it cannot be written.
pub fn to_text(data: &PlacesData) -> Result<String, PlacesError> {
    let body = toml::to_string(data).map_err(|error| PlacesError::Write(error.to_string()))?;
    Ok(format!("{FILE_HEADER}{body}"))
}

#[cfg(test)]
mod tests;
