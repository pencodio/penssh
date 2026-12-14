//! Compress and extract (docs/spec.md, Milestone 12): the archive kinds, the counters and stop
//! flag a job shares with the window's task, and the local jobs on this PC.
//!
//! A local job blocks (it reads and writes files): the window's task runs it in
//! `spawn_blocking` and reads its [`JobProgress`] for the queue row. A compress is two calls:
//! [`check_compress`] walks the selection (the row's Checking), then [`compress`] writes the
//! archive. An extract is one call, [`extract`], per archive. Neither ever leaves a half
//! archive or a half file under its real name: they write part files and rename them when whole.
//!
//! `names.rs` holds the pure name rules the dialogs use too; `destination.rs` puts extracted
//! members on the disk; `local_zip.rs` and `local_tar.rs` read and write the two formats;
//! `remote.rs` runs the jobs on the server with the server's own tools; `jobs.rs` keeps a
//! window's archive rows of the Queue tab; `tools.rs` the server's tools and the texts the
//! menus and dialogs show for them.

use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::errors;
use crate::transfer::conflict::FILE_EXISTS;
use crate::transfer::pipelined::upload_part_name;
use crate::transfer::queue::files_text;
use crate::transfer::walk::{WalkEntry, WalkKind, walk_local};

mod destination;
pub mod jobs;
mod local_tar;
mod local_zip;
pub mod names;
pub mod remote;
pub mod tools;

pub use tools::{ArchiveTools, ToolSet};

/// The size of every read and write buffer of a local job, so a big archive uses no more
/// memory than a small one.
const BUFFER: usize = 256 * 1024;

/// The kind of an archive, from its name's ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchiveKind {
    /// `.zip`: made and extracted.
    Zip,
    /// `.tar`: extracted only.
    Tar,
    /// `.tar.gz` or `.tgz`: made (as `.tar.gz`) and extracted.
    TarGz,
}

impl ArchiveKind {
    /// The extension a new archive of this kind gets.
    ///
    /// @return ".zip", ".tar" or ".tar.gz".
    pub fn extension(self) -> &'static str {
        match self {
            ArchiveKind::Zip => ".zip",
            ArchiveKind::Tar => ".tar",
            ArchiveKind::TarGz => ".tar.gz",
        }
    }

    /// Tells whether PenSSH makes archives of this kind (`.tar` is only extracted).
    ///
    /// @return true for `.zip` and `.tar.gz`.
    pub fn can_compress(self) -> bool {
        self != ArchiveKind::Tar
    }

    /// The sentence for an archive of this kind that cannot be read.
    ///
    /// @param name the archive's file name.
    /// @return "<name> is not a valid zip file." and the like.
    pub fn invalid_text(self, name: &str) -> String {
        match self {
            ArchiveKind::Zip => format!("{name} is not a valid zip file."),
            ArchiveKind::Tar => format!("{name} is not a valid .tar file."),
            ArchiveKind::TarGz => format!("{name} is not a valid .tar.gz file."),
        }
    }
}

/// The counters and stop flag of one running job, shared with the window's task (which keeps
/// it in an `Arc`, reads [`JobProgress::counts`] for the row and calls [`JobProgress::stop`] for
/// Cancel or a closing window).
#[derive(Debug, Default)]
pub struct JobProgress {
    stop: AtomicBool,
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    files_done: AtomicU64,
    files_total: AtomicU64,
    files_total_known: AtomicBool,
    /// A job on the server: the file a cut try may leave (its part file, or the file the tool
    /// named last), which a Retry deletes first.
    leftover: Mutex<Option<String>>,
}

/// What a job has done so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressCounts {
    /// A compress: the bytes of the files read. An extract: the bytes of the archive read.
    pub bytes_done: u64,
    /// The sources' total (compress) or the archive's size (extract).
    pub bytes_total: u64,
    /// The files handled so far (an extract counts written, kept and failed files).
    pub files_done: u64,
    /// The number of files, or None while it is not known (a tar extract).
    pub files_total: Option<u64>,
}

impl JobProgress {
    /// Asks the job to stop. It stops at its next buffer, deletes the part file it was writing
    /// and returns [`JobError::Stopped`].
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Tells whether the job was asked to stop.
    ///
    /// @return true after [`JobProgress::stop`].
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// The counters now.
    ///
    /// @return the counts.
    pub fn counts(&self) -> ProgressCounts {
        let bytes_total = self.bytes_total.load(Ordering::Relaxed);
        ProgressCounts {
            bytes_done: self.bytes_done.load(Ordering::Relaxed),
            bytes_total,
            files_done: self.files_done.load(Ordering::Relaxed),
            files_total: self
                .files_total_known
                .load(Ordering::Relaxed)
                .then(|| self.files_total.load(Ordering::Relaxed)),
        }
    }

    /// The file a try on the server may have left cut: its part file (a compress) or the file
    /// the tool named last (an extract).
    ///
    /// @return the full remote path, or None.
    pub fn leftover(&self) -> Option<String> {
        self.leftover
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Notes the file a try on the server may leave cut.
    ///
    /// @param path the full remote path, or None when nothing would be left.
    fn set_leftover(&self, path: Option<String>) {
        *self
            .leftover
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = path;
    }

    /// Sets the bytes to do.
    ///
    /// @param bytes the total.
    fn set_bytes_total(&self, bytes: u64) {
        self.bytes_total.store(bytes, Ordering::Relaxed);
    }

    /// Sets the number of files, which makes it known.
    ///
    /// @param files the total.
    fn set_files_total(&self, files: u64) {
        self.files_total.store(files, Ordering::Relaxed);
        self.files_total_known.store(true, Ordering::Relaxed);
    }

    /// Sets the bytes done (an extract: where in the archive the reading is).
    ///
    /// @param bytes the bytes done.
    fn set_bytes_done(&self, bytes: u64) {
        self.bytes_done.store(bytes, Ordering::Relaxed);
    }

    /// Counts bytes done.
    ///
    /// @param bytes the bytes just read.
    fn add_bytes(&self, bytes: u64) {
        self.bytes_done.fetch_add(bytes, Ordering::Relaxed);
    }

    /// Counts one file done.
    fn add_file(&self) {
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }
}

/// Why a job ended without finishing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobError {
    /// Cancel or a closing window stopped it; its part file is deleted.
    Stopped,
    /// The row fails with this sentence.
    Failed(String),
}

/// A compress after Checking: the walked selection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompressPlan {
    /// The selected entries and what is under them, folders before their content; the paths
    /// are relative to the pane folder.
    pub entries: Vec<WalkEntry>,
    /// Log lines for the links inside folders that were skipped.
    pub skipped: Vec<String>,
    /// The number of files.
    pub files: u64,
    /// Their bytes (the row's Size column).
    pub bytes: u64,
}

/// A finished compress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressDone {
    /// The archive under its real name.
    pub archive: PathBuf,
    pub files: u64,
    pub bytes: u64,
}

/// One member of an extract that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberFailure {
    /// The member's name in the archive.
    pub member: String,
    /// Why, as a sentence.
    pub reason: String,
}

impl MemberFailure {
    /// The Log line: "<member>: <reason>", or the reason alone when it already names the
    /// member ("<member> uses a compression method PenSSH cannot read (Bzip2).").
    ///
    /// @return the line.
    pub fn log_line(&self) -> String {
        if self.reason.starts_with(&self.member) {
            self.reason.clone()
        } else {
            format!("{}: {}", self.member, self.reason)
        }
    }
}

/// A finished extract. Files that failed do not stop it; the row then ends Failed with
/// [`ExtractDone::failure_note`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractDone {
    /// Files written.
    pub written: u64,
    /// Files that already existed and were kept as they are.
    pub kept: u64,
    /// The Log lines of skipped members (unsafe paths, links, devices), in archive order.
    pub skipped: Vec<String>,
    /// The members that failed, in archive order.
    pub failures: Vec<MemberFailure>,
}

impl ExtractDone {
    /// The number of files the archive had: written, kept and failed.
    ///
    /// @return the count.
    pub fn files(&self) -> u64 {
        let failed = u64::try_from(self.failures.len()).unwrap_or(u64::MAX);
        self.written
            .saturating_add(self.kept)
            .saturating_add(failed)
    }

    /// The red note of a row whose files failed: "2 of 128 files failed: <first reason>".
    ///
    /// @return the note, or None when no file failed.
    pub fn failure_note(&self) -> Option<String> {
        let first = self.failures.first()?;
        let reason = first.reason.strip_suffix('.').unwrap_or(&first.reason);
        let total = usize::try_from(self.files()).unwrap_or(usize::MAX);
        Some(format!(
            "{} of {} failed: {reason}",
            self.failures.len(),
            files_text(total)
        ))
    }
}

/// Checking of a local compress: walks the selected entries of a folder with the transfer walk
/// (a picked link is followed; inside folders, links to files are files and links to folders,
/// junctions and mount points are skipped). Blocks: run it in `spawn_blocking`.
///
/// @param folder the pane's folder.
/// @param names the selected names in it.
/// @return the plan, or the row's reason ("<path>: <reason>") when something cannot be read.
pub fn check_compress(folder: &Path, names: &[String]) -> Result<CompressPlan, String> {
    let mut plan = CompressPlan::default();
    for name in names {
        let walked = walk_local(&folder.join(name));
        plan.skipped.extend(walked.skipped);
        for entry in walked.entries {
            match &entry.kind {
                WalkKind::Failed { source, reason } => return Err(format!("{source}: {reason}")),
                WalkKind::File { size, .. } => {
                    plan.files += 1;
                    plan.bytes = plan.bytes.saturating_add(*size);
                }
                WalkKind::Folder { .. } => {}
            }
            plan.entries.push(entry);
        }
    }
    Ok(plan)
}

/// Writes a new archive of a checked selection on this PC: first as the hidden
/// `.<archive>.penssh-part` in the folder, then renamed to its name, never over an existing
/// file. The format comes from the name (`.zip` or `.tar.gz`). Blocks: run it in
/// `spawn_blocking`.
///
/// @param plan the walked selection from [`check_compress`].
/// @param folder the pane's folder, where the archive goes.
/// @param archive the archive's file name.
/// @param progress the job's counters and stop flag.
/// @return what was packed, or why not (the part file is then gone).
pub fn compress(
    plan: &CompressPlan,
    folder: &Path,
    archive: &str,
    progress: &JobProgress,
) -> Result<CompressDone, JobError> {
    let kind = names::archive_kind(archive)
        .filter(|kind| kind.can_compress())
        .ok_or_else(|| JobError::Failed("The name must end in .zip or .tar.gz.".to_owned()))?;
    let part = folder.join(upload_part_name(archive));
    let target = folder.join(archive);
    progress.set_bytes_total(plan.bytes);
    progress.set_files_total(plan.files);
    // A part left by an earlier try: a hidden file cannot be created over, so it goes first.
    remove_if_there(&part).map_err(|reason| JobError::Failed(format!("{archive}: {reason}")))?;
    let file = std::fs::File::create(&part)
        .map_err(|error| JobError::Failed(format!("{archive}: {}", errors::io_text(&error))))?;
    // Hidden only so Explorer does not show it; a part that stays visible does no harm.
    let _ = crate::local::set_hidden(&part, true);
    let written = match kind {
        ArchiveKind::Zip => local_zip::write(file, plan, &part, archive, progress),
        ArchiveKind::Tar | ArchiveKind::TarGz => {
            local_tar::write(file, plan, &part, archive, progress)
        }
    };
    if let Err(error) = written {
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    // A Cancel after the last read: no archive appears.
    if progress.stopped() {
        let _ = std::fs::remove_file(&part);
        return Err(JobError::Stopped);
    }
    let _ = crate::local::set_hidden(&part, false);
    if let Err(reason) = rename_part(&part, &target) {
        let _ = std::fs::remove_file(&part);
        return Err(JobError::Failed(reason));
    }
    Ok(CompressDone {
        archive: target,
        files: plan.files,
        bytes: plan.bytes,
    })
}

/// Extracts an archive on this PC into a folder, which is made when it does not exist. Files
/// that exist are kept and counted; each new file is written as `<name>.penssh-part` and
/// renamed when whole. The kind comes from the archive's name. Blocks: run it in
/// `spawn_blocking`.
///
/// @param archive the archive file.
/// @param into the destination folder.
/// @param progress the job's counters and stop flag.
/// @return what was extracted, or why the whole job failed or stopped (files written before
///   stay).
pub fn extract(
    archive: &Path,
    into: &Path,
    progress: &JobProgress,
) -> Result<ExtractDone, JobError> {
    let name = archive
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| archive.display().to_string());
    let kind = names::archive_kind(&name).ok_or_else(|| {
        JobError::Failed(format!("{name} is not a .zip, .tar, .tar.gz or .tgz file."))
    })?;
    let mut destination = destination::Destination::new(into)?;
    match kind {
        ArchiveKind::Zip => local_zip::extract(archive, &name, &mut destination, progress)?,
        ArchiveKind::Tar | ArchiveKind::TarGz => {
            local_tar::extract(archive, &name, kind, &mut destination, progress)?;
        }
    }
    Ok(destination.finish())
}

/// Why reading a source file of a compress ended, carried inside an `io::Error` through the
/// zip and tar writers.
#[derive(Debug)]
enum SourceProblem {
    /// The stop flag was set.
    Stopped,
    /// The file could not be read: "<path>: <reason>".
    Failed(String),
}

impl std::fmt::Display for SourceProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SourceProblem::Stopped => formatter.write_str("stopped"),
            SourceProblem::Failed(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for SourceProblem {}

/// Reads one source file of a compress: exactly its size from Checking, counting the bytes and
/// stopping when asked.
struct SourceReader<'job> {
    file: io::Take<File>,
    left: u64,
    source: &'job str,
    progress: &'job JobProgress,
}

impl<'job> SourceReader<'job> {
    /// Opens a source file.
    ///
    /// @param source its path.
    /// @param size its size from Checking.
    /// @param progress the job's counters and stop flag.
    /// @return the reader, or the row's reason ("<path>: <reason>").
    fn open(
        source: &'job str,
        size: u64,
        progress: &'job JobProgress,
    ) -> Result<SourceReader<'job>, JobError> {
        let file = File::open(source)
            .map_err(|error| JobError::Failed(format!("{source}: {}", errors::io_text(&error))))?;
        Ok(SourceReader {
            file: file.take(size),
            left: size,
            source,
            progress,
        })
    }
}

impl Read for SourceReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.progress.stopped() {
            return Err(io::Error::other(SourceProblem::Stopped));
        }
        let read = self.file.read(buffer).map_err(|error| {
            io::Error::other(SourceProblem::Failed(format!(
                "{}: {}",
                self.source,
                errors::io_text(&error)
            )))
        })?;
        if read == 0 && self.left > 0 && !buffer.is_empty() {
            return Err(io::Error::other(SourceProblem::Failed(format!(
                "{}: The file got shorter while it was read.",
                self.source
            ))));
        }
        let read_bytes = u64::try_from(read).unwrap_or(0);
        self.left = self.left.saturating_sub(read_bytes);
        self.progress.add_bytes(read_bytes);
        Ok(read)
    }
}

/// The job's end for an error of the archive writer: a source problem as it is, anything else
/// a write error of the archive ("<archive>: <reason>").
///
/// @param error the error.
/// @param archive the archive's name.
/// @return the job's error.
fn write_error(error: &io::Error, archive: &str) -> JobError {
    match error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<SourceProblem>())
    {
        Some(SourceProblem::Stopped) => JobError::Stopped,
        Some(SourceProblem::Failed(reason)) => JobError::Failed(reason.clone()),
        None => JobError::Failed(format!("{archive}: {}", errors::io_text(error))),
    }
}

/// Reads an archive file and shows where in it the reading is as the bar of an extract: the
/// read position, not the bytes read, so a zip whose members are found by seeking never counts
/// a byte twice.
struct ArchiveReader<'job> {
    file: File,
    position: u64,
    progress: &'job JobProgress,
}

impl Read for ArchiveReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(buffer)?;
        self.position = self
            .position
            .saturating_add(u64::try_from(read).unwrap_or(0));
        self.progress.set_bytes_done(self.position);
        Ok(read)
    }
}

impl Seek for ArchiveReader<'_> {
    fn seek(&mut self, position: io::SeekFrom) -> io::Result<u64> {
        self.position = self.file.seek(position)?;
        self.progress.set_bytes_done(self.position);
        Ok(self.position)
    }
}

/// Opens an archive to extract and sets the bar's total to its size.
///
/// @param archive the archive file.
/// @param name its file name.
/// @param buffer the read buffer's size: [`BUFFER`] for a tar, read from start to end; a small
///   one for a zip, whose every member is reached by a seek that empties the buffer.
/// @param progress the job's counters.
/// @return a buffered reader that shows its position on the bar, or the row's reason.
fn open_archive<'job>(
    archive: &Path,
    name: &str,
    buffer: usize,
    progress: &'job JobProgress,
) -> Result<io::BufReader<ArchiveReader<'job>>, JobError> {
    let failed =
        |error: io::Error| JobError::Failed(format!("{name}: {}", errors::io_text(&error)));
    let file = File::open(archive).map_err(failed)?;
    progress.set_bytes_total(file.metadata().map_err(failed)?.len());
    Ok(io::BufReader::with_capacity(
        buffer,
        ArchiveReader {
            file,
            position: 0,
            progress,
        },
    ))
}

/// Renames a finished part file to its real name, never over an existing file.
///
/// @param part the part file.
/// @param target the real name.
/// @return the reason as a sentence when it failed ("A file with this name exists." when the
///   name was taken meanwhile).
fn rename_part(part: &Path, target: &Path) -> Result<(), String> {
    if std::fs::symlink_metadata(target).is_ok() {
        return Err(FILE_EXISTS.to_owned());
    }
    crate::local::rename(part, target).map_err(|reason| {
        if std::fs::symlink_metadata(target).is_ok() {
            FILE_EXISTS.to_owned()
        } else {
            reason
        }
    })
}

/// Deletes a file when it is there.
///
/// @param path the file.
/// @return the reason as a sentence when it is there and could not be deleted.
fn remove_if_there(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(errors::io_text(&error)),
    }
}

/// A file time from seconds since 1970.
///
/// @param seconds the seconds (negative before 1970).
/// @return the time, or None when it does not fit.
fn system_time(seconds: i64) -> Option<SystemTime> {
    match u64::try_from(seconds) {
        Ok(after) => UNIX_EPOCH.checked_add(Duration::from_secs(after)),
        Err(_) => UNIX_EPOCH.checked_sub(Duration::from_secs(seconds.unsigned_abs())),
    }
}

#[cfg(test)]
mod tests;
