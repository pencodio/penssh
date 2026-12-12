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
//! The window's task decides when to write ([`Throttle`]); turning the journal into text and
//! the file work here block and run on a blocking thread of the engine.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::edit;
use super::pipelined::{self, PART_ENDING, download_part_name, upload_part_name};
use crate::sftp::Folder;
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

/// Tells whether a name is one plain file or folder name: not empty, not `.` or `..`, and
/// without a path separator, so it never leads out of its folder.
///
/// @param name the name.
/// @return true when plain.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// Tells whether a name is a plain name Windows takes as one file name: also without
/// `< > : " | ? *` (a `:` would name an alternate data stream of another file) and without
/// control characters.
///
/// @param name the name.
/// @return true when plain on this PC.
fn plain_local_name(name: &str) -> bool {
    plain_name(name)
        && !name.contains(['<', '>', ':', '"', '|', '?', '*'])
        && !name.chars().any(char::is_control)
}

/// Tells whether a remote path has the shape of a part file in the server temp folder:
/// `/…/.penssh-tmp/<16 hex digits>.penssh-part`, without `.` or `..` parts. The window uses
/// such a part only when its folder is exactly the server's `~/.penssh-tmp`
/// (`pipelined::upload_part_allowed`), which only the connection knows.
///
/// @param path the path.
/// @return true when it has the shape.
fn is_temp_part(path: &str) -> bool {
    let Some((folder, name)) = path.rsplit_once('/') else {
        return false;
    };
    let parts: Vec<&str> = folder.split('/').skip(1).collect();
    folder.starts_with('/')
        && pipelined::is_temp_part_name(name)
        && parts.last() == Some(&".penssh-tmp")
        && parts.iter().all(|part| plain_name(part))
}

/// Checks a journal row before it is taken back: its destination and file paths must be plain
/// names under the destination, and a part file must be exactly the part name PenSSH gives
/// next to the file (or, for uploads, one in the server temp folder). A tampered or broken
/// journal can then never make PenSSH rename, write or delete another file.
///
/// @param row the journal row.
/// @return Ok, or why the row is left out.
pub fn check_row(row: &JournalRow) -> Result<(), String> {
    let drive_ok = if row.upload {
        row.drive.is_empty()
    } else {
        let letters: Vec<char> = row.drive.chars().collect();
        letters.len() == 2
            && letters.first().is_some_and(char::is_ascii_alphabetic)
            && letters.get(1) == Some(&':')
    };
    // Download names become names on this PC; upload names are the server's.
    let name_ok: fn(&str) -> bool = if row.upload {
        plain_name
    } else {
        plain_local_name
    };
    if !drive_ok || !row.folder.iter().all(|part| name_ok(part)) {
        return Err("its destination folder is not valid".to_owned());
    }
    if row.sources.is_empty() {
        return Err("it has no source".to_owned());
    }
    for file in &row.files {
        if file.relative.is_empty() || !file.relative.iter().all(|part| name_ok(part)) {
            return Err("a file path is not valid".to_owned());
        }
        if let Some(answer) = &file.answer
            && !name_ok(&answer.name)
        {
            return Err("a file name is not valid".to_owned());
        }
        if let Some(part) = &file.part
            && !part_fits(row, file, part)
        {
            return Err("a part file is not where PenSSH puts it".to_owned());
        }
    }
    Ok(())
}

/// Tells whether a part file is the one PenSSH would use for a file of a row: next to the
/// file under its name or the name an answer gave, or (uploads) in the server temp folder.
///
/// @param row the row.
/// @param file the file.
/// @param part the part file path.
/// @return true when it fits.
fn part_fits(row: &JournalRow, file: &JournalFile, part: &str) -> bool {
    if !part.ends_with(PART_ENDING) {
        return false;
    }
    if row.upload && is_temp_part(part) {
        return true;
    }
    let mut folder = Folder {
        drive: row.drive.clone(),
        parts: row.folder.clone(),
    };
    if let Some((_, parents)) = file.relative.split_last() {
        folder.parts.extend(parents.iter().cloned());
    }
    let mut names: Vec<&str> = file
        .relative
        .last()
        .map(String::as_str)
        .into_iter()
        .collect();
    if let Some(answer) = &file.answer {
        names.push(answer.name.as_str());
    }
    names.iter().any(|name| {
        if row.upload {
            folder.path_of(&upload_part_name(name)) == part
        } else {
            Path::new(&folder.path_of(&download_part_name(name))) == Path::new(part)
        }
    })
}

/// This process's instance name, once the engine made its folder of opened copies.
static OWN: Mutex<Option<String>> = Mutex::new(None);

/// Notes this process's instance name, so the journals of its closed windows count as left
/// over (profile delete) while it runs.
///
/// @param name the instance name.
pub fn note_own_instance(name: &str) {
    let mut own = match OWN.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *own = Some(name.to_owned());
}

/// This process's instance name.
///
/// @return the name, or empty before the engine made it.
fn own_instance() -> String {
    let own = match OWN.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    own.clone().unwrap_or_default()
}

/// What the window's task does with its journal file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    /// Write this journal; the writer thread turns it into text.
    Save(Arc<Journal>),
    /// No unfinished row is left: delete the file.
    Delete,
}

/// Decides when a window's journal is written: at once when a row was added, paused, resumed,
/// finished or cancelled (anything but written bytes changed), at most every [`THROTTLE`] while
/// only bytes move, and never when nothing changed. It keeps the journal it sent, so it never
/// reads its own text back.
#[derive(Debug, Default)]
pub struct Throttle {
    /// The journal on disk; None while there is no file.
    written: Option<Arc<Journal>>,
    /// The write handed to the writer and not confirmed yet.
    in_flight: Option<Write>,
    last_write: Option<Instant>,
    /// The last look found a change it held back because a write was in flight.
    held_back: bool,
}

impl Throttle {
    /// Looks at the journal as it is now. A write counts once [`Throttle::confirm`] says it
    /// reached the disk; a failed one ([`Throttle::failed`]) is tried again 2 s later.
    ///
    /// @param journal the window's journal now.
    /// @param now the time.
    /// @param force write any change now (the connection dropped, the window closes).
    /// @return what to do with the file, or None.
    pub fn decide(&mut self, journal: &Journal, now: Instant, force: bool) -> Option<Write> {
        self.held_back = false;
        let waited = self
            .last_write
            .is_none_or(|last| now.saturating_duration_since(last) >= THROTTLE);
        let write = if journal.rows.is_empty() {
            if self.written.is_none() && !matches!(self.in_flight, Some(Write::Save(_))) {
                return None;
            }
            Write::Delete
        } else {
            if self.written.as_deref() == Some(journal) {
                return None;
            }
            let changed = !self
                .written
                .as_deref()
                .is_some_and(|written| same_but_bytes(written, journal));
            if !(changed || force || waited) {
                return None;
            }
            if matches!(&self.in_flight, Some(Write::Save(flying)) if **flying == *journal) {
                return None;
            }
            Write::Save(Arc::new(journal.clone()))
        };
        if self.in_flight.as_ref() == Some(&write) {
            return None;
        }
        if self.in_flight.is_some() && !force && !waited {
            self.held_back = true;
            return None;
        }
        self.last_write = Some(now);
        self.in_flight = Some(write.clone());
        Some(write)
    }

    /// Tells whether the last look held a change back because a write was in flight: the
    /// window looks again at its next tick instead of waiting for the next change.
    ///
    /// @return true when a change waits.
    pub fn held_back(&self) -> bool {
        self.held_back
    }

    /// A write reached the disk.
    ///
    /// @param write the write.
    pub fn confirm(&mut self, write: &Write) {
        if self.in_flight.as_ref() == Some(write) {
            self.in_flight = None;
        }
        self.written = match write {
            Write::Save(journal) => Some(journal.clone()),
            Write::Delete => None,
        };
    }

    /// A write failed: it is tried again at the next look 2 s later.
    ///
    /// @param write the write.
    pub fn failed(&mut self, write: &Write) {
        if self.in_flight.as_ref() == Some(write) {
            self.in_flight = None;
        }
    }

    /// Tells whether the file on disk holds the rows as they are: nothing to write and nothing
    /// in flight.
    ///
    /// @param journal the window's journal now.
    /// @return true when the disk is up to date.
    pub fn settled(&self, journal: &Journal) -> bool {
        if self.in_flight.is_some() {
            return false;
        }
        if journal.rows.is_empty() {
            return self.written.is_none();
        }
        self.written
            .as_deref()
            .is_some_and(|written| same_but_bytes(written, journal))
    }
}

/// Tells whether two journals hold the same rows, their byte counts left out, to tell a change
/// of rows from moving bytes.
///
/// @param first one journal.
/// @param second the other.
/// @return true when only bytes differ.
fn same_but_bytes(first: &Journal, second: &Journal) -> bool {
    first.version == second.version
        && first.host == second.host
        && first.title == second.title
        && first.rows.len() == second.rows.len()
        && first
            .rows
            .iter()
            .zip(&second.rows)
            .all(|(one, other)| same_row_but_bytes(one, other))
}

/// Tells whether two journal rows are the same, their files' byte counts left out.
///
/// @param first one row.
/// @param second the other.
/// @return true when only bytes differ.
fn same_row_but_bytes(first: &JournalRow, second: &JournalRow) -> bool {
    // Written out field by field, so a new field is compared once it is added here.
    let JournalRow {
        upload,
        sources,
        drive,
        folder,
        kind,
        name,
        count,
        paused,
        files,
    } = first;
    *upload == second.upload
        && *sources == second.sources
        && *drive == second.drive
        && *folder == second.folder
        && *kind == second.kind
        && *name == second.name
        && *count == second.count
        && *paused == second.paused
        && files.len() == second.files.len()
        && files
            .iter()
            .zip(&second.files)
            .all(|(one, other)| same_file_but_bytes(one, other))
}

/// Tells whether two journal files are the same, their byte counts left out.
///
/// @param first one file.
/// @param second the other.
/// @return true when only the bytes written differ.
fn same_file_but_bytes(first: &JournalFile, second: &JournalFile) -> bool {
    let JournalFile {
        relative,
        source,
        destination,
        size,
        modified,
        part,
        written: _,
        answer,
        skipped,
    } = first;
    *relative == second.relative
        && *source == second.source
        && *destination == second.destination
        && *size == second.size
        && *modified == second.modified
        && *part == second.part
        && *answer == second.answer
        && *skipped == second.skipped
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
pub(crate) fn is_live(name: &str) -> bool {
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

impl Drop for Taken {
    fn drop(&mut self) {
        // Taken files no window took over (it closed first) are free again for the next one.
        for file in &self.files {
            release(file);
        }
    }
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
        // Marked as in use before it gets its name, so no other window of this process takes
        // it in between. Another window may have taken it meanwhile: then the rename fails.
        let name = file_name(&claimed);
        with_live(|live| {
            live.insert(name.clone());
        });
        #[cfg(test)]
        tests::between_take_steps();
        if std::fs::rename(&path, &claimed).is_err() {
            release(&claimed);
            continue;
        }
        #[cfg(test)]
        tests::between_take_steps();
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
        for row in journal
            .rows
            .iter()
            .filter(|row| !row.upload && check_row(row).is_ok())
        {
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
    let instances = profile_instances(root);
    let _ = std::thread::Builder::new()
        .name(format!("{}-forget-journals", crate::APP_NAME))
        .spawn(move || forget_host(&folder, &instances, &host));
}

/// The instances a profile delete looks at: this process's own closed windows' journals count
/// as left over too (see [`note_own_instance`]).
///
/// @param root the temp root of the instance folders.
/// @return the instances.
fn profile_instances(root: PathBuf) -> Instances {
    Instances {
        root,
        own: own_instance(),
    }
}

/// Serialises the tests that set this process's instance name (it is one for the process).
#[cfg(test)]
pub(crate) static OWN_INSTANCE_TESTS: Mutex<()> = Mutex::new(());

/// Writes or deletes a window's journal file. Blocks.
///
/// @param path the file.
/// @param write what to do.
/// @return why it failed (also when the journal cannot be written as text).
pub fn apply(path: &Path, write: &Write) -> std::io::Result<()> {
    match write {
        Write::Save(journal) => {
            let text = to_text(journal).map_err(std::io::Error::other)?;
            crate::file_write::write_replacing(path, &text)
        }
        Write::Delete => match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests;
