//! Remote files opened for editing (docs/spec.md, Milestone 7, "Opening files"): the copies in
//! `%LOCALAPPDATA%\penssh\temp\<instance>\<16 random hex>\<name>`, the watch that notices a save, the
//! "changed on the server" question (screen 2.2b) and the Editing rows of the Queue tab.
//!
//! Like the queue, this is plain state without I/O: the window's task
//! (`sftp/transfers/editing.rs`) downloads, looks at the copies once a second, checks the server
//! and uploads, and tells [`Edits`] what happened. The few functions that touch the disk
//! ([`read_copy`], [`InstanceFolder::claim`], [`clean_temp_root`]) block and run in `spawn_blocking`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use super::queue::{self, QueueRow, RowIcon, RowId, RowState};
use crate::sftp::Folder;
use crate::sftp::remote::join;

/// How often the copies are looked at.
pub const WATCH_EVERY: Duration = Duration::from_secs(1);
/// A changed copy must stay the same this long before its save is uploaded.
pub const STABLE_FOR: Duration = Duration::from_secs(1);
/// The note after the name of an Editing row.
pub const NOTE: &str = "open for editing, saves are uploaded";

/// The size and modified time of an opened copy on this PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyFacts {
    pub size: u64,
    /// The full modified time, so two saves in one second still differ.
    pub modified: Option<SystemTime>,
}

impl CopyFacts {
    /// The modified time in whole seconds, as the upload sets it on the server.
    ///
    /// @return seconds since 1970, or None without a time.
    pub fn modified_seconds(&self) -> Option<i64> {
        self.modified.and_then(super::walk::unix_seconds)
    }
}

/// The size and modified time of the opened file on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteFacts {
    pub size: u64,
    /// Seconds since 1970, or None when the server gives no time.
    pub modified: Option<i64>,
}

/// Tells whether the server's file is still the one a row last downloaded or uploaded: the
/// same size and modified time. A file that is gone, or one never seen, has changed.
///
/// @param remembered the file as the row last downloaded or uploaded it.
/// @param server the file on the server now, or None when it is gone.
/// @return true when a save may replace it without asking.
pub fn server_unchanged(remembered: Option<RemoteFacts>, server: Option<RemoteFacts>) -> bool {
    remembered.is_some() && remembered == server
}

/// Reads an opened copy's size and modified time, and tries to open it for reading (an app
/// that is still writing it may hold it locked). Blocks: run it in `spawn_blocking`.
///
/// @param path the copy.
/// @return the facts and whether the copy opens for reading, or None when it cannot be read.
pub fn read_copy(path: &Path) -> Option<(CopyFacts, bool)> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let facts = CopyFacts {
        size: metadata.len(),
        modified: metadata.modified().ok(),
    };
    let readable = std::fs::File::open(path).is_ok();
    Some((facts, readable))
}

/// A new folder for one opened copy: `<root>\<16 random hex>`.
///
/// @param root this process's folder of opened files (its instance folder).
/// @return the folder's path (not created yet).
pub fn new_copy_folder(root: &Path) -> PathBuf {
    root.join(crate::profiles::new_id(&[]))
}

/// The start of the name of a PenSSH process's own folder under the temp root.
const INSTANCE_PREFIX: &str = "instance-";
/// The end of the name of an instance's lock file, next to its folder.
const LOCK_SUFFIX: &str = ".lock";

/// The folder of this PenSSH process's opened copies: `<root>\instance-<16 random hex>`.
///
/// It is marked as in use by `<root>\instance-<hex>.lock`, a file this process keeps open
/// without sharing for as long as it holds the value. Windows closes the handle when the
/// process ends, crash included, so a lock that can be opened means its owner is gone; a
/// reused process id changes nothing. The lock file is made before the folder, so a folder
/// without its lock file is left over. Dropping the value (a normal exit) deletes the folder
/// and the lock file.
#[derive(Debug)]
pub struct InstanceFolder {
    folder: PathBuf,
    lock_path: PathBuf,
    lock: Option<std::fs::File>,
}

impl InstanceFolder {
    /// Makes and locks a new instance folder under the temp root. Blocks (one file and one
    /// folder).
    ///
    /// @param root the temp root (`%LOCALAPPDATA%\penssh\temp`), made when missing.
    /// @return the folder, or why it could not be made.
    pub fn claim(root: &Path) -> std::io::Result<InstanceFolder> {
        std::fs::create_dir_all(root)?;
        let name = format!("{INSTANCE_PREFIX}{}", crate::profiles::new_id(&[]));
        let lock_path = root.join(format!("{name}{LOCK_SUFFIX}"));
        let lock = open_lock(&lock_path, true)?;
        let folder = root.join(&name);
        std::fs::create_dir(&folder)?;
        Ok(InstanceFolder {
            folder,
            lock_path,
            lock: Some(lock),
        })
    }

    /// The folder of this process's copies.
    ///
    /// @return the folder.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The folder's name, which the clean-up skips.
    ///
    /// @return the name.
    pub fn name(&self) -> String {
        self.folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

impl Drop for InstanceFolder {
    fn drop(&mut self) {
        // Only the instance that still holds its lock deletes. A copy its app still holds
        // stays until a later start finds the folder free.
        let Some(lock) = self.lock.take() else {
            return;
        };
        drop(lock);
        let _ = std::fs::remove_dir_all(&self.folder);
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

/// Opens an instance lock file without sharing: nobody else can open or delete it meanwhile.
///
/// @param path the lock file.
/// @param create true to make a new one (it must not exist yet).
/// @return the open file, or the error (a sharing violation while its owner runs).
fn open_lock(path: &Path, create: bool) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(create)
        .share_mode(0)
        .open(path)
}

/// Tells whether the PenSSH process of an instance still runs: its lock file is there and
/// cannot be opened. Blocks.
///
/// @param root the temp root.
/// @param instance the instance folder's name.
/// @return true while it runs.
pub fn instance_runs(root: &Path, instance: &str) -> bool {
    let lock = root.join(format!("{instance}{LOCK_SUFFIX}"));
    lock.exists() && open_lock(&lock, false).is_err()
}

/// Cleans the temp root of opened files at start: deletes the folders of PenSSH processes that
/// no longer run (their lock opens, or their lock file is gone) and every entry that is not an
/// instance folder or lock (such as `<16 hex>` folders of the layout before instance folders).
/// A running instance's folder and lock, and `own`, are never touched. A copy still locked by
/// its app stays until a later start. Blocks.
///
/// @param root the temp root; it is kept.
/// @param own the name of this process's instance folder.
/// @return how many entries could not be deleted.
pub fn clean_temp_root(root: &Path, own: &str) -> usize {
    let Ok(reader) = std::fs::read_dir(root) else {
        return 0;
    };
    let own_lock = format!("{own}{LOCK_SUFFIX}");
    let mut left = 0;
    for item in reader.filter_map(Result::ok) {
        let name = item.file_name().to_string_lossy().into_owned();
        if name == own || name == own_lock {
            continue;
        }
        let path = item.path();
        let is_folder = item.file_type().is_ok_and(|kind| kind.is_dir());
        let instance_of_lock = name
            .strip_suffix(LOCK_SUFFIX)
            .filter(|instance| instance.starts_with(INSTANCE_PREFIX) && !is_folder);
        let removed = if let Some(instance) = instance_of_lock {
            remove_dead_instance(root, instance, &path)
        } else if name.starts_with(INSTANCE_PREFIX) && is_folder {
            if root.join(format!("{name}{LOCK_SUFFIX}")).exists() {
                // Its lock file decides.
                Ok(())
            } else {
                std::fs::remove_dir_all(&path)
            }
        } else if is_folder {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if removed.is_err() {
            left += 1;
        }
    }
    left
}

/// Deletes an instance's folder and lock file when its process no longer runs.
///
/// @param root the temp root.
/// @param instance the instance folder's name.
/// @param lock_path its lock file.
/// @return Ok when it is gone or still in use; the error when it could not be deleted.
fn remove_dead_instance(root: &Path, instance: &str, lock_path: &Path) -> std::io::Result<()> {
    let Ok(lock) = open_lock(lock_path, false) else {
        // In use by its running process (or already gone).
        return Ok(());
    };
    let removed = match std::fs::remove_dir_all(root.join(instance)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    drop(lock);
    std::fs::remove_file(lock_path)?;
    removed
}

/// Notices a save of an opened copy: its size or time changes, then stays the same for
/// [`STABLE_FOR`] while the copy opens for reading.
#[derive(Debug, Clone)]
pub struct Watch {
    /// The copy as it was last handled (downloaded, uploaded or left out).
    known: CopyFacts,
    /// A change seen, and since when it has stayed the same.
    seen: Option<(CopyFacts, Instant)>,
}

impl Watch {
    /// Starts watching a copy.
    ///
    /// @param known the copy as it is now.
    /// @return the watch.
    pub fn new(known: CopyFacts) -> Watch {
        Watch { known, seen: None }
    }

    /// One look at the copy.
    ///
    /// @param facts what the copy is now, or None when it cannot be read.
    /// @param readable the copy opens for reading.
    /// @param now the time.
    /// @return the save to upload, once; None while nothing changed or the change is not stable.
    pub fn look(
        &mut self,
        facts: Option<CopyFacts>,
        readable: bool,
        now: Instant,
    ) -> Option<CopyFacts> {
        let Some(facts) = facts else {
            self.seen = None;
            return None;
        };
        if facts == self.known {
            self.seen = None;
            return None;
        }
        match self.seen {
            Some((seen, since)) if seen == facts => {
                if readable && now.saturating_duration_since(since) >= STABLE_FOR {
                    self.known = facts;
                    self.seen = None;
                    return Some(facts);
                }
                None
            }
            _ => {
                self.seen = Some((facts, now));
                None
            }
        }
    }
}

/// An answer of the "changed on the server" dialog (screen 2.2b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditAnswer {
    /// Overwrite the server's file.
    Overwrite,
    /// Keep both: upload the copy under a free name.
    KeepBoth,
    /// Don't upload this save.
    DontUpload,
}

/// The open "changed on the server" question of a window (screen 2.2b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditChangedQuestion {
    /// Sent back with the answer, so a late answer to an older question is ignored.
    pub serial: u64,
    /// The Editing row the save belongs to.
    pub row: RowId,
    pub name: String,
    /// The remote folder as the path box shows it.
    pub folder: String,
    /// The file on the server now, or None when it was deleted.
    pub server: Option<RemoteFacts>,
    pub copy_size: u64,
    pub copy_modified: Option<i64>,
    /// The name Keep both uploads the copy as.
    pub free_name: String,
}

/// Where a save goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveUpload {
    pub row: RowId,
    /// The copy on this PC.
    pub copy: PathBuf,
    pub facts: CopyFacts,
    /// The remote folder's full path.
    pub folder: String,
    /// The name on the server: the original, or the Keep both name.
    pub name: String,
    /// Uploaded to the original path (the remembered server facts follow it).
    pub original: bool,
}

/// Where a row is with its download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The copy waits to be downloaded (at once, or after reconnecting).
    Opening,
    /// The copy is being downloaded.
    Downloading,
    /// The copy is there and watched.
    Watching,
}

/// Where a row is with its latest save.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SaveStep {
    Idle,
    /// The server's file is compared with the remembered facts, for this save.
    Checking(CopyFacts),
    /// The 2.2b question waits for an answer.
    Asking(EditChangedQuestion),
    Uploading,
}

/// One opened file.
#[derive(Debug, Clone)]
pub struct EditRow {
    pub id: RowId,
    /// The remote file's full path.
    pub remote_path: String,
    /// The remote folder's full path.
    pub folder: String,
    pub name: String,
    /// The folder of the copy: `<temp>\<16 random hex>`.
    pub copy_folder: PathBuf,
    /// The bytes downloaded so far; the download job adds to it.
    pub progress: Arc<AtomicU64>,
    phase: Phase,
    /// The remote size (known once the download starts).
    size: u64,
    /// The server's file as this row last downloaded or uploaded it.
    remote: Option<RemoteFacts>,
    watch: Option<Watch>,
    /// A save that is not uploaded yet.
    pending: Option<CopyFacts>,
    save: SaveStep,
    /// "12:47": the time of the last uploaded save.
    saved_at: Option<String>,
    /// The last save could not be uploaded.
    failed: bool,
}

impl EditRow {
    /// The copy's full path.
    ///
    /// @return the path.
    pub fn copy(&self) -> PathBuf {
        self.copy_folder.join(&self.name)
    }

    /// The server's file as this row last downloaded or uploaded it.
    ///
    /// @return the facts, or None before the download.
    pub fn remembered(&self) -> Option<RemoteFacts> {
        self.remote
    }

    /// Tells whether the copy is downloaded (and can be opened again).
    ///
    /// @return true while it is watched.
    pub fn is_open(&self) -> bool {
        self.phase == Phase::Watching
    }

    /// The row as the Queue tab shows it.
    ///
    /// @param connected the window is connected.
    /// @return the row.
    fn view(&self, connected: bool) -> QueueRow {
        let status = match (self.phase, &self.save) {
            (Phase::Opening | Phase::Downloading, _) if !connected => "Paused".to_owned(),
            (Phase::Opening | Phase::Downloading, _) => "Opening…".to_owned(),
            (Phase::Watching, SaveStep::Checking(_) | SaveStep::Uploading) => "Saving…".to_owned(),
            (Phase::Watching, SaveStep::Asking(_)) => "Asking…".to_owned(),
            (Phase::Watching, SaveStep::Idle) if self.pending.is_some() => "Paused".to_owned(),
            (Phase::Watching, SaveStep::Idle) if self.failed => "Not saved".to_owned(),
            (Phase::Watching, SaveStep::Idle) => match &self.saved_at {
                Some(time) => format!("Saved {time}"),
                None => "Watching".to_owned(),
            },
        };
        let (bytes_done, finished) = if self.phase == Phase::Watching {
            (self.size, true)
        } else {
            (self.progress.load(Ordering::Relaxed).min(self.size), false)
        };
        QueueRow {
            id: self.id,
            icon: RowIcon::Edit,
            name: self.name.clone(),
            note: NOTE.to_owned(),
            state: RowState::Editing,
            status,
            progress: queue::fraction(bytes_done, self.size, finished),
            size: if self.size > 0 || finished {
                queue::format_size(self.size)
            } else {
                String::new()
            },
            speed: String::new(),
            buttons: queue::buttons_for(RowState::Editing),
            bytes_done,
            bytes_total: self.size,
            speed_bytes: 0,
            files_done: 0,
            files_total: 0,
            files_known: true,
            waiting_for_connection: false,
        }
    }
}

/// The opened files of one window.
#[derive(Debug, Default)]
pub struct Edits {
    rows: Vec<EditRow>,
    serial: u64,
}

impl Edits {
    /// No opened files.
    ///
    /// @return the list.
    pub fn new() -> Edits {
        Edits::default()
    }

    /// The opened files.
    ///
    /// @return the rows in the order they were opened.
    pub fn rows(&self) -> &[EditRow] {
        &self.rows
    }

    /// One opened file.
    ///
    /// @param row the row.
    /// @return the row, or None when it is gone.
    pub fn row(&self, row: RowId) -> Option<&EditRow> {
        self.rows.iter().find(|candidate| candidate.id == row)
    }

    /// The row of a remote path that is already open.
    ///
    /// @param remote_path the remote file's full path.
    /// @return the row, or None.
    pub fn find_path(&self, remote_path: &str) -> Option<&EditRow> {
        self.rows
            .iter()
            .find(|candidate| candidate.remote_path == remote_path)
    }

    /// Adds a file to open; it waits for its download.
    ///
    /// @param id the row id (from the queue, so rows keep the order they were picked in).
    /// @param folder the remote folder.
    /// @param name the file name.
    /// @param copy_folder the new folder of the copy.
    pub fn add(&mut self, id: RowId, folder: &Folder, name: &str, copy_folder: PathBuf) {
        let folder_text = folder.text();
        self.rows.push(EditRow {
            id,
            remote_path: join(&folder_text, name),
            folder: folder_text,
            name: name.to_owned(),
            copy_folder,
            progress: Arc::new(AtomicU64::new(0)),
            phase: Phase::Opening,
            size: 0,
            remote: None,
            watch: None,
            pending: None,
            save: SaveStep::Idle,
            saved_at: None,
            failed: false,
        });
    }

    /// The rows whose copy must be downloaded now; they are marked as downloading.
    ///
    /// @return the row ids.
    pub fn start_downloads(&mut self) -> Vec<RowId> {
        let mut started = Vec::new();
        for row in &mut self.rows {
            if row.phase == Phase::Opening {
                row.phase = Phase::Downloading;
                row.progress.store(0, Ordering::Relaxed);
                started.push(row.id);
            }
        }
        started
    }

    /// The remote size of a row's file, as its download found it.
    ///
    /// @param row the row.
    /// @param size the size.
    pub fn set_size(&mut self, row: RowId, size: u64) {
        if let Some(found) = self.row_mut(row) {
            found.size = size;
        }
    }

    /// The copy is downloaded: the row is watched from now on.
    ///
    /// @param row the row.
    /// @param remote the server's file as it was downloaded.
    /// @param copy the copy as it is now.
    /// @return true when the row is still there.
    pub fn opened(&mut self, row: RowId, remote: RemoteFacts, copy: CopyFacts) -> bool {
        let Some(found) = self.row_mut(row) else {
            return false;
        };
        found.phase = Phase::Watching;
        found.size = remote.size;
        found.remote = Some(remote);
        found.watch = Some(Watch::new(copy));
        true
    }

    /// A download was stopped by a lost connection: the row waits to download again.
    ///
    /// @param row the row.
    pub fn download_stopped(&mut self, row: RowId) {
        if let Some(found) = self.row_mut(row)
            && found.phase == Phase::Downloading
        {
            found.phase = Phase::Opening;
        }
    }

    /// Removes a row (Stop, or a download that failed).
    ///
    /// @param row the row.
    /// @return the row, or None when it was gone.
    pub fn remove(&mut self, row: RowId) -> Option<EditRow> {
        let index = self.rows.iter().position(|candidate| candidate.id == row)?;
        Some(self.rows.remove(index))
    }

    /// The watched copies, for a look at the disk.
    ///
    /// @return (row, copy path) of the rows that are watched.
    pub fn watched(&self) -> Vec<(RowId, PathBuf)> {
        self.rows
            .iter()
            .filter(|row| row.watch.is_some())
            .map(|row| (row.id, row.copy()))
            .collect()
    }

    /// The result of a look at a copy. A new save that comes while the 2.2b question is open
    /// replaces the save it asks about: the question gets the new copy's facts and a new
    /// serial, so an answer to the older question is ignored.
    ///
    /// @param row the row.
    /// @param facts what the copy is now, or None when it cannot be read.
    /// @param readable the copy opens for reading.
    /// @param now the time.
    /// @return true when a new save waits to be uploaded.
    pub fn looked(
        &mut self,
        row: RowId,
        facts: Option<CopyFacts>,
        readable: bool,
        now: Instant,
    ) -> bool {
        let next_serial = self.serial + 1;
        let Some(found) = self.row_mut(row) else {
            return false;
        };
        let Some(watch) = found.watch.as_mut() else {
            return false;
        };
        let Some(save) = watch.look(facts, readable, now) else {
            return false;
        };
        found.pending = Some(save);
        let mut asked_again = false;
        if let SaveStep::Asking(question) = &mut found.save {
            question.serial = next_serial;
            question.copy_size = save.size;
            question.copy_modified = save.modified_seconds();
            asked_again = true;
        }
        if asked_again {
            self.serial = next_serial;
        }
        true
    }

    /// The saves to check against the server now; their rows are marked as checking. A row
    /// with a save on its way waits until it ends.
    ///
    /// @return (row, remote path) of each save to check.
    pub fn start_checks(&mut self) -> Vec<(RowId, String)> {
        let mut started = Vec::new();
        for row in &mut self.rows {
            if row.phase != Phase::Watching || row.save != SaveStep::Idle {
                continue;
            }
            if let Some(save) = row.pending {
                row.save = SaveStep::Checking(save);
                started.push((row.id, row.remote_path.clone()));
            }
        }
        started
    }

    /// The server's file is compared with what this row last downloaded or uploaded.
    ///
    /// @param row the row.
    /// @param server the server's file now, or None when it is gone.
    /// @return true when it is unchanged (the save goes to the original path).
    pub fn unchanged(&self, row: RowId, server: Option<RemoteFacts>) -> bool {
        self.row(row)
            .is_some_and(|found| server_unchanged(found.remote, server))
    }

    /// The upload of a row's waiting save to its original path; the row is marked as
    /// uploading.
    ///
    /// @param row the row.
    /// @return the upload, or None when the row has no waiting save.
    pub fn upload_original(&mut self, row: RowId) -> Option<SaveUpload> {
        let found = self.row_mut(row)?;
        let facts = found.pending?;
        found.save = SaveStep::Uploading;
        Some(SaveUpload {
            row,
            copy: found.copy(),
            facts,
            folder: found.folder.clone(),
            name: found.name.clone(),
            original: true,
        })
    }

    /// The server's file changed since this row's last download or upload: the 2.2b question
    /// waits for an answer.
    ///
    /// @param row the row.
    /// @param server the server's file now, or None when it was deleted.
    /// @param free_name the name Keep both uploads as.
    pub fn ask(&mut self, row: RowId, server: Option<RemoteFacts>, free_name: String) {
        self.serial += 1;
        let serial = self.serial;
        let Some(found) = self.row_mut(row) else {
            return;
        };
        let Some(copy) = found.pending else {
            found.save = SaveStep::Idle;
            return;
        };
        found.save = SaveStep::Asking(EditChangedQuestion {
            serial,
            row,
            name: found.name.clone(),
            folder: found.folder.clone(),
            server,
            copy_size: copy.size,
            copy_modified: copy.modified_seconds(),
            free_name,
        });
    }

    /// The open 2.2b question: the first row that asks.
    ///
    /// @return the question, or None.
    pub fn question(&self) -> Option<EditChangedQuestion> {
        self.rows.iter().find_map(|row| match &row.save {
            SaveStep::Asking(question) => Some(question.clone()),
            _ => None,
        })
    }

    /// Answers the open 2.2b question.
    ///
    /// @param serial the question's serial; a stale one is ignored.
    /// @param answer the chosen option.
    /// @return the upload to start, or None for Don't upload this save (or a stale serial).
    pub fn answer(&mut self, serial: u64, answer: EditAnswer) -> Option<SaveUpload> {
        let found = self.rows.iter_mut().find(
            |row| matches!(&row.save, SaveStep::Asking(question) if question.serial == serial),
        )?;
        let SaveStep::Asking(question) = std::mem::replace(&mut found.save, SaveStep::Idle) else {
            return None;
        };
        let facts = found.pending?;
        let (name, original) = match answer {
            EditAnswer::Overwrite => (found.name.clone(), true),
            EditAnswer::KeepBoth => (question.free_name, false),
            EditAnswer::DontUpload => {
                found.pending = None;
                return None;
            }
        };
        found.save = SaveStep::Uploading;
        Some(SaveUpload {
            row: found.id,
            copy: found.copy(),
            facts,
            folder: found.folder.clone(),
            name,
            original,
        })
    }

    /// A save's upload or check ended. A newer save that came while it ran stays and is
    /// uploaded next.
    ///
    /// @param row the row.
    /// @param uploaded the copy's facts the upload was for.
    /// @param result for an upload to the original path, the server's file after it (None
    ///   for Keep both); or the reason it failed.
    /// @param time "12:47", the time it was uploaded.
    pub fn save_ended(
        &mut self,
        row: RowId,
        uploaded: CopyFacts,
        result: Result<Option<RemoteFacts>, String>,
        time: &str,
    ) {
        let Some(found) = self.row_mut(row) else {
            return;
        };
        found.save = SaveStep::Idle;
        if found.pending == Some(uploaded) {
            found.pending = None;
        }
        match result {
            Ok(remote) => {
                if let Some(remote) = remote {
                    found.remote = Some(remote);
                }
                found.failed = false;
                found.saved_at = Some(time.to_owned());
            }
            Err(_) => found.failed = true,
        }
    }

    /// The check of a save failed: the row says "Not saved" until the next save; a newer
    /// save that came during the check stays.
    ///
    /// @param row the row.
    pub fn check_failed(&mut self, row: RowId) {
        let checked = match self.row(row).map(|found| &found.save) {
            Some(SaveStep::Checking(save)) => *save,
            _ => return,
        };
        self.save_ended(row, checked, Err(String::new()), "");
    }

    /// The copy changed while its save was read for the upload, so the server got a mix of
    /// two saves. The row is not marked saved; the newer save (pending already, or found by
    /// the watch, whose known facts are still the older save's) is uploaded next.
    ///
    /// @param row the row.
    /// @param uploaded the copy's facts the upload was for.
    /// @param remote for an upload to the original path, the server's file after it: our own
    ///   write, so the next save does not ask about it.
    pub fn save_overtaken(&mut self, row: RowId, uploaded: CopyFacts, remote: Option<RemoteFacts>) {
        let Some(found) = self.row_mut(row) else {
            return;
        };
        found.save = SaveStep::Idle;
        if found.pending == Some(uploaded) {
            found.pending = None;
        }
        if let Some(remote) = remote {
            found.remote = Some(remote);
        }
    }

    /// A save's check or upload was stopped by a lost connection: the save waits for the
    /// next connection.
    ///
    /// @param row the row.
    pub fn save_stopped(&mut self, row: RowId) {
        if let Some(found) = self.row_mut(row) {
            found.save = SaveStep::Idle;
        }
    }

    /// The connection dropped: open questions go (they are asked again after reconnecting,
    /// if the server's file still differs).
    pub fn disconnected(&mut self) {
        for row in &mut self.rows {
            if matches!(row.save, SaveStep::Asking(_)) {
                row.save = SaveStep::Idle;
            }
        }
    }

    /// The rows as the Queue tab shows them.
    ///
    /// @param connected the window is connected.
    /// @return the rows.
    pub fn views(&self, connected: bool) -> Vec<QueueRow> {
        self.rows.iter().map(|row| row.view(connected)).collect()
    }

    /// One row, to change.
    ///
    /// @param row the row.
    /// @return the row, or None.
    fn row_mut(&mut self, row: RowId) -> Option<&mut EditRow> {
        self.rows.iter_mut().find(|candidate| candidate.id == row)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime};

    use super::{
        CopyFacts, EditAnswer, Edits, InstanceFolder, RemoteFacts, Watch, clean_temp_root,
        new_copy_folder, read_copy,
    };
    use crate::sftp::Folder;
    use crate::transfer::queue::{RowButton, RowIcon, RowState};

    /// A temporary folder for one test.
    ///
    /// @param name the test's name.
    /// @return the folder, created empty.
    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "penssh-edit-test-{name}-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// Sets a file's modified time.
    ///
    /// @param path the file.
    /// @param seconds seconds since 1970.
    fn set_time(path: &Path, seconds: u64) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn the_watch_uploads_a_save_once_it_stays_the_same_for_a_second() {
        let folder = temp_folder("watch");
        let copy = folder.join("config.php");
        std::fs::write(&copy, b"<?php // first").unwrap();
        set_time(&copy, 1_700_000_000);
        let start = Instant::now();
        let (known, readable) = read_copy(&copy).unwrap();
        assert!(readable);
        let mut watch = Watch::new(known);
        let look = |watch: &mut Watch, after: u64| {
            let (facts, readable) = read_copy(&copy).unwrap();
            watch.look(Some(facts), readable, start + Duration::from_millis(after))
        };
        assert_eq!(look(&mut watch, 1_000), None, "nothing changed");
        // A save: the size and time change.
        std::fs::write(&copy, b"<?php // second save").unwrap();
        set_time(&copy, 1_700_000_100);
        assert_eq!(
            look(&mut watch, 2_000),
            None,
            "just changed: not stable yet"
        );
        assert_eq!(
            look(&mut watch, 2_500),
            None,
            "stable for only half a second"
        );
        let save = look(&mut watch, 3_000).expect("stable for a second: upload");
        assert_eq!(save.size, 20);
        assert_eq!(save.modified_seconds(), Some(1_700_000_100));
        assert_eq!(
            look(&mut watch, 4_000),
            None,
            "the same save is uploaded once"
        );
        // Another save that changes again before it settles waits for the last change.
        std::fs::write(&copy, b"<?php // third").unwrap();
        set_time(&copy, 1_700_000_200);
        assert_eq!(look(&mut watch, 5_000), None);
        std::fs::write(&copy, b"<?php // fourth!").unwrap();
        set_time(&copy, 1_700_000_201);
        assert_eq!(
            look(&mut watch, 6_000),
            None,
            "changed again: the second starts over"
        );
        assert!(look(&mut watch, 7_000).is_some());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_watch_waits_while_the_copy_is_locked_or_gone() {
        let start = Instant::now();
        let known = CopyFacts {
            size: 10,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(100)),
        };
        let saved = CopyFacts {
            size: 12,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(200)),
        };
        let mut watch = Watch::new(known);
        assert_eq!(watch.look(Some(saved), false, start), None);
        assert_eq!(
            watch.look(Some(saved), false, start + Duration::from_secs(2)),
            None,
            "an app still holds the copy"
        );
        assert_eq!(
            watch.look(None, false, start + Duration::from_secs(3)),
            None,
            "the copy cannot be read"
        );
        assert_eq!(
            watch.look(Some(saved), true, start + Duration::from_secs(4)),
            None,
            "seen again after a gap: the second starts over"
        );
        assert_eq!(
            watch.look(Some(saved), true, start + Duration::from_secs(5)),
            Some(saved)
        );
    }

    /// Ends an instance the way a crash does: its lock is let go, its folder and lock file stay.
    ///
    /// @param instance the instance.
    fn crash(mut instance: InstanceFolder) {
        drop(instance.lock.take());
    }

    #[test]
    fn the_clean_up_keeps_running_instances_and_removes_dead_ones_and_strays() {
        let root = temp_folder("clean");
        let own = InstanceFolder::claim(&root).unwrap();
        assert!(own.name().starts_with("instance-"));
        let own_copy = new_copy_folder(own.folder());
        std::fs::create_dir_all(&own_copy).unwrap();
        std::fs::write(own_copy.join("config.php"), b"x").unwrap();
        // A second PenSSH that still runs: its lock is held.
        let running = InstanceFolder::claim(&root).unwrap();
        std::fs::write(running.folder().join("notes.txt"), b"y").unwrap();
        // A PenSSH that crashed: its lock file is there but nobody holds it.
        let dead = InstanceFolder::claim(&root).unwrap();
        let dead_folder = dead.folder().to_path_buf();
        let dead_lock = root.join(format!("{}.lock", dead.name()));
        std::fs::write(dead_folder.join("report.xlsx"), b"z").unwrap();
        crash(dead);
        assert!(dead_folder.exists() && dead_lock.exists());
        // A folder of the old layout, a stray file, and an instance folder without its lock
        // file (the lock is made first, so this one is left over).
        let old_layout = new_copy_folder(&root);
        std::fs::create_dir_all(&old_layout).unwrap();
        std::fs::write(old_layout.join("report.xlsx"), b"z").unwrap();
        std::fs::write(root.join("stray.txt"), b"z").unwrap();
        let unlocked = root.join("instance-0123456789abcdef");
        std::fs::create_dir_all(&unlocked).unwrap();

        assert_eq!(clean_temp_root(&root, &own.name()), 0);
        assert!(own_copy.join("config.php").exists(), "the own folder stays");
        assert!(
            running.folder().join("notes.txt").exists(),
            "a running instance keeps its folder"
        );
        assert!(!dead_folder.exists(), "a dead instance's folder goes");
        assert!(!dead_lock.exists());
        assert!(!old_layout.exists());
        assert!(!root.join("stray.txt").exists());
        assert!(!unlocked.exists());

        // The running instance's own clean-up never touches the first one's folder either.
        assert_eq!(clean_temp_root(&root, &running.name()), 0);
        assert!(own_copy.join("config.php").exists());

        // A normal exit deletes an instance's folder and lock file.
        let own_folder = own.folder().to_path_buf();
        let own_lock = root.join(format!("{}.lock", own.name()));
        drop(own);
        assert!(!own_folder.exists() && !own_lock.exists());
        drop(running);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        assert_eq!(clean_temp_root(&root.join("missing"), "x"), 0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_copy_its_app_still_holds_stays_until_a_later_start() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = temp_folder("held");
        let own = InstanceFolder::claim(&root).unwrap();
        let dead = InstanceFolder::claim(&root).unwrap();
        let held_path = dead.folder().join("report.xlsx");
        std::fs::write(&held_path, b"y").unwrap();
        crash(dead);
        {
            // An app that still holds the copy without sharing delete.
            let _held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&held_path)
                .unwrap();
            assert_eq!(clean_temp_root(&root, &own.name()), 1);
            assert!(held_path.exists());
        }
        // Its lock file went with the first try; the folder is left over and goes now.
        assert_eq!(clean_temp_root(&root, &own.name()), 0);
        assert!(!held_path.exists());
        drop(own);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An opened file that finished downloading.
    ///
    /// @return the list with row 7 open on `/var/www/shop/config.php`.
    fn opened() -> (Edits, Instant) {
        let mut edits = Edits::new();
        let folder = Folder::from_remote_path("/var/www/shop");
        edits.add(
            7,
            &folder,
            "config.php",
            PathBuf::from(r"C:\temp\0123456789abcdef"),
        );
        assert_eq!(edits.start_downloads(), vec![7]);
        assert!(edits.start_downloads().is_empty(), "started once");
        assert!(edits.opened(7, server(3_482, 1_000), copy(3_482, 1_000)));
        (edits, Instant::now())
    }

    /// The server's file.
    fn server(size: u64, modified: i64) -> RemoteFacts {
        RemoteFacts {
            size,
            modified: Some(modified),
        }
    }

    /// The copy on this PC.
    fn copy(size: u64, modified: u64) -> CopyFacts {
        CopyFacts {
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(modified)),
        }
    }

    /// Lets the watch see a save of the copy.
    fn save(edits: &mut Edits, start: Instant, facts: CopyFacts) {
        assert!(!edits.looked(7, Some(facts), true, start));
        assert!(edits.looked(7, Some(facts), true, start + Duration::from_secs(1)));
    }

    #[test]
    fn an_editing_row_shows_opening_watching_and_saved() {
        let mut edits = Edits::new();
        edits.add(
            3,
            &Folder::from_remote_path("/var/www/shop"),
            "config.php",
            PathBuf::from(r"C:\temp\0123456789abcdef"),
        );
        let row = edits.views(true).remove(0);
        assert_eq!(row.state, RowState::Editing);
        assert_eq!(row.icon, RowIcon::Edit);
        assert_eq!(row.status, "Opening…");
        assert_eq!(row.note, "open for editing, saves are uploaded");
        assert_eq!(row.buttons, vec![RowButton::Stop]);
        assert_eq!(edits.views(false).remove(0).status, "Paused");
        edits.start_downloads();
        edits.set_size(3, 1_000);
        edits.rows()[0]
            .progress
            .store(250, std::sync::atomic::Ordering::Relaxed);
        let row = edits.views(true).remove(0);
        assert!((row.progress - 0.25).abs() < 0.001, "the download progress");
        assert_eq!(row.size, "1000 B");
        edits.download_stopped(3);
        assert_eq!(
            edits.start_downloads(),
            vec![3],
            "downloads again after a stop"
        );
        assert!(edits.opened(3, server(1_000, 5), copy(1_000, 5)));
        assert!(edits.rows()[0].is_open());
        assert_eq!(
            edits.rows()[0].copy(),
            PathBuf::from(r"C:\temp\0123456789abcdef\config.php")
        );
        let row = edits.views(true).remove(0);
        assert_eq!(row.status, "Watching");
        assert!((row.progress - 1.0).abs() < f32::EPSILON);
        assert_eq!(edits.find_path("/var/www/shop/config.php").unwrap().id, 3);
        assert!(edits.find_path("/var/www/shop/other.php").is_none());
    }

    #[test]
    fn an_unchanged_server_file_gets_the_save_and_remembers_it() {
        let (mut edits, start) = opened();
        save(&mut edits, start, copy(3_500, 2_000));
        assert_eq!(
            edits.views(false)[0].status,
            "Paused",
            "waits for the connection"
        );
        let checks = edits.start_checks();
        assert_eq!(checks, vec![(7, "/var/www/shop/config.php".to_owned())]);
        assert!(edits.start_checks().is_empty(), "checked once");
        assert_eq!(edits.views(true)[0].status, "Saving…");
        assert!(edits.unchanged(7, Some(server(3_482, 1_000))));
        let upload = edits.upload_original(7).unwrap();
        assert!(upload.original);
        assert_eq!(upload.name, "config.php");
        assert_eq!(upload.folder, "/var/www/shop");
        assert_eq!(upload.facts.size, 3_500);
        edits.save_ended(7, upload.facts, Ok(Some(server(3_500, 2_000))), "12:47");
        assert_eq!(edits.views(true)[0].status, "Saved 12:47");
        // The next save compares with the uploaded file.
        save(
            &mut edits,
            start + Duration::from_secs(5),
            copy(3_600, 3_000),
        );
        edits.start_checks();
        assert!(edits.unchanged(7, Some(server(3_500, 2_000))));
        assert!(!edits.unchanged(7, Some(server(3_482, 1_000))));
    }

    #[test]
    fn a_server_change_asks_and_only_an_upload_to_the_original_is_remembered() {
        let (mut edits, start) = opened();
        save(&mut edits, start, copy(3_400, 2_000));
        edits.start_checks();
        assert!(!edits.unchanged(7, Some(server(3_600, 1_500))));
        edits.ask(7, Some(server(3_600, 1_500)), "config (1).php".to_owned());
        let question = edits.question().unwrap();
        assert_eq!(question.row, 7);
        assert_eq!(question.name, "config.php");
        assert_eq!(question.folder, "/var/www/shop");
        assert_eq!(question.server, Some(server(3_600, 1_500)));
        assert_eq!(question.copy_size, 3_400);
        assert_eq!(question.copy_modified, Some(2_000));
        assert_eq!(edits.views(true)[0].status, "Asking…");
        assert!(
            edits
                .answer(question.serial + 1, EditAnswer::Overwrite)
                .is_none(),
            "stale"
        );
        // Keep both uploads under the free name and does not update what is remembered.
        let upload = edits.answer(question.serial, EditAnswer::KeepBoth).unwrap();
        assert!(!upload.original);
        assert_eq!(upload.name, "config (1).php");
        assert!(edits.question().is_none());
        edits.save_ended(7, upload.facts, Ok(None), "12:48");
        save(
            &mut edits,
            start + Duration::from_secs(5),
            copy(3_450, 2_100),
        );
        edits.start_checks();
        assert!(
            !edits.unchanged(7, Some(server(3_600, 1_500))),
            "after Keep both the next save asks again"
        );
        // Don't upload this save leaves everything as it was.
        edits.ask(7, Some(server(3_600, 1_500)), "config (2).php".to_owned());
        let question = edits.question().unwrap();
        assert!(
            edits
                .answer(question.serial, EditAnswer::DontUpload)
                .is_none()
        );
        assert_eq!(edits.views(true)[0].status, "Saved 12:48");
        assert!(edits.start_checks().is_empty(), "the save is left out");
        save(
            &mut edits,
            start + Duration::from_secs(10),
            copy(3_460, 2_200),
        );
        edits.start_checks();
        assert!(
            !edits.unchanged(7, Some(server(3_600, 1_500))),
            "asks again"
        );
        // Overwrite goes to the original path and is remembered.
        edits.ask(7, None, "config (2).php".to_owned());
        let question = edits.question().unwrap();
        assert_eq!(question.server, None, "deleted on the server");
        let upload = edits
            .answer(question.serial, EditAnswer::Overwrite)
            .unwrap();
        assert!(upload.original);
        edits.save_ended(7, upload.facts, Ok(Some(server(3_460, 2_200))), "12:50");
        save(
            &mut edits,
            start + Duration::from_secs(15),
            copy(3_470, 2_300),
        );
        edits.start_checks();
        assert!(edits.unchanged(7, Some(server(3_460, 2_200))));
    }

    #[test]
    fn a_failed_upload_and_a_lost_connection_show_on_the_row() {
        let (mut edits, start) = opened();
        save(&mut edits, start, copy(3_400, 2_000));
        edits.start_checks();
        edits.upload_original(7).unwrap();
        edits.save_stopped(7);
        assert_eq!(edits.views(false)[0].status, "Paused", "the save waits");
        assert_eq!(
            edits.start_checks().len(),
            1,
            "checked again after reconnecting"
        );
        edits.ask(7, Some(server(1, 1)), "config (1).php".to_owned());
        edits.disconnected();
        assert!(edits.question().is_none(), "asked again after reconnecting");
        assert_eq!(edits.start_checks().len(), 1);
        let upload = edits.upload_original(7).unwrap();
        edits.save_ended(
            7,
            upload.facts,
            Err("Permission denied.".to_owned()),
            "12:47",
        );
        assert_eq!(edits.views(true)[0].status, "Not saved");
        assert!(edits.remove(7).is_some());
        assert!(edits.remove(7).is_none());
        assert!(edits.views(true).is_empty());
    }

    #[test]
    fn a_save_made_during_an_upload_stays_and_goes_up_next() {
        let (mut edits, start) = opened();
        save(&mut edits, start, copy(3_500, 2_000));
        edits.start_checks();
        let first = edits.upload_original(7).unwrap();
        // The user saves again while the first save is on its way.
        save(
            &mut edits,
            start + Duration::from_secs(5),
            copy(3_600, 2_100),
        );
        assert!(edits.start_checks().is_empty(), "waits for the upload");
        edits.save_ended(7, first.facts, Ok(Some(server(3_500, 2_000))), "12:47");
        assert_eq!(edits.start_checks().len(), 1, "the newer save goes next");
        assert!(edits.unchanged(7, Some(server(3_500, 2_000))));
        let second = edits.upload_original(7).unwrap();
        assert_eq!(second.facts, copy(3_600, 2_100));
        // A failed upload keeps a newer save too.
        save(
            &mut edits,
            start + Duration::from_secs(10),
            copy(3_700, 2_200),
        );
        edits.save_ended(7, second.facts, Err("Permission denied.".to_owned()), "");
        assert_eq!(edits.start_checks().len(), 1);
    }

    #[test]
    fn a_copy_that_changed_while_it_was_read_is_not_marked_saved() {
        let (mut edits, start) = opened();
        save(&mut edits, start, copy(3_500, 2_000));
        edits.start_checks();
        let upload = edits.upload_original(7).unwrap();
        // The server got a mix: it is remembered (our own write), the row is not saved, and
        // the watch still finds the newer save.
        edits.save_overtaken(7, upload.facts, Some(server(3_550, 2_000)));
        assert_eq!(edits.views(true)[0].status, "Watching");
        assert!(edits.start_checks().is_empty());
        save(
            &mut edits,
            start + Duration::from_secs(5),
            copy(3_600, 2_100),
        );
        assert_eq!(edits.start_checks().len(), 1);
        assert!(edits.unchanged(7, Some(server(3_550, 2_000))));
    }

    #[test]
    fn a_save_made_while_the_question_is_open_replaces_the_one_asked_about() {
        let (mut edits, start) = opened();
        save(&mut edits, start, copy(3_400, 2_000));
        edits.start_checks();
        edits.ask(7, Some(server(3_600, 1_500)), "config (1).php".to_owned());
        let asked = edits.question().unwrap();
        save(
            &mut edits,
            start + Duration::from_secs(5),
            copy(3_450, 2_100),
        );
        let question = edits.question().unwrap();
        assert_ne!(question.serial, asked.serial, "asked again");
        assert_eq!(question.copy_size, 3_450);
        assert_eq!(question.copy_modified, Some(2_100));
        assert!(
            edits.answer(asked.serial, EditAnswer::DontUpload).is_none()
                && edits.question().is_some(),
            "an answer to the older question is ignored"
        );
        let upload = edits.answer(question.serial, EditAnswer::KeepBoth).unwrap();
        assert_eq!(upload.facts, copy(3_450, 2_100), "the newer save goes up");
    }
}
