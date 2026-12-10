//! The queue journal (docs/spec.md, Milestone 9, "The journal"): the unfinished rows of an SFTP
//! window, kept in `%LOCALAPPDATA%\penssh\queue\` across a closed window, a restart or a crash,
//! and taken back by the next window of the same host.
//!
//! One TOML file per window with unfinished rows: `<instance>-w<n>.toml`, where `<instance>` is
//! the PenSSH process's folder of opened copies (`transfer::edit::InstanceFolder`, whose lock
//! says whether the process still runs) and `<n>` the window's number in that process. A window
//! that takes journals over renames them to `<instance>-t<n>.toml` first, so two windows never
//! take the same one, and deletes them once its own journal holds their rows.
//!
//! The window's task decides when to write ([`Throttle`]); the file work here blocks and runs on
//! a blocking thread of the engine.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::edit;
use crate::ssh::plan::HostRef;

/// The format version this PenSSH writes and reads.
pub const VERSION: u32 = 1;
/// While only bytes move, a journal is written this often at most.
pub const THROTTLE: Duration = Duration::from_secs(2);
/// The ending of journal files.
const ENDING: &str = ".toml";
/// What an unreadable journal's name gets added.
const BROKEN_ENDING: &str = ".broken";

/// The numbers of this process's windows and taken journals.
static NUMBERS: AtomicU64 = AtomicU64::new(0);
/// The journal file names of this process's open windows: never taken by another window.
static LIVE: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// One window's unfinished rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    pub version: u32,
    /// The host: `profile/<id>` or `config/<name>` (see [`host_key`]).
    pub host: String,
    /// The window title.
    pub title: String,
    #[serde(default)]
    pub rows: Vec<JournalRow>,
}

/// An unfinished queue row: what the user picked, and what its started files left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalRow {
    /// Up to the server (else down to this PC).
    pub upload: bool,
    /// The picked files and folders (full paths).
    pub sources: Vec<String>,
    /// The destination folder: its drive ("D:", empty on the server) and parts.
    pub drive: String,
    pub folder: Vec<String>,
    /// What the row shows: "file", "folder" (one picked item called `name`) or "files"
    /// (`count` plain files of one folder).
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub count: usize,
    /// Paused by the user.
    #[serde(default)]
    pub paused: bool,
    /// The files that left a part file, got an answer, or were skipped. Done files are not
    /// listed: the same-size-and-time rule finds them.
    #[serde(default)]
    pub files: Vec<JournalFile>,
}

/// A started or answered file of a row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalFile {
    /// The path under the row's destination folder, as the check names it.
    pub relative: Vec<String>,
    /// The full source path.
    pub source: String,
    /// The full destination path (with the name an answer gave).
    pub destination: String,
    /// The source's size and modified time when the part file was started.
    pub size: u64,
    pub modified: Option<i64>,
    /// The part file (remote for uploads, local for downloads), when one was made.
    pub part: Option<String>,
    /// The bytes known to be in the part file.
    #[serde(default)]
    pub written: u64,
    /// The file-exists answer given for it.
    pub answer: Option<JournalAnswer>,
    /// Skipped by an answer.
    #[serde(default)]
    pub skipped: bool,
}

/// A file-exists answer and the destination file it was given for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalAnswer {
    pub existing_size: u64,
    pub existing_modified: Option<i64>,
    pub overwrite: bool,
    /// The destination name (another one after Keep both).
    pub name: String,
}

/// The host part of a journal, as `places.toml` names hosts.
///
/// @param host the window's host.
/// @return `profile/<id>` or `config/<name>`.
pub fn host_key(host: &HostRef) -> String {
    match host {
        HostRef::Profile(id) => format!("profile/{id}"),
        HostRef::ConfigHost(name) => format!("config/{name}"),
    }
}

/// Writes a journal as text.
///
/// @param journal the journal.
/// @return the TOML text, or why it cannot be written.
pub fn to_text(journal: &Journal) -> Result<String, String> {
    toml::to_string(journal).map_err(|error| error.to_string())
}

/// Reads a journal's text.
///
/// @param text the TOML text.
/// @return the journal, or why it cannot be read (also a version this PenSSH does not know).
pub fn from_text(text: &str) -> Result<Journal, String> {
    let journal: Journal =
        toml::from_str(text).map_err(|error: toml::de::Error| error.message().to_owned())?;
    if journal.version != VERSION {
        return Err(format!("Journal version {} is not known.", journal.version));
    }
    Ok(journal)
}

/// What the window's task does with its journal file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    /// Write this text.
    Save(String),
    /// No unfinished row is left: delete the file.
    Delete,
}

/// Decides when a window's journal is written: at once when a row was added, paused, resumed,
/// finished or cancelled (anything but written bytes changed), at most every [`THROTTLE`] while
/// only bytes move, and never when nothing changed.
#[derive(Debug, Default)]
pub struct Throttle {
    /// The text written last; None while there is no file.
    written: Option<String>,
    /// The journal written last without its byte counts.
    structure: Option<Journal>,
    last_write: Option<Instant>,
}

impl Throttle {
    /// Looks at the journal as it is now.
    ///
    /// @param journal the window's journal now.
    /// @param now the time.
    /// @param force write any change now (the connection dropped, the window closes).
    /// @return what to do with the file, or None.
    pub fn decide(&mut self, journal: &Journal, now: Instant, force: bool) -> Option<Write> {
        if journal.rows.is_empty() {
            self.structure = None;
            return self.written.take().map(|_| Write::Delete);
        }
        let text = to_text(journal).ok()?;
        if self.written.as_deref() == Some(text.as_str()) {
            return None;
        }
        let structure = without_bytes(journal);
        let changed = self.structure.as_ref() != Some(&structure);
        let waited = self
            .last_write
            .is_none_or(|last| now.saturating_duration_since(last) >= THROTTLE);
        if !(changed || force || waited) {
            return None;
        }
        self.structure = Some(structure);
        self.last_write = Some(now);
        self.written = Some(text.clone());
        Some(Write::Save(text))
    }
}

/// A journal with its byte counts set to 0, to tell a change of rows from moving bytes.
///
/// @param journal the journal.
/// @return the copy.
fn without_bytes(journal: &Journal) -> Journal {
    let mut copy = journal.clone();
    for row in &mut copy.rows {
        for file in &mut row.files {
            file.written = 0;
        }
    }
    copy
}

/// The journal file of a new window of this process, marked as in use until
/// [`release`] is called.
///
/// @param folder the journal folder.
/// @param instance this process's instance name.
/// @return the file path.
pub fn new_window_path(folder: &Path, instance: &str) -> PathBuf {
    let number = NUMBERS.fetch_add(1, Ordering::Relaxed) + 1;
    let name = format!("{instance}-w{number}{ENDING}");
    with_live(|live| {
        live.insert(name.clone());
    });
    folder.join(name)
}

/// Marks a window's journal file as no longer in use, so a later window of the same host in
/// this process can take it.
///
/// @param path the file.
pub fn release(path: &Path) {
    let name = file_name(path);
    with_live(|live| {
        live.remove(&name);
    });
}

/// Runs a function on the set of journal files in use.
///
/// @param action the function.
fn with_live(action: impl FnOnce(&mut HashSet<String>)) {
    let mut guard = match LIVE.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    action(guard.get_or_insert_with(HashSet::new));
}

/// Tells whether a journal file is in use by an open window of this process.
///
/// @param name the file name.
/// @return true when in use.
fn is_live(name: &str) -> bool {
    let mut live = false;
    with_live(|names| live = names.contains(name));
    live
}

/// A file's name as text.
///
/// @param path the file.
/// @return the name, or empty.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The instance a journal file belongs to: its name without `-w<n>.toml` or `-t<n>.toml`.
///
/// @param name the file name.
/// @return the instance, or None for another file.
fn instance_of(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(ENDING)?;
    let (instance, number) = stem.rsplit_once('-')?;
    let digits = number
        .strip_prefix('w')
        .or_else(|| number.strip_prefix('t'))?;
    (!digits.is_empty() && digits.chars().all(|digit| digit.is_ascii_digit())).then_some(instance)
}

/// Where this process's instances live and which one is this process.
#[derive(Debug, Clone)]
pub struct Instances {
    /// The temp root with the instances' lock files (`%LOCALAPPDATA%\penssh\temp`).
    pub root: PathBuf,
    /// This process's instance name.
    pub own: String,
}

impl Instances {
    /// The instances of a window's folder of opened copies (`<root>\<instance>`).
    ///
    /// @param edit_temp the folder.
    /// @return the instances, or None when the folder has no parent or name.
    pub fn of_folder(edit_temp: &Path) -> Option<Instances> {
        let root = edit_temp.parent()?.to_path_buf();
        let own = edit_temp.file_name()?.to_string_lossy().into_owned();
        Some(Instances { root, own })
    }

    /// Tells whether a journal file may be taken: its process no longer runs, or it is this
    /// process's and its window is closed.
    ///
    /// @param name the file name.
    /// @return true when it may be taken.
    fn free(&self, name: &str) -> bool {
        let Some(instance) = instance_of(name) else {
            return false;
        };
        if instance == self.own {
            return !is_live(name);
        }
        !edit::instance_runs(&self.root, instance)
    }
}

/// The journal files that may be taken. Blocks.
///
/// @param folder the journal folder.
/// @param instances the instances.
/// @return their paths, in name order.
fn free_journals(folder: &Path, instances: &Instances) -> Vec<PathBuf> {
    let Ok(reader) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = reader
        .filter_map(Result::ok)
        .filter(|item| item.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|item| item.path())
        .filter(|path| instances.free(&file_name(path)))
        .collect();
    paths.sort();
    paths
}

/// Reads a journal file; an unreadable one is renamed `*.broken`. Blocks.
///
/// @param path the file.
/// @return the journal, or None.
fn read_or_set_aside(path: &Path) -> Option<Journal> {
    let read = std::fs::read_to_string(path)
        .map_err(|error| error.to_string())
        .and_then(|text| from_text(&text));
    match read {
        Ok(journal) => Some(journal),
        Err(_) => {
            let mut broken = path.as_os_str().to_owned();
            broken.push(BROKEN_ENDING);
            let _ = std::fs::rename(path, PathBuf::from(broken));
            None
        }
    }
}

/// The unfinished transfers of a host that no open window holds, for the Hosts page banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOver {
    /// `profile/<id>` or `config/<name>`.
    pub host: String,
    /// The window title of the latest journal.
    pub title: String,
    /// The unfinished rows.
    pub rows: usize,
}

/// Reads the journals no running PenSSH holds, at start: unreadable ones are renamed
/// `*.broken`. Blocks.
///
/// @param folder the journal folder.
/// @param instances the instances.
/// @return the hosts with unfinished rows, in the order first found.
pub fn left_over(folder: &Path, instances: &Instances) -> Vec<LeftOver> {
    let mut hosts: Vec<LeftOver> = Vec::new();
    for path in free_journals(folder, instances) {
        let Some(journal) = read_or_set_aside(&path) else {
            continue;
        };
        if journal.rows.is_empty() {
            continue;
        }
        match hosts.iter_mut().find(|left| left.host == journal.host) {
            Some(left) => {
                left.rows += journal.rows.len();
                left.title = journal.title;
            }
            None => hosts.push(LeftOver {
                host: journal.host,
                title: journal.title,
                rows: journal.rows.len(),
            }),
        }
    }
    hosts
}

/// Journals a window took over: their rows, and the files to delete once the window's own
/// journal holds them.
#[derive(Debug, Default)]
pub struct Taken {
    pub rows: Vec<JournalRow>,
    pub files: Vec<PathBuf>,
}

/// Takes every free journal of a host for a window that opens. Each is renamed to a name of
/// this process first, so no other window takes it too. Blocks.
///
/// @param folder the journal folder.
/// @param instances the instances.
/// @param host the window's host key.
/// @return the rows and the taken files.
pub fn take(folder: &Path, instances: &Instances, host: &str) -> Taken {
    let mut taken = Taken::default();
    for path in free_journals(folder, instances) {
        let Some(journal) = read_or_set_aside(&path) else {
            continue;
        };
        if journal.host != host {
            continue;
        }
        let number = NUMBERS.fetch_add(1, Ordering::Relaxed) + 1;
        let claimed = folder.join(format!("{}-t{number}{ENDING}", instances.own));
        // Another window may have taken it meanwhile: then the rename fails.
        if std::fs::rename(&path, &claimed).is_err() {
            continue;
        }
        let name = file_name(&claimed);
        with_live(|live| {
            live.insert(name.clone());
        });
        taken.rows.extend(journal.rows);
        taken.files.push(claimed);
    }
    taken
}

/// Deletes the journals taken over, once the window's own journal was written, and lets go of
/// their names. Blocks.
///
/// @param files the taken files.
pub fn drop_taken(files: &[PathBuf]) {
    for file in files {
        let _ = std::fs::remove_file(file);
        release(file);
    }
}

/// Deletes the free journals of a host and the local part files of their downloads (the
/// profile was deleted). Blocks.
///
/// @param folder the journal folder.
/// @param instances the instances.
/// @param host the host key.
pub fn forget_host(folder: &Path, instances: &Instances, host: &str) {
    for path in free_journals(folder, instances) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(journal) = from_text(&text) else {
            continue;
        };
        if journal.host != host {
            continue;
        }
        for row in journal.rows.iter().filter(|row| !row.upload) {
            for part in row.files.iter().filter_map(|file| file.part.as_ref()) {
                let _ = std::fs::remove_file(part);
            }
        }
        let _ = std::fs::remove_file(&path);
    }
}

/// Deletes the journals and local part files of a deleted profile, on a thread of its own, with
/// the user's folders.
///
/// @param id the profile id.
pub fn forget_profile(id: &str) {
    let host = host_key(&HostRef::Profile(id.to_owned()));
    let (Some(folder), Some(root)) = (crate::paths::queue_dir(), crate::paths::edit_temp_dir())
    else {
        return;
    };
    // No instance of this process is named so: this process's own closed windows' journals are
    // free too.
    let instances = Instances {
        root,
        own: String::new(),
    };
    let _ = std::thread::Builder::new()
        .name(format!("{}-forget-journals", crate::APP_NAME))
        .spawn(move || forget_host(&folder, &instances, &host));
}

/// Writes or deletes a window's journal file. Blocks.
///
/// @param path the file.
/// @param write what to do.
/// @return why it failed.
pub fn apply(path: &Path, write: &Write) -> std::io::Result<()> {
    match write {
        Write::Save(text) => crate::file_write::write_replacing(path, text),
        Write::Delete => match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::{
        Instances, Journal, JournalAnswer, JournalFile, JournalRow, Throttle, VERSION, Write,
        apply, drop_taken, forget_host, from_text, host_key, instance_of, left_over,
        new_window_path, release, take, to_text,
    };
    use crate::ssh::plan::HostRef;
    use crate::transfer::edit::InstanceFolder;

    /// A journal of one upload row with a part file and an answer.
    ///
    /// @param host the host key.
    /// @param written the bytes in the part file.
    /// @return the journal.
    fn journal(host: &str, written: u64) -> Journal {
        Journal {
            version: VERSION,
            host: host.to_owned(),
            title: "web-01".to_owned(),
            rows: vec![JournalRow {
                upload: true,
                sources: vec![r"D:\Videos\big.mp4".to_owned()],
                drive: String::new(),
                folder: vec!["srv".to_owned()],
                kind: "file".to_owned(),
                name: "big.mp4".to_owned(),
                count: 0,
                paused: false,
                files: vec![JournalFile {
                    relative: vec!["big.mp4".to_owned()],
                    source: r"D:\Videos\big.mp4".to_owned(),
                    destination: "/srv/big.mp4".to_owned(),
                    size: 64_000_000,
                    modified: Some(1_700_000_000),
                    part: Some("/home/a/.penssh-tmp/0f.penssh-part".to_owned()),
                    written,
                    answer: Some(JournalAnswer {
                        existing_size: 10,
                        existing_modified: None,
                        overwrite: true,
                        name: "big.mp4".to_owned(),
                    }),
                    skipped: false,
                }],
            }],
        }
    }

    /// A new empty temporary folder.
    ///
    /// @param what a word for its name.
    /// @return the folder.
    fn temp_folder(what: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "penssh-journal-{what}-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_journal_is_written_and_read_back_with_its_version() {
        let journal = journal("profile/ab12", 1_000);
        let text = to_text(&journal).unwrap();
        assert_eq!(from_text(&text).unwrap(), journal);
        let newer = text.replace("version = 1", "version = 2");
        assert!(from_text(&newer).is_err(), "an unknown version is not read");
        assert!(from_text("rows = [").is_err());
        assert_eq!(
            host_key(&HostRef::Profile("ab12".to_owned())),
            "profile/ab12"
        );
        assert_eq!(
            host_key(&HostRef::ConfigHost("storage".to_owned())),
            "config/storage"
        );
    }

    #[test]
    fn the_throttle_writes_changes_at_once_and_bytes_every_2_s() {
        let start = Instant::now();
        let mut throttle = Throttle::default();
        let first = journal("profile/ab12", 1_000);
        assert!(matches!(
            throttle.decide(&first, start, false),
            Some(Write::Save(_))
        ));
        assert_eq!(
            throttle.decide(&first, start, false),
            None,
            "nothing changed"
        );
        // Only bytes moved: not before 2 s, unless forced.
        let moved = journal("profile/ab12", 2_000);
        let soon = start + Duration::from_millis(500);
        assert_eq!(throttle.decide(&moved, soon, false), None);
        assert!(matches!(
            throttle.decide(&moved, soon, true),
            Some(Write::Save(_))
        ));
        let more = journal("profile/ab12", 3_000);
        assert_eq!(throttle.decide(&more, soon, false), None);
        let later = soon + Duration::from_secs(2);
        assert!(matches!(
            throttle.decide(&more, later, false),
            Some(Write::Save(_))
        ));
        // A row paused: written at once.
        let mut paused = more.clone();
        paused.rows[0].paused = true;
        assert!(matches!(
            throttle.decide(&paused, later, false),
            Some(Write::Save(text)) if text.contains("paused = true")
        ));
        // No row left: the file goes, once.
        let mut empty = paused.clone();
        empty.rows.clear();
        assert_eq!(throttle.decide(&empty, later, false), Some(Write::Delete));
        assert_eq!(throttle.decide(&empty, later, false), None);
    }

    #[test]
    fn journal_names_tell_their_instance() {
        assert_eq!(
            instance_of("instance-0f1e2d3c4b5a6978-w3.toml"),
            Some("instance-0f1e2d3c4b5a6978")
        );
        assert_eq!(instance_of("instance-0f-t12.toml"), Some("instance-0f"));
        assert_eq!(instance_of("instance-0f-w3.toml.broken"), None);
        assert_eq!(instance_of("instance-0f-x3.toml"), None);
        assert_eq!(instance_of("instance-0f-w.toml"), None);
    }

    #[test]
    fn only_journals_of_processes_that_ended_or_closed_windows_are_taken() {
        let folder = temp_folder("take");
        let root = temp_folder("root");
        // A running process: its lock is held.
        let running = InstanceFolder::claim(&root).unwrap();
        let running_name = running.name();
        let own = Instances {
            root: root.clone(),
            own: "instance-own".to_owned(),
        };
        let text = |host: &str| to_text(&journal(host, 5)).unwrap();
        std::fs::write(folder.join("instance-dead-w1.toml"), text("profile/ab12")).unwrap();
        std::fs::write(folder.join("instance-dead-w2.toml"), text("config/other")).unwrap();
        std::fs::write(
            folder.join(format!("{running_name}-w1.toml")),
            text("profile/ab12"),
        )
        .unwrap();
        std::fs::write(folder.join("instance-dead-w3.toml"), "not toml [").unwrap();
        // This process: a window that is open, and one that closed.
        let open = new_window_path(&folder, "instance-own");
        std::fs::write(&open, text("profile/ab12")).unwrap();
        let closed = new_window_path(&folder, "instance-own");
        std::fs::write(&closed, text("profile/ab12")).unwrap();
        release(&closed);

        let lefts = left_over(&folder, &own);
        assert_eq!(lefts.len(), 2, "{lefts:?}");
        assert_eq!((lefts[0].host.as_str(), lefts[0].rows), ("profile/ab12", 2));
        assert_eq!((lefts[1].host.as_str(), lefts[1].rows), ("config/other", 1));
        assert!(folder.join("instance-dead-w3.toml.broken").exists());

        let taken = take(&folder, &own, "profile/ab12");
        assert_eq!(taken.rows.len(), 2);
        assert_eq!(taken.files.len(), 2);
        assert!(!folder.join("instance-dead-w1.toml").exists());
        assert!(!closed.exists());
        assert!(open.exists(), "an open window keeps its journal");
        assert!(folder.join(format!("{running_name}-w1.toml")).exists());
        assert!(folder.join("instance-dead-w2.toml").exists());
        // Taken files are this process's until dropped: nobody takes them again.
        assert!(take(&folder, &own, "profile/ab12").rows.is_empty());
        drop_taken(&taken.files);
        assert!(taken.files.iter().all(|file| !file.exists()));
        release(&open);
        drop(running);
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_deleted_profile_loses_its_journals_and_local_part_files() {
        let folder = temp_folder("forget");
        let root = temp_folder("forget-root");
        let instances = Instances {
            root: root.clone(),
            own: "instance-own".to_owned(),
        };
        let part = folder.join("big.mp4.penssh-part");
        std::fs::write(&part, b"half").unwrap();
        let mut download = journal("profile/ab12", 4);
        download.rows[0].upload = false;
        download.rows[0].files[0].part = Some(part.to_string_lossy().into_owned());
        std::fs::write(
            folder.join("instance-dead-w1.toml"),
            to_text(&download).unwrap(),
        )
        .unwrap();
        std::fs::write(
            folder.join("instance-dead-w2.toml"),
            to_text(&journal("profile/cd34", 4)).unwrap(),
        )
        .unwrap();
        forget_host(&folder, &instances, "profile/ab12");
        assert!(!folder.join("instance-dead-w1.toml").exists());
        assert!(!part.exists());
        assert!(folder.join("instance-dead-w2.toml").exists());
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn apply_writes_and_deletes_the_file() {
        let folder = temp_folder("apply");
        let path = folder.join("queue").join("instance-a-w1.toml");
        apply(&path, &Write::Save("version = 1".to_owned())).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "version = 1");
        apply(&path, &Write::Delete).unwrap();
        assert!(!path.exists());
        apply(&path, &Write::Delete).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
