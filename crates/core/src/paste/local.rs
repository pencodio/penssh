//! A paste on this PC (docs/spec.md, Milestone 13, "Local copy and move"): a cut on one drive
//! is one rename per item, done at once; copies and moves to another drive are a job that walks
//! the items (Checking), copies each file with `CopyFileExW` to a hidden part file next to its
//! target and renames it when whole, makes the folders and gives them their times at the end,
//! and for a move sends each item's source to the Recycle Bin once everything under it arrived.
//!
//! Everything here blocks: the window's task runs it in `spawn_blocking`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{ERROR_NOT_SAME_DEVICE, ERROR_REQUEST_ABORTED, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{
    CALLBACK_STREAM_SWITCH, COPY_FILE_FAIL_IF_EXISTS, CopyFileExW, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO, FileBasicInfo, GetFileAttributesW,
    GetFileInformationByHandleEx, INVALID_FILE_ATTRIBUTES, PROGRESS_CANCEL, PROGRESS_CONTINUE,
    SetFileAttributesW, SetFileInformationByHandle,
};

use super::{
    ClashChoice, INTO_ITSELF, PasteDone, PasteEntry, PasteItems, PasteKind, kept_reason,
    pasted_into_itself, plan, same_folder, settle_names,
};
use crate::errors;
use crate::jobs::progress::{JobError, JobProgress};
use crate::local::{self, wide_path};
use crate::sftp::{Folder, Side};
use crate::transfer::conflict::FILE_EXISTS;
use crate::transfer::pipelined::download_part_name;
use crate::transfer::walk::{WalkKind, Walked, unix_seconds, walk_local};

/// What a paste on this PC does at once, before any job.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Prepared {
    /// Items moved with one rename each.
    pub moved: Vec<PasteEntry>,
    /// Items whose rename failed: (name, reason), for the banner "Could not move <name>.".
    pub failed: Vec<(String, String)>,
    /// Items for the job: copies, or moves to another drive.
    pub job: Vec<PasteEntry>,
    /// Names left out: they existed and the user chose Skip.
    pub skipped: Vec<String>,
}

/// Prepares a paste into a folder of this PC: plans the names against the folder's entries and,
/// for a cut, moves each item with a rename. An item on another drive goes to the job; a cut
/// item already in the folder stays where it is.
///
/// @param paths the cut or copied paths.
/// @param to the destination folder.
/// @param kind copy or move.
/// @param clash Keep both or Skip for names that exist.
/// @return what was done and what the job does, or why nothing could be pasted.
pub fn prepare(
    paths: &[PathBuf],
    to: &Folder,
    kind: PasteKind,
    clash: ClashChoice,
) -> Result<Prepared, String> {
    if pasted_into_itself(&PasteItems::Local(paths.to_vec()), to) {
        return Err(INTO_ITSELF.to_owned());
    }
    let destination = to.local_path();
    let existing = names_in(&destination)?;
    let mut entries: Vec<PasteEntry> = paths.iter().map(|path| entry_of(path, to)).collect();
    if kind == PasteKind::Move {
        entries.retain(|entry| !entry.here);
    }
    let (planned, skipped) = plan(Side::Local, entries, &existing, clash);
    let mut prepared = Prepared {
        skipped,
        ..Prepared::default()
    };
    if kind == PasteKind::Copy {
        prepared.job = planned;
        return Ok(prepared);
    }
    for entry in planned {
        let target = destination.join(&entry.name);
        match local::move_entry(Path::new(&entry.source), &target) {
            Ok(()) => prepared.moved.push(entry),
            Err(error) if error.raw_os_error() == i32::try_from(ERROR_NOT_SAME_DEVICE).ok() => {
                prepared.job.push(entry);
            }
            Err(error) => {
                let reason = local::move_error_text(&error, &target);
                prepared.failed.push((entry.original, reason));
            }
        }
    }
    Ok(prepared)
}

/// One cut or copied path as an item of the paste.
///
/// @param path the path.
/// @param to the destination folder.
/// @return the item, named as its source.
fn entry_of(path: &Path, to: &Folder) -> PasteEntry {
    let original = super::local_name(path);
    let here = path
        .parent()
        .and_then(Folder::from_local_path)
        .is_some_and(|parent| same_folder(Side::Local, &parent, to));
    PasteEntry {
        source: path.display().to_string(),
        name: original.clone(),
        original,
        folder: std::fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()),
        here,
    }
}

/// The names in a folder.
///
/// @param folder the folder.
/// @return the names, or the reason as a sentence.
fn names_in(folder: &Path) -> Result<Vec<String>, String> {
    let reader = std::fs::read_dir(folder).map_err(|error| errors::io_text(&error))?;
    Ok(reader
        .filter_map(Result::ok)
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .collect())
}

/// The check when a job first starts: an item whose name was taken since the paste gets the
/// next free name.
///
/// @param entries the job's items.
/// @param to the destination folder.
/// @return the reason as a sentence when the folder cannot be read.
pub fn settle(entries: &mut [PasteEntry], to: &Path) -> Result<(), String> {
    let existing = names_in(to)?;
    settle_names(Side::Local, entries, &existing);
    Ok(())
}

/// A copy job after Checking: each item's walked tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CopyCheck {
    /// One tree per item, in order; paths start with the item's own name.
    pub trees: Vec<Walked>,
    /// The number of files (failed reads included).
    pub files: u64,
    /// Their bytes.
    pub bytes: u64,
}

impl CopyCheck {
    /// The Log lines of the links that were skipped.
    ///
    /// @return the lines, in order.
    pub fn skipped_lines(&self) -> Vec<String> {
        self.trees
            .iter()
            .flat_map(|tree| tree.skipped.iter().cloned())
            .collect()
    }
}

/// Checking of a copy job: walks each item with the transfer walk (a picked link is followed;
/// inside folders, links to folders, junctions and mount points are skipped).
///
/// @param entries the job's items.
/// @return the trees and totals.
pub fn check(entries: &[PasteEntry]) -> CopyCheck {
    let mut checked = CopyCheck::default();
    for entry in entries {
        let tree = walk_local(Path::new(&entry.source));
        let (files, bytes) = tree.totals();
        checked.files = checked
            .files
            .saturating_add(u64::try_from(files).unwrap_or(u64::MAX));
        checked.bytes = checked.bytes.saturating_add(bytes);
        checked.trees.push(tree);
    }
    checked
}

/// Copies the items into a folder; for a move, each item's source then goes to the Recycle
/// Bin when everything under it arrived. A file that fails does not stop the job. A file found
/// whole from an earlier try (same size and time) counts as copied; any other file in the way
/// fails with "A file with this name exists.".
///
/// @param checked the walked items.
/// @param entries the items with their names, in the order of `checked`.
/// @param to the destination folder.
/// @param kind copy or move.
/// @param progress the counters and stop flag.
/// @return what was done, or [`JobError::Stopped`] after Cancel (the part being written is
///   deleted; files already copied stay).
pub fn copy(
    checked: &CopyCheck,
    entries: &[PasteEntry],
    to: &Path,
    kind: PasteKind,
    progress: &JobProgress,
) -> Result<PasteDone, JobError> {
    progress.set_files_total(checked.files);
    progress.set_bytes_total(checked.bytes);
    let mut done = PasteDone {
        files: checked.files,
        bytes: checked.bytes,
        ..PasteDone::default()
    };
    let mut bytes_done: u64 = 0;
    let mut folder_times: Vec<(PathBuf, i64)> = Vec::new();
    let mut removable: Vec<&PasteEntry> = Vec::new();
    for (entry, tree) in entries.iter().zip(&checked.trees) {
        let failed_before = done.failures.len();
        let mut folders_failed = 0;
        for walked in &tree.entries {
            if progress.stopped() {
                return Err(JobError::Stopped);
            }
            let target = target_path(to, entry, &walked.relative);
            match &walked.kind {
                WalkKind::Folder { modified } => match make_folder(&target) {
                    Ok(()) => folder_times.extend(modified.map(|time| (target, time))),
                    Err(reason) => {
                        folders_failed += 1;
                        done.failures.push((target.display().to_string(), reason));
                    }
                },
                WalkKind::Failed { source, reason } => {
                    done.failures.push((source.clone(), reason.clone()));
                    progress.add_file();
                }
                WalkKind::File {
                    source,
                    size,
                    modified,
                } => {
                    let file = SourceFile {
                        path: Path::new(source),
                        size: *size,
                        modified: *modified,
                    };
                    match copy_one(&file, &target, progress, bytes_done) {
                        Ok(()) => {}
                        Err(JobError::Stopped) => return Err(JobError::Stopped),
                        Err(JobError::Failed(reason)) => {
                            done.failures.push((source.clone(), reason));
                        }
                    }
                    bytes_done = bytes_done.saturating_add(*size);
                    progress.set_bytes_done(bytes_done);
                    progress.add_file();
                }
            }
        }
        if kind == PasteKind::Move {
            let failed = done.failures.len() - failed_before - folders_failed;
            match kept_reason(failed, folders_failed, 0, !tree.skipped.is_empty()) {
                Some(why) => done.not_removed.push((entry.shown_name(), why)),
                None => removable.push(entry),
            }
        }
    }
    // Deepest first: a folder's time changes when something is made inside it.
    for (folder, time) in folder_times.iter().rev() {
        if let Some(time) = crate::archive::system_time(*time) {
            let _ = local::set_folder_time(folder, time);
        }
    }
    for entry in removable {
        match local::recycle(&[PathBuf::from(&entry.source)]) {
            Ok(()) => done.removed.push(entry.source.clone()),
            Err(reason) => done.not_removed.push((entry.shown_name(), reason)),
        }
    }
    Ok(done)
}

/// The target path of a walked entry: the item's new name, then the rest of its path.
///
/// @param to the destination folder.
/// @param entry the item.
/// @param relative the walked path; its first part is the item's own name.
/// @return the path.
fn target_path(to: &Path, entry: &PasteEntry, relative: &[String]) -> PathBuf {
    let mut path = to.join(&entry.name);
    for part in relative.iter().skip(1) {
        path.push(part);
    }
    path
}

/// Makes a folder of the copy; one left by an earlier try is used as it is.
///
/// @param path the folder.
/// @return the reason as a sentence when it failed.
fn make_folder(path: &Path) -> Result<(), String> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(_) if path.is_dir() => Ok(()),
        Err(error) => Err(errors::io_text(&error)),
    }
}

/// A file to copy, as Checking found it.
struct SourceFile<'a> {
    path: &'a Path,
    size: u64,
    modified: Option<i64>,
}

/// Copies one file: to its part file, then renamed to its name. A file of the same size and
/// time already at the target is taken as copied (an earlier try).
///
/// @param file the source.
/// @param target the target path.
/// @param progress the counters and stop flag.
/// @param base the job's bytes done before this file.
/// @return Stopped after Cancel, or the reason when the file failed.
fn copy_one(
    file: &SourceFile<'_>,
    target: &Path,
    progress: &JobProgress,
    base: u64,
) -> Result<(), JobError> {
    if let Ok(existing) = std::fs::symlink_metadata(target) {
        let same = existing.is_file()
            && existing.len() == file.size
            && file.modified.is_some()
            && existing.modified().ok().and_then(unix_seconds) == file.modified;
        return if same {
            Ok(())
        } else {
            Err(JobError::Failed(FILE_EXISTS.to_owned()))
        };
    }
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let part = target.with_file_name(download_part_name(&name));
    remove_part(&part);
    let source_hidden = attributes_of(file.path).is_some_and(|attributes| {
        attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_HIDDEN != 0
    });
    if let Err(error) = copy_file(file.path, &part, progress, base) {
        remove_part(&part);
        return Err(error);
    }
    if !source_hidden {
        let _ = local::set_hidden(&part, false);
    }
    if let Err(error) = local::move_entry(&part, target) {
        remove_part(&part);
        return Err(JobError::Failed(local::move_error_text(&error, target)));
    }
    Ok(())
}

/// The attributes of a file.
///
/// @param path the file.
/// @return the attributes, or None when they cannot be read.
fn attributes_of(path: &Path) -> Option<u32> {
    let wide = wide_path(path);
    // SAFETY: `wide` is a NUL-terminated wide string that lives for the whole call.
    let attributes = unsafe { GetFileAttributesW(wide.as_ptr()) };
    (attributes != INVALID_FILE_ATTRIBUTES).then_some(attributes)
}

/// Deletes a part file, also a read-only one (a copy of a read-only source).
///
/// @param part the part file; nothing happens when it is not there.
fn remove_part(part: &Path) {
    if std::fs::symlink_metadata(part).is_err() {
        return;
    }
    let wide = wide_path(part);
    // SAFETY: `wide` is a NUL-terminated wide string that lives for the whole call.
    unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
    let _ = std::fs::remove_file(part);
}

/// What the progress callback of one `CopyFileExW` call reads.
struct CopyContext<'a> {
    progress: &'a JobProgress,
    /// The job's bytes done before this file.
    base: u64,
}

/// Copies a file with `CopyFileExW`, which keeps its modified time and attributes. The new
/// file is hidden while it is written; its progress feeds the job's bytes, and the stop flag
/// cancels the copy (Windows then deletes the new file).
///
/// @param source the source file.
/// @param part the new file; it must not exist.
/// @param progress the counters and stop flag.
/// @param base the job's bytes done before this file.
/// @return Stopped after Cancel, or the reason as a sentence.
fn copy_file(
    source: &Path,
    part: &Path,
    progress: &JobProgress,
    base: u64,
) -> Result<(), JobError> {
    let source_wide = wide_path(source);
    let part_wide = wide_path(part);
    let context = CopyContext { progress, base };
    // SAFETY: both paths are NUL-terminated wide strings and `context` outlives the call, which
    // hands its pointer only to `copy_progress` on this thread before it returns.
    let copied = unsafe {
        CopyFileExW(
            source_wide.as_ptr(),
            part_wide.as_ptr(),
            Some(copy_progress),
            (&raw const context).cast::<c_void>(),
            std::ptr::null_mut(),
            COPY_FILE_FAIL_IF_EXISTS,
        )
    };
    if copied != 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if progress.stopped() || error.raw_os_error() == i32::try_from(ERROR_REQUEST_ABORTED).ok() {
        return Err(JobError::Stopped);
    }
    Err(JobError::Failed(errors::io_text(&error)))
}

/// The progress callback of `CopyFileExW`: hides the new file when its data starts, counts the
/// bytes and cancels the copy once the job was told to stop.
///
/// @param _total_size the file's size.
/// @param transferred the file's bytes copied so far.
/// @param _stream_size the stream's size.
/// @param _stream_transferred the stream's bytes copied so far.
/// @param stream the stream's number (1 for the file's data).
/// @param reason why the callback runs (`CALLBACK_STREAM_SWITCH` at a stream's start).
/// @param _source the source file's handle.
/// @param destination the new file's handle.
/// @param data the [`CopyContext`].
/// @return `PROGRESS_CONTINUE`, or `PROGRESS_CANCEL` to stop and delete the new file.
unsafe extern "system" fn copy_progress(
    _total_size: i64,
    transferred: i64,
    _stream_size: i64,
    _stream_transferred: i64,
    stream: u32,
    reason: u32,
    _source: HANDLE,
    destination: HANDLE,
    data: *const c_void,
) -> u32 {
    // SAFETY: `data` is the `CopyContext` `copy_file` passed, alive until `CopyFileExW` returns.
    let context = unsafe { &*data.cast::<CopyContext<'_>>() };
    if reason == CALLBACK_STREAM_SWITCH && stream == 1 {
        hide(destination);
    }
    let transferred = u64::try_from(transferred).unwrap_or(0);
    context
        .progress
        .set_bytes_done(context.base.saturating_add(transferred));
    if context.progress.stopped() {
        PROGRESS_CANCEL
    } else {
        PROGRESS_CONTINUE
    }
}

/// Adds the Hidden attribute to a file being written, through its handle; a failure only leaves
/// it visible.
///
/// @param file the open file.
fn hide(file: HANDLE) {
    let mut info = FILE_BASIC_INFO {
        CreationTime: 0,
        LastAccessTime: 0,
        LastWriteTime: 0,
        ChangeTime: 0,
        FileAttributes: 0,
    };
    let size = u32::try_from(std::mem::size_of::<FILE_BASIC_INFO>()).unwrap_or(0);
    // SAFETY: `file` is the open handle `CopyFileExW` gave, and `info` is a FILE_BASIC_INFO of
    // `size` bytes that lives for the call.
    let read = unsafe {
        GetFileInformationByHandleEx(file, FileBasicInfo, (&raw mut info).cast::<c_void>(), size)
    };
    if read == 0 {
        return;
    }
    // Zero times are left as they are, so only the attributes change.
    info.CreationTime = 0;
    info.LastAccessTime = 0;
    info.LastWriteTime = 0;
    info.ChangeTime = 0;
    info.FileAttributes |= FILE_ATTRIBUTE_HIDDEN;
    // SAFETY: as above; `info` is only read.
    unsafe {
        SetFileInformationByHandle(
            file,
            FileBasicInfo,
            (&raw const info).cast::<c_void>(),
            size,
        )
    };
}

#[cfg(test)]
mod tests;
