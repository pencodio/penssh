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
    /// The text on disk; None while there is no file.
    written: Option<String>,
    /// The journal on disk without its byte counts.
    structure: Option<Journal>,
    /// The write handed to the writer and not confirmed yet.
    in_flight: Option<Write>,
    last_write: Option<Instant>,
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
        let waited = self
            .last_write
            .is_none_or(|last| now.saturating_duration_since(last) >= THROTTLE);
        let write = if journal.rows.is_empty() {
            if self.written.is_none() && !matches!(self.in_flight, Some(Write::Save(_))) {
                return None;
            }
            Write::Delete
        } else {
            let text = to_text(journal).ok()?;
            if self.written.as_deref() == Some(text.as_str()) {
                return None;
            }
            let changed = self.structure.as_ref() != Some(&without_bytes(journal));
            if !(changed || force || waited) {
                return None;
            }
            Write::Save(text)
        };
        if self.in_flight.as_ref() == Some(&write) {
            return None;
        }
        if self.in_flight.is_some() && !force && !waited {
            return None;
        }
        self.last_write = Some(now);
        self.in_flight = Some(write.clone());
        Some(write)
    }

    /// A write reached the disk.
    ///
    /// @param write the write.
    pub fn confirm(&mut self, write: &Write) {
        if self.in_flight.as_ref() == Some(write) {
            self.in_flight = None;
        }
        match write {
            Write::Save(text) => {
                self.structure = from_text(text).ok().map(|journal| without_bytes(&journal));
                self.written = Some(text.clone());
            }
            Write::Delete => {
                self.structure = None;
                self.written = None;
            }
        }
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
        self.settled_as(journal, to_text(journal).ok().as_deref())
    }

    /// [Throttle::settled] with the journal's text already made.
    ///
    /// @param journal the window's journal now.
    /// @param text the journal as text, or None when it cannot be written as text.
    /// @return true when the disk is up to date.
    fn settled_as(&self, journal: &Journal, text: Option<&str>) -> bool {
        if self.in_flight.is_some() {
            return false;
        }
        if journal.rows.is_empty() {
            return self.written.is_none();
        }
        // Rows that cannot be written as text are never on disk: like a failed write.
        let Some(text) = text else {
            return false;
        };
        self.written.as_deref() == Some(text)
            || self.structure.as_ref() == Some(&without_bytes(journal))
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
        Instances, Journal, JournalAnswer, JournalFile, JournalRow, OWN_INSTANCE_TESTS, Throttle,
        VERSION, Write, apply, check_row, drop_taken, forget_host, from_text, host_key,
        instance_of, left_over, new_window_path, profile_instances, release, take, to_text,
    };
    use crate::engine::Engine;
    use crate::ssh::plan::HostRef;
    use crate::transfer::edit::InstanceFolder;

    /// What a test runs at one step of a take; None lets the step pass.
    type TakeStep = Option<Box<dyn FnOnce()>>;

    std::thread_local! {
        /// What runs at the next steps of a take on this thread, one entry per step.
        static TAKE_STEPS: std::cell::RefCell<std::collections::VecDeque<TakeStep>> =
            std::cell::RefCell::new(std::collections::VecDeque::new());
    }

    /// Runs what a test put between the steps of a take: after the name is marked in use,
    /// and after the rename.
    pub(super) fn between_take_steps() {
        let step = TAKE_STEPS.with(|steps| steps.borrow_mut().pop_front());
        if let Some(Some(action)) = step {
            action();
        }
    }

    /// Takes the journals of a host while a second window takes them at one step of the
    /// first take.
    ///
    /// @param step 0: after the first take marked its name; 1: after its rename.
    /// @return the rows the first and the second window got.
    fn take_twice_at(step: usize) -> (usize, usize) {
        let folder = temp_folder(&format!("take-race-{step}"));
        let root = temp_folder(&format!("take-race-{step}-root"));
        let instances = Instances {
            root: root.clone(),
            own: "instance-own".to_owned(),
        };
        std::fs::write(
            folder.join("instance-dead-w1.toml"),
            to_text(&journal("profile/ab12", 5)).unwrap(),
        )
        .unwrap();
        let second = std::rc::Rc::new(std::cell::RefCell::new(None));
        let kept = second.clone();
        let (second_folder, second_instances) = (folder.clone(), instances.clone());
        TAKE_STEPS.with(|steps| {
            let mut steps = steps.borrow_mut();
            for _ in 0..step {
                steps.push_back(None);
            }
            steps.push_back(Some(Box::new(move || {
                *kept.borrow_mut() = Some(take(&second_folder, &second_instances, "profile/ab12"));
            }) as Box<dyn FnOnce()>));
        });
        let first = take(&folder, &instances, "profile/ab12");
        TAKE_STEPS.with(|steps| steps.borrow_mut().clear());
        let second = second.borrow_mut().take().unwrap();
        let counts = (first.rows.len(), second.rows.len());
        drop(first);
        drop(second);
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        counts
    }

    #[test]
    fn two_windows_taking_at_once_never_both_get_the_rows() {
        assert_eq!(
            take_twice_at(0),
            (0, 1),
            "the second window renamed it first; the first one's rename fails"
        );
        assert_eq!(
            take_twice_at(1),
            (1, 0),
            "the taken name is in use, so the second window leaves it"
        );
    }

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
                    part: Some("/home/a/.penssh-tmp/0123456789abcdef.penssh-part".to_owned()),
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
    fn rows_that_cannot_be_written_as_text_are_never_settled() {
        // A journal no write has reached yet, whose rows cannot become text.
        let unwritable = journal("profile/ab12", 5);
        let throttle = Throttle::default();
        assert!(
            !throttle.settled_as(&unwritable, None),
            "taken journals stay while their rows are not on disk"
        );
        // The same rows once written are settled.
        let mut throttle = Throttle::default();
        let write = throttle.decide(&unwritable, Instant::now(), true).unwrap();
        throttle.confirm(&write);
        assert!(throttle.settled(&unwritable));
    }

    #[test]
    fn the_throttle_writes_changes_at_once_and_bytes_every_2_s() {
        let start = Instant::now();
        let mut throttle = Throttle::default();
        let first = journal("profile/ab12", 1_000);
        let write = throttle.decide(&first, start, false).unwrap();
        assert!(matches!(write, Write::Save(_)));
        assert_eq!(throttle.decide(&first, start, false), None, "in flight");
        throttle.confirm(&write);
        assert!(throttle.settled(&first));
        assert_eq!(
            throttle.decide(&first, start, false),
            None,
            "nothing changed"
        );
        // Only bytes moved: not before 2 s, unless forced.
        let moved = journal("profile/ab12", 2_000);
        assert!(throttle.settled(&moved), "the rows on disk are the same");
        let soon = start + Duration::from_millis(500);
        assert_eq!(throttle.decide(&moved, soon, false), None);
        let write = throttle.decide(&moved, soon, true).unwrap();
        throttle.confirm(&write);
        let more = journal("profile/ab12", 3_000);
        assert_eq!(throttle.decide(&more, soon, false), None);
        let later = soon + Duration::from_secs(2);
        let write = throttle.decide(&more, later, false).unwrap();
        throttle.confirm(&write);
        // A row paused: written at once.
        let mut paused = more.clone();
        paused.rows[0].paused = true;
        assert!(!throttle.settled(&paused));
        let write = throttle.decide(&paused, later, false).unwrap();
        assert!(matches!(&write, Write::Save(text) if text.contains("paused = true")));
        // The write failed: tried again, but not before 2 s.
        throttle.failed(&write);
        assert!(!throttle.settled(&paused));
        let retry = later + Duration::from_secs(2);
        assert_eq!(
            throttle.decide(&paused, retry, false),
            Some(write.clone()),
            "the failed write comes again"
        );
        throttle.confirm(&write);
        // No row left: the file goes, once.
        let mut empty = paused.clone();
        empty.rows.clear();
        let delete = throttle.decide(&empty, retry, false);
        assert_eq!(delete, Some(Write::Delete));
        throttle.confirm(&Write::Delete);
        assert_eq!(throttle.decide(&empty, retry, false), None);
        assert!(throttle.settled(&empty));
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
        let destination = crate::sftp::Folder::from_local_path(&folder).unwrap();
        download.rows[0].drive = destination.drive;
        download.rows[0].folder = destination.parts;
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

    #[test]
    fn only_part_files_where_penssh_puts_them_and_plain_names_pass_the_check() {
        let good = journal("profile/ab12", 5);
        assert_eq!(
            check_row(&good.rows[0]),
            Ok(()),
            "a part in the server temp folder"
        );
        let with_part = |part: &str| {
            let mut row = good.rows[0].clone();
            row.files[0].part = Some(part.to_owned());
            row
        };
        assert!(check_row(&with_part("/srv/.big.mp4.penssh-part")).is_ok());
        let mut download = with_part(r"D:\Down\big.mp4.penssh-part");
        download.upload = false;
        download.drive = "D:".to_owned();
        download.folder = vec!["Down".to_owned()];
        assert!(check_row(&download).is_ok());
        let mut kept_both = download.clone();
        kept_both.files[0].answer.as_mut().unwrap().name = "big (1).mp4".to_owned();
        kept_both.files[0].part = Some(r"D:\Down\big (1).mp4.penssh-part".to_owned());
        assert!(check_row(&kept_both).is_ok(), "the name an answer gave");

        let mut tampered = download.clone();
        tampered.files[0].part = Some(r"C:\Users\me\Documents\thesis.docx".to_owned());
        assert!(check_row(&tampered).is_err());
        tampered.files[0].part = Some(r"C:\Users\me\Documents\thesis.docx.penssh-part".to_owned());
        assert!(check_row(&tampered).is_err(), "not next to the file");
        for part in [
            "/etc/.passwd.penssh-part",
            "/srv/../etc/.big.mp4.penssh-part",
            "/home/a/.penssh-tmp/../x.penssh-part",
            "/home/a/.penssh-tmp/a/b.penssh-part",
            "/home/a/other/0f.penssh-part",
            "/home/a/.penssh-tmp/0f.penssh-part",
            "/home/a/.penssh-tmp/0123456789ABCDEF.penssh-part",
            "/home/a/.penssh-tmp/0123456789abcdeg.penssh-part",
            "/home/a/.penssh-tmp/.0123456789abcdef.penssh-part",
        ] {
            assert!(check_row(&with_part(part)).is_err(), "{part}");
        }
        // A `:` on this PC names an alternate data stream of another file; on the server it is
        // a plain name.
        let mut stream = download.clone();
        stream.files[0].relative = vec!["thesis.docx:s".to_owned()];
        stream.files[0].answer.as_mut().unwrap().name = "thesis.docx:s".to_owned();
        stream.files[0].part = Some(r"D:\Down\thesis.docx:s.penssh-part".to_owned());
        assert!(check_row(&stream).is_err(), "a stream name on this PC");
        for name in ["a<b", "a>b", "a\"b", "a|b", "a?b", "a*b", "a\u{1}b"] {
            let mut odd = download.clone();
            odd.files[0].relative = vec![name.to_owned()];
            assert!(check_row(&odd).is_err(), "{name}");
            let mut folder = download.clone();
            folder.folder = vec![name.to_owned()];
            assert!(check_row(&folder).is_err(), "{name}");
        }
        let mut colon = good.rows[0].clone();
        colon.files[0].relative = vec!["12:30.log".to_owned()];
        colon.files[0].answer.as_mut().unwrap().name = "12:30.log".to_owned();
        colon.files[0].part = Some("/srv/.12:30.log.penssh-part".to_owned());
        assert!(check_row(&colon).is_ok(), "an upload name with a colon");
        let mut escaping = good.rows[0].clone();
        escaping.files[0].answer.as_mut().unwrap().name = r"..\..\x".to_owned();
        assert!(check_row(&escaping).is_err());
        let mut escaping = good.rows[0].clone();
        escaping.files[0].relative = vec!["..".to_owned(), "x".to_owned()];
        assert!(check_row(&escaping).is_err());
        let mut escaping = good.rows[0].clone();
        escaping.folder = vec!["srv/../etc".to_owned()];
        assert!(check_row(&escaping).is_err());
        let mut no_drive = download;
        no_drive.drive = r"\\server".to_owned();
        assert!(check_row(&no_drive).is_err());
    }

    #[test]
    fn a_profile_delete_never_deletes_a_file_a_tampered_journal_names() {
        let folder = temp_folder("tampered");
        let root = temp_folder("tampered-root");
        let instances = Instances {
            root: root.clone(),
            own: "instance-own".to_owned(),
        };
        let precious = folder.join("thesis.docx");
        std::fs::write(&precious, b"years of work").unwrap();
        let mut tampered = journal("profile/ab12", 4);
        tampered.rows[0].upload = false;
        tampered.rows[0].drive = "C:".to_owned();
        tampered.rows[0].files[0].part = Some(precious.to_string_lossy().into_owned());
        std::fs::write(
            folder.join("instance-dead-w1.toml"),
            to_text(&tampered).unwrap(),
        )
        .unwrap();
        forget_host(&folder, &instances, "profile/ab12");
        assert!(precious.exists());
        assert!(!folder.join("instance-dead-w1.toml").exists());
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_profile_delete_takes_this_process_closed_windows_journals_too() {
        let folder = temp_folder("own-closed");
        let root = temp_folder("own-closed-root");
        let _serial = OWN_INSTANCE_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The engine makes and locks this process's instance folder, as the app does.
        let mut engine = Engine::start().unwrap();
        engine.open_edit_temp(root.clone()).unwrap();
        let instances = profile_instances(root.clone());
        assert!(
            engine
                .edit_temp()
                .is_some_and(|own| !instances.own.is_empty() && own.ends_with(&instances.own)),
            "a profile delete knows this process's instance"
        );
        let text = to_text(&journal("profile/ab12", 5)).unwrap();
        let open = new_window_path(&folder, &instances.own);
        std::fs::write(&open, &text).unwrap();
        let closed = new_window_path(&folder, &instances.own);
        std::fs::write(&closed, &text).unwrap();
        release(&closed);
        forget_host(&folder, &instances, "profile/ab12");
        assert!(!closed.exists(), "a closed window's journal is left over");
        assert!(open.exists(), "an open window keeps its journal");
        release(&open);
        drop(engine);
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn taken_files_no_window_kept_are_free_again() {
        let folder = temp_folder("untaken");
        let root = temp_folder("untaken-root");
        let instances = Instances {
            root: root.clone(),
            own: "instance-own".to_owned(),
        };
        std::fs::write(
            folder.join("instance-dead-w1.toml"),
            to_text(&journal("profile/ab12", 5)).unwrap(),
        )
        .unwrap();
        let taken = take(&folder, &instances, "profile/ab12");
        assert_eq!(taken.files.len(), 1);
        assert!(take(&folder, &instances, "profile/ab12").files.is_empty());
        // The window closed before it took the rows over.
        drop(taken);
        let again = take(&folder, &instances, "profile/ab12");
        assert_eq!(again.rows.len(), 1, "the rows are not lost");
        drop(again);
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
