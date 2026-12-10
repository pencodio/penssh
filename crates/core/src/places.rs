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
        same_folder(matches!(self, BookmarkList::Local), first, second)
    }
}

/// Tells whether two paths of a pane name the same folder: local paths ignore letter case
/// (Windows), remote paths do not.
///
/// @param local true for local paths.
/// @param first a path.
/// @param second another path.
/// @return true for the same folder.
pub fn same_folder(local: bool, first: &str, second: &str) -> bool {
    if local {
        first.to_lowercase() == second.to_lowercase()
    } else {
        first == second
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
mod tests {
    use super::{
        BookmarkList, LastFolders, MAX_BOOKMARKS, MAX_PATH_CHARS, Places, PlacesData, PlacesError,
        from_text, host_key, to_text,
    };
    use crate::ssh::plan::HostRef;
    use std::path::PathBuf;

    /// A fresh folder under the system temp folder, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!(
                "penssh-places-test-{}",
                crate::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&path).unwrap();
            Folder(path)
        }

        fn file(&self) -> PathBuf {
            self.0.join("places.toml")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn host(name: &str) -> BookmarkList {
        BookmarkList::Host(name.to_owned())
    }

    const EXAMPLE: &str = r#"# Written by PenSSH: folders only.
[local]
bookmarks = ['D:\Photos\2026']

[hosts."profile/3f2a9c1e"]
last_remote = "/var/www/shop"
last_local = 'D:\Photos\2026'
bookmarks = ["/var/www/shop", "/var/log/nginx"]
"#;

    #[test]
    fn the_example_of_the_spec_reads_and_writes_back() {
        let data = from_text(EXAMPLE).unwrap();
        assert_eq!(data.local.bookmarks, vec![r"D:\Photos\2026".to_owned()]);
        let entry = data.hosts.get("profile/3f2a9c1e").unwrap();
        assert_eq!(entry.last_remote.as_deref(), Some("/var/www/shop"));
        assert_eq!(entry.last_local.as_deref(), Some(r"D:\Photos\2026"));
        assert_eq!(entry.bookmarks, vec!["/var/www/shop", "/var/log/nginx"]);
        let text = to_text(&data).unwrap();
        assert!(text.starts_with("# Written by PenSSH: folders only.\n"));
        assert!(text.contains("[hosts.\"profile/3f2a9c1e\"]"));
        assert_eq!(from_text(&text).unwrap(), data);
        // Missing parts are empty, unknown keys are ignored.
        assert_eq!(
            from_text("[hosts.\"config/x\"]\nother = 1\n")
                .unwrap()
                .hosts
                .get("config/x"),
            Some(&super::HostPlaces::default())
        );
        assert!(from_text("[local]\nbookmarks = 3\n").is_err());
    }

    #[test]
    fn host_keys_name_profiles_and_config_hosts() {
        assert_eq!(
            host_key(&HostRef::Profile("3f2a9c1e".to_owned())),
            "profile/3f2a9c1e"
        );
        assert_eq!(
            host_key(&HostRef::ConfigHost("web".to_owned())),
            "config/web"
        );
    }

    #[test]
    fn a_missing_file_is_empty_and_changes_create_it() {
        let folder = Folder::new();
        let places = Places::open(Some(folder.file()));
        assert_eq!(places.read_problem(), None);
        assert_eq!(places.last_folders("profile/a"), LastFolders::default());
        assert_eq!(places.add_bookmark(&host("profile/a"), "/srv"), Ok(true));
        assert_eq!(
            places.add_bookmark(&BookmarkList::Local, r"D:\Photos"),
            Ok(true)
        );
        places
            .save_last_folders("profile/a", Some("/var/www"), Some(r"C:\Users\me"))
            .unwrap();
        let text = std::fs::read_to_string(folder.file()).unwrap();
        let data = from_text(&text).unwrap();
        assert_eq!(data.local.bookmarks, vec![r"D:\Photos".to_owned()]);
        let entry = data.hosts.get("profile/a").unwrap();
        assert_eq!(entry.bookmarks, vec!["/srv".to_owned()]);
        assert_eq!(entry.last_remote.as_deref(), Some("/var/www"));
        assert_eq!(entry.last_local.as_deref(), Some(r"C:\Users\me"));
        // A store opened later finds all of it.
        let again = Places::open(Some(folder.file()));
        assert_eq!(
            again.last_folders("profile/a"),
            LastFolders {
                remote: Some("/var/www".to_owned()),
                local: Some(r"C:\Users\me".to_owned()),
            }
        );
        assert_eq!(again.bookmarks(&host("profile/a")), vec!["/srv"]);
    }

    #[test]
    fn bookmarks_keep_their_order_and_are_removed() {
        let places = Places::in_memory(PlacesData::default());
        let list = host("config/web");
        for path in ["/b", "/a", "/c"] {
            assert_eq!(places.add_bookmark(&list, path), Ok(true));
        }
        // The same folder twice is one bookmark.
        assert_eq!(places.add_bookmark(&list, "/a"), Ok(false));
        assert_eq!(places.bookmarks(&list), vec!["/b", "/a", "/c"]);
        assert_eq!(places.remove_bookmark(&list, "/a"), Ok(true));
        assert_eq!(places.remove_bookmark(&list, "/a"), Ok(false));
        assert_eq!(places.bookmarks(&list), vec!["/b", "/c"]);
        // Remote paths keep their case; local paths ignore it.
        assert_eq!(places.add_bookmark(&list, "/B"), Ok(true));
        assert_eq!(
            places.add_bookmark(&BookmarkList::Local, r"D:\Photos"),
            Ok(true)
        );
        assert_eq!(
            places.add_bookmark(&BookmarkList::Local, r"d:\photos"),
            Ok(false)
        );
        assert_eq!(
            places.remove_bookmark(&BookmarkList::Local, r"D:\PHOTOS"),
            Ok(true)
        );
        assert!(places.bookmarks(&BookmarkList::Local).is_empty());
        // Another host has its own list.
        assert!(places.bookmarks(&host("config/other")).is_empty());
    }

    #[test]
    fn a_list_keeps_fifty_bookmarks_and_no_long_paths() {
        let places = Places::in_memory(PlacesData::default());
        let list = host("profile/a");
        for index in 0..MAX_BOOKMARKS {
            assert_eq!(places.add_bookmark(&list, &format!("/f{index}")), Ok(true));
        }
        assert_eq!(
            places.add_bookmark(&list, "/one-more"),
            Err(PlacesError::Full)
        );
        assert_eq!(places.bookmarks(&list).len(), MAX_BOOKMARKS);
        assert_eq!(
            PlacesError::Full.reason(),
            "50 bookmarks at most. Remove one first."
        );
        // After removing one there is room again.
        assert_eq!(places.remove_bookmark(&list, "/f0"), Ok(true));
        assert_eq!(places.add_bookmark(&list, "/one-more"), Ok(true));

        let long = format!("/{}", "a".repeat(MAX_PATH_CHARS));
        assert_eq!(
            places.add_bookmark(&BookmarkList::Local, &long),
            Err(PlacesError::TooLong)
        );
        // A long last folder is not saved; the other one is.
        places
            .save_last_folders("profile/a", Some(&long), Some(r"C:\x"))
            .unwrap();
        assert_eq!(
            places.last_folders("profile/a"),
            LastFolders {
                remote: None,
                local: Some(r"C:\x".to_owned()),
            }
        );
    }

    #[test]
    fn a_remote_pane_that_never_listed_keeps_the_saved_folder() {
        let places = Places::in_memory(PlacesData::default());
        places
            .save_last_folders("profile/a", Some("/var/www"), Some(r"C:\a"))
            .unwrap();
        places
            .save_last_folders("profile/a", None, Some(r"C:\b"))
            .unwrap();
        assert_eq!(
            places.last_folders("profile/a"),
            LastFolders {
                remote: Some("/var/www".to_owned()),
                local: Some(r"C:\b".to_owned()),
            }
        );
    }

    #[test]
    fn two_writers_change_only_their_own_entries() {
        let folder = Folder::new();
        std::fs::write(folder.file(), EXAMPLE).unwrap();
        // Two PenSSH processes read the same file at start.
        let first = Places::open(Some(folder.file()));
        let second = Places::open(Some(folder.file()));
        assert_eq!(first.read_problem(), None);
        assert_eq!(second.read_problem(), None);
        first
            .add_bookmark(&host("profile/3f2a9c1e"), "/home/deploy")
            .unwrap();
        // The second one never saw that bookmark; its change of [local] keeps it.
        second
            .add_bookmark(&BookmarkList::Local, r"E:\Work")
            .unwrap();
        second
            .save_last_folders("config/web", Some("/srv"), None)
            .unwrap();
        let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
        assert_eq!(
            data.local.bookmarks,
            vec![r"D:\Photos\2026".to_owned(), r"E:\Work".to_owned()]
        );
        assert_eq!(
            data.hosts.get("profile/3f2a9c1e").unwrap().bookmarks,
            vec!["/var/www/shop", "/var/log/nginx", "/home/deploy"]
        );
        assert_eq!(
            data.hosts.get("config/web").unwrap().last_remote.as_deref(),
            Some("/srv")
        );
        // A change of the same host by the second process starts from the file, so the
        // first one's bookmark stays too.
        second
            .remove_bookmark(&host("profile/3f2a9c1e"), "/var/log/nginx")
            .unwrap();
        assert_eq!(
            second.bookmarks(&host("profile/3f2a9c1e")),
            vec!["/var/www/shop", "/home/deploy"]
        );
    }

    #[test]
    fn windows_of_one_process_writing_at_once_lose_nothing() {
        let folder = Folder::new();
        let places = Places::open(Some(folder.file()));
        let threads: Vec<_> = (0..8)
            .map(|index| {
                let places = places.clone();
                std::thread::spawn(move || {
                    let list = if index % 2 == 0 {
                        BookmarkList::Local
                    } else {
                        BookmarkList::Host(format!("profile/{index}"))
                    };
                    places.add_bookmark(&list, &format!(r"C:\f{index}"))
                })
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap(), Ok(true));
        }
        let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
        assert_eq!(data.local.bookmarks.len(), 4);
        assert_eq!(data.hosts.len(), 4);
    }

    #[test]
    fn a_broken_file_is_never_written_over() {
        let folder = Folder::new();
        let broken = "[local]\nbookmarks = [\"D:\\\\a\"\n";
        std::fs::write(folder.file(), broken).unwrap();
        let places = Places::open(Some(folder.file()));
        let problem = places.read_problem().expect("the file is broken");
        assert!(problem.contains("places.toml"), "{problem}");
        // The window works without it.
        assert!(places.bookmarks(&BookmarkList::Local).is_empty());
        assert_eq!(places.last_folders("profile/a"), LastFolders::default());
        let added = places.add_bookmark(&BookmarkList::Local, r"D:\b");
        assert!(matches!(added, Err(PlacesError::NotRead(_))), "{added:?}");
        assert!(
            added
                .unwrap_err()
                .reason()
                .starts_with("Bookmarks and last folders could not be read: ")
        );
        assert!(
            places
                .save_last_folders("profile/a", Some("/x"), None)
                .is_err()
        );
        assert!(places.forget_host("profile/a").is_err());
        assert_eq!(std::fs::read_to_string(folder.file()).unwrap(), broken);
    }

    #[test]
    fn a_file_broken_since_the_start_is_not_written_over_either() {
        let folder = Folder::new();
        let places = Places::open(Some(folder.file()));
        assert_eq!(places.read_problem(), None);
        std::fs::write(folder.file(), "not toml [").unwrap();
        let added = places.add_bookmark(&BookmarkList::Local, r"D:\b");
        assert!(matches!(added, Err(PlacesError::NotRead(_))), "{added:?}");
        assert!(places.bookmarks(&BookmarkList::Local).is_empty());
        assert_eq!(
            std::fs::read_to_string(folder.file()).unwrap(),
            "not toml ["
        );
    }

    #[test]
    fn a_deleted_profile_loses_its_entry() {
        let folder = Folder::new();
        std::fs::write(folder.file(), EXAMPLE).unwrap();
        let places = Places::open(Some(folder.file()));
        places.forget_host("profile/3f2a9c1e").unwrap();
        assert!(places.bookmarks(&host("profile/3f2a9c1e")).is_empty());
        let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
        assert!(data.hosts.is_empty());
        // The local bookmarks stay.
        assert_eq!(data.local.bookmarks, vec![r"D:\Photos\2026".to_owned()]);
        // Removing the last bookmark of a host leaves no empty entry behind.
        places.add_bookmark(&host("config/x"), "/a").unwrap();
        places.remove_bookmark(&host("config/x"), "/a").unwrap();
        let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
        assert!(!data.hosts.contains_key("config/x"));
    }

    #[test]
    fn last_folders_see_what_another_process_saved_since() {
        let folder = Folder::new();
        let first = Places::open(Some(folder.file()));
        let second = Places::open(Some(folder.file()));
        assert_eq!(first.last_folders("profile/a"), LastFolders::default());
        second
            .save_last_folders("profile/a", Some("/srv"), None)
            .unwrap();
        assert_eq!(
            first.last_folders("profile/a").remote.as_deref(),
            Some("/srv")
        );
    }

    #[test]
    fn reading_last_folders_never_undoes_a_bookmark_being_saved() {
        let folder = Folder::new();
        let places = Places::open(Some(folder.file()));
        let list = host("profile/a");
        let reader = places.clone();
        let reading = std::thread::spawn(move || {
            for _ in 0..200 {
                let _ = reader.last_folders("profile/a");
            }
        });
        for index in 0..40 {
            assert_eq!(places.add_bookmark(&list, &format!("/f{index}")), Ok(true));
            // What a change saved is in memory right after it, whatever the reader does.
            assert_eq!(places.bookmarks(&list).len(), index + 1);
        }
        reading.join().unwrap();
        assert_eq!(places.bookmarks(&list).len(), 40);
    }

    #[test]
    fn a_file_held_open_for_a_moment_at_start_is_read_after_all() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = Folder::new();
        std::fs::write(folder.file(), EXAMPLE).unwrap();
        // Another program has the file open without sharing, as during a rename.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(folder.file())
            .unwrap();
        let places = Places::open(Some(folder.file()));
        std::thread::sleep(std::time::Duration::from_millis(150));
        drop(held);
        assert_eq!(places.read_problem(), None);
        assert_eq!(
            places.bookmarks(&BookmarkList::Local),
            vec![r"D:\Photos\2026".to_owned()]
        );
        // It can be written, too.
        assert_eq!(places.add_bookmark(&BookmarkList::Local, r"E:\x"), Ok(true));
    }

    #[test]
    fn a_window_of_a_deleted_profile_does_not_bring_its_entry_back() {
        let folder = Folder::new();
        std::fs::write(folder.file(), EXAMPLE).unwrap();
        let places = Places::open(Some(folder.file()));
        places.forget_host("profile/3f2a9c1e").unwrap();
        // The window still open closes, or a bookmark is added in it.
        places
            .save_last_folders("profile/3f2a9c1e", Some("/srv"), Some(r"C:\x"))
            .unwrap();
        assert_eq!(
            places.add_bookmark(&host("profile/3f2a9c1e"), "/srv"),
            Ok(false)
        );
        let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
        assert!(data.hosts.is_empty(), "{:?}", data.hosts);
        assert_eq!(
            places.last_folders("profile/3f2a9c1e"),
            LastFolders::default()
        );
        // The same from the UI, which forgets on a thread of its own: at once.
        let memory = Places::in_memory(PlacesData::default());
        memory
            .save_last_folders("profile/b", Some("/a"), None)
            .unwrap();
        memory.forget_host_in_background("profile/b".to_owned());
        memory
            .save_last_folders("profile/b", Some("/b"), None)
            .unwrap();
        assert_eq!(memory.last_folders("profile/b"), LastFolders::default());
        // Other hosts still save.
        places
            .save_last_folders("config/web", Some("/srv"), None)
            .unwrap();
        assert_eq!(
            places.last_folders("config/web").remote.as_deref(),
            Some("/srv")
        );
    }
}
