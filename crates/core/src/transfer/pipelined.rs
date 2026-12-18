//! One file up or down over SFTP (docs/spec.md, Milestone 7, "One file at a time over SFTP"),
//! with several read or write requests in flight: russh-sftp's `File` keeps up to
//! [`IN_FLIGHT`] requests of up to [`REQUEST_SIZE`] bytes outstanding (smaller when the server's
//! `limits@openssh.com` says so), instead of awaiting each write.
//!
//! Nothing is written under the real name until it is complete: an upload writes
//! `<random>.penssh-part` in the server temp folder when a rename from there into the
//! destination folder works, otherwise `.<name>.penssh-part` in the destination folder; a
//! download writes `<name>.penssh-part` (hidden);
//! the part file gets its time and then its name. An agreed overwrite copies the existing
//! file's permission bits to the part file first and replaces the file with
//! `posix-rename@openssh.com` when the server has it (otherwise remove, then rename). Any other
//! rename never replaces a file.
//!
//! A file that stops or fails keeps its part file (only Cancel deletes it); the next try goes on
//! from it when the check of `transfer::resume` says it still matches (Milestone 9).

use std::collections::{BTreeMap, HashSet};
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, UNIX_EPOCH};

use russh::client::Handle;
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::watch;

use super::conflict::{self, DestEntry};
use super::queue::{FileJob, FileOutcome};
use super::resume::{self, LocalReader, PartFile, RemoteReader, Resume};
use crate::errors;
use crate::local;
use crate::sftp::in_flight::{REMOTE_REQUESTS, all_in_order};
use crate::sftp::remote::{RemoteFs, join};
use crate::ssh::connect::Client;

mod download;

pub use download::*;

/// Read or write requests kept in flight per file. Measured with 64 MiB on `cayhost-buondua`
/// (~210 ms away): 32 x 128 KiB with an 8 MiB channel window was the fastest both ways; 64 x
/// 256 KiB was no faster, 128 x 256 KiB with a 32 MiB window was slower.
pub const IN_FLIGHT: usize = 32;
/// The largest request in bytes; the server's `limits@openssh.com` may lower it (OpenSSH allows
/// 255 KiB).
pub const REQUEST_SIZE: u32 = 128 * 1024;
/// The buffer the local side reads or writes at a time.
const BUFFER: usize = 1024 * 1024;
/// How long cleaning up a part file may take after Cancel or a lost connection.
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);
/// The ending of part files.
pub const PART_ENDING: &str = ".penssh-part";

/// The russh-sftp settings of transfer sessions.
///
/// @return the settings.
pub fn session_config() -> russh_sftp::client::Config {
    russh_sftp::client::Config {
        // Room for a full REQUEST_SIZE read reply and its header; russh-sftp also takes its
        // read size from this. It caps every packet of every session, the window's first one
        // (listings) included: an OpenSSH directory reply holds at most 100 names, far below.
        max_packet_len: REQUEST_SIZE + 1024,
        max_concurrent_reads: IN_FLIGHT,
        max_concurrent_writes: IN_FLIGHT,
        max_write_packet_len: REQUEST_SIZE,
        request_timeout_secs: 30,
    }
}

/// Opens one more SFTP session (a channel of its own) on the window's connection.
///
/// @param handle the destination's SSH session.
/// @return the session, or why the server refused it.
pub async fn open_session(handle: &Handle<Client>) -> Result<SftpSession, String> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|error| errors::ssh_text(&error))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|error| errors::ssh_text(&error))?;
    SftpSession::new_with_config(channel.into_stream(), session_config())
        .await
        .map_err(|error| errors::sftp_text(&error))
}

/// The part file name of an upload: `.IMG_1.jpg.penssh-part`.
///
/// @param name the real name.
/// @return the part name.
pub fn upload_part_name(name: &str) -> String {
    format!(".{name}{PART_ENDING}")
}

/// The part file name of a download: `IMG_1.jpg.penssh-part`.
///
/// @param name the real name.
/// @return the part name.
pub fn download_part_name(name: &str) -> String {
    format!("{name}{PART_ENDING}")
}

/// The remote path of an upload's part file in its destination folder (when the server temp
/// folder cannot be used).
///
/// @param job the file.
/// @return the path.
pub fn upload_part_path(job: &FileJob) -> String {
    join(&job.folder, &upload_part_name(&job.name))
}

/// A new part file path in the server temp folder: `<random>.penssh-part`.
///
/// @param temp the server temp folder.
/// @return the path.
pub fn temp_part_path(temp: &str) -> String {
    join(
        temp,
        &format!("{}{PART_ENDING}", crate::profiles::new_id(&[])),
    )
}

/// Tells whether a file name is one [`temp_part_path`] gives: 16 hex digits and the part
/// ending.
///
/// @param name the file name.
/// @return true when it is.
pub fn is_temp_part_name(name: &str) -> bool {
    name.strip_suffix(PART_ENDING).is_some_and(|stem| {
        stem.len() == 16
            && stem
                .chars()
                .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit))
    })
}

/// Tells whether a recorded upload part file may be used or deleted on this server: a hidden
/// part name in a folder (`.<name>.penssh-part`, checked against its file when the journal was
/// read), or a part name of [`temp_part_path`] directly in this server's temp folder.
///
/// @param path the part file.
/// @param temp the server temp folder, when known.
/// @return true when it may be touched.
pub fn upload_part_allowed(path: &str, temp: Option<&str>) -> bool {
    let Some((folder, name)) = path.rsplit_once('/') else {
        return false;
    };
    if temp.is_some_and(|temp| temp.trim_end_matches('/') == folder) {
        return is_temp_part_name(name);
    }
    name.len() > PART_ENDING.len() + 1 && name.starts_with('.') && name.ends_with(PART_ENDING)
}

/// Tells whether a file can be renamed from the server temp folder into a destination folder
/// (not when the two are on different file systems): renames an empty file there and back
/// out, leaving nothing behind.
///
/// @param sftp the session.
/// @param temp the server temp folder.
/// @param folder the destination folder.
/// @return true when the rename worked.
pub async fn rename_works(sftp: &SftpSession, temp: &str, folder: &str) -> bool {
    let id = crate::profiles::new_id(&[]);
    let from = join(temp, &format!("{id}{PART_ENDING}"));
    let to = join(folder, &upload_part_name(&id));
    let created = sftp
        .open_with_flags(
            from.as_str(),
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await;
    match created {
        Ok(mut file) => {
            let _ = file.shutdown().await;
        }
        Err(_) => return false,
    }
    match sftp.rename(from.as_str(), to.as_str()).await {
        Ok(()) => {
            let _ = sftp.remove_file(to.as_str()).await;
            true
        }
        Err(_) => {
            let _ = sftp.remove_file(from.as_str()).await;
            false
        }
    }
}

/// Marks the steps of one file that Cancel must let finish: creating the part file (so the
/// clean-up after a stop never runs before it) and giving the part file its name (so a
/// replaced file is never removed without its new copy in place).
pub struct Protect {
    flag: watch::Sender<bool>,
}

/// Lifts the protection of a step when dropped.
pub struct ProtectGuard<'protect> {
    protect: &'protect Protect,
}

impl Drop for ProtectGuard<'_> {
    fn drop(&mut self) {
        self.protect.flag.send_replace(false);
    }
}

impl Protect {
    /// A new protection, off.
    ///
    /// @return the protection, and the receiver [`unprotected`] waits on.
    pub fn new() -> (Protect, watch::Receiver<bool>) {
        let (flag, receiver) = watch::channel(false);
        (Protect { flag }, receiver)
    }

    /// Protects the step until the guard is dropped.
    ///
    /// @return the guard.
    fn guard(&self) -> ProtectGuard<'_> {
        self.flag.send_replace(true);
        ProtectGuard { protect: self }
    }
}

/// Waits until no protected step is running.
///
/// @param receiver the receiver from [`Protect::new`].
pub async fn unprotected(receiver: &mut watch::Receiver<bool>) {
    let _ = receiver.wait_for(|protected| !*protected).await;
}

/// Tells whether an SFTP error says the file is not there.
///
/// @param error the error.
/// @return true for "no such file".
pub(crate) fn is_missing(error: &SftpError) -> bool {
    matches!(error, SftpError::Status(status) if status.status_code == StatusCode::NoSuchFile)
}

/// The remote time of a local time, or None before 1970 (not set).
///
/// @param modified seconds since 1970.
/// @return the SFTP time.
fn sftp_time(modified: Option<i64>) -> Option<u32> {
    modified.and_then(|time| u32::try_from(time).ok())
}

/// Sends one file to the server. A file with a part file from an earlier try goes on from it
/// when it still matches (`transfer::resume`); the part file stays when the file stops or
/// fails, for the next try. The caller handles Cancel by dropping the future (after any
/// protected step) and calling [`remove_remote_part`].
///
/// @param sftp the slot's session.
/// @param job the file.
/// @param part the part file's full path (the earlier try's when there is one).
/// @param protect marks the steps Cancel must let finish.
/// @return how it ended.
pub async fn upload(
    sftp: &SftpSession,
    job: &FileJob,
    part: &str,
    protect: &Protect,
) -> FileOutcome {
    let destination = join(&job.folder, &job.name);
    let mut permissions = None;
    if job.recheck || job.overwrite {
        match sftp.metadata(destination.as_str()).await {
            Ok(attributes) => {
                let entry = DestEntry {
                    name: job.name.clone(),
                    folder: attributes.is_dir(),
                    size: attributes.size.unwrap_or(0),
                    modified: attributes.mtime.map(i64::from),
                    permissions: None,
                };
                if let Some(outcome) = recheck_outcome(job, entry) {
                    if outcome == FileOutcome::AlreadyThere {
                        // The file got its name before the stop: a part file of it is stale.
                        let _ = sftp.remove_file(part).await;
                    }
                    return outcome;
                }
                permissions = attributes.permissions.map(|bits| bits & 0o7777);
            }
            Err(error) if is_missing(&error) => {}
            Err(error) => return FileOutcome::Failed(errors::sftp_text(&error)),
        }
    }
    let start = match &job.resume {
        Some(recorded) => match upload_start(sftp, job, recorded, part).await {
            Ok(start) => start,
            Err(reason) => return FileOutcome::Failed(reason),
        },
        None => 0,
    };
    job.track.note_started();
    let result = send(sftp, job, part, permissions, protect, start).await;
    let result = match result {
        Ok(()) => {
            let _protected = protect.guard();
            finish_upload(sftp, job, part, &destination).await
        }
        Err(reason) => Err(reason),
    };
    match result {
        Ok(()) => FileOutcome::Done,
        Err(reason) => FileOutcome::Failed(reason),
    }
}

/// What a restart finds at the destination: the same file (done), another file than the one
/// an answer was given for (ask), a file without an answer (ask), a folder (fail), or nothing
/// that stops the file.
///
/// @param job the file.
/// @param entry what the destination holds.
/// @return the outcome, or None when the file goes.
fn recheck_outcome(job: &FileJob, entry: DestEntry) -> Option<FileOutcome> {
    if entry.folder {
        return Some(FileOutcome::Failed(conflict::FOLDER_EXISTS.to_owned()));
    }
    if job.recheck && conflict::same_size_and_time(job.size, job.modified, &entry) {
        return Some(FileOutcome::AlreadyThere);
    }
    if !job.overwrite {
        return Some(FileOutcome::Exists(entry));
    }
    if job.recheck
        && let Some((size, modified)) = job.agreed
        && !conflict::same_size_and_time(size, modified, &entry)
    {
        // The file the overwrite was agreed for changed since: ask again.
        return Some(FileOutcome::Exists(entry));
    }
    None
}

/// The check before an upload goes on from its part file on the server: notes where it goes
/// on from, or deletes a part that does not match (the new part file replaces it).
///
/// @param sftp the session.
/// @param job the file.
/// @param recorded the part file as the earlier try recorded it.
/// @param part the part file's path.
/// @return the offset to go on from (0: from the beginning), or why the source cannot be read.
async fn upload_start(
    sftp: &SftpSession,
    job: &FileJob,
    recorded: &PartFile,
    part: &str,
) -> Result<u64, String> {
    let (size, modified) = {
        let source = PathBuf::from(&job.source);
        tokio::task::spawn_blocking(move || local_facts(&source))
            .await
            .unwrap_or_else(|_| Err(STOPPED.to_owned()))?
    };
    let part_size = match sftp.metadata(part).await {
        Ok(attributes) if !attributes.is_dir() => Some(attributes.size.unwrap_or(0)),
        _ => None,
    };
    let checked = resume::check(
        recorded,
        size,
        modified,
        part_size,
        &mut LocalReader {
            path: PathBuf::from(&job.source),
        },
        &mut RemoteReader {
            sftp,
            path: part.to_owned(),
        },
    )
    .await?;
    Ok(went_on(job, recorded, checked))
}

/// Notes the result of the check before going on.
///
/// @param job the file.
/// @param recorded the part file as recorded.
/// @param checked the result.
/// @return the offset to go on from.
fn went_on(job: &FileJob, recorded: &PartFile, checked: Resume) -> u64 {
    match checked {
        Resume::From(offset) => {
            job.track.set_part(recorded.clone());
            job.track.set_resumed_at(offset);
            offset
        }
        Resume::Fresh => 0,
        Resume::Mismatch => {
            job.track.note_mismatch();
            0
        }
    }
}

/// The size and modified time of a local file. Blocks.
///
/// @param path the file.
/// @return (size, seconds since 1970), or why it cannot be read.
fn local_facts(path: &Path) -> Result<(u64, Option<i64>), String> {
    let metadata = std::fs::metadata(path).map_err(|error| errors::io_text(&error))?;
    Ok((
        metadata.len(),
        metadata.modified().ok().and_then(super::walk::unix_seconds),
    ))
}

/// Writes the part file of an upload, closes it and sets its time.
///
/// @param sftp the session.
/// @param job the file.
/// @param part the part file's path.
/// @param permissions the permission bits to copy (an agreed overwrite).
/// @param protect marks the creation of the part file as a step Cancel lets finish.
/// @param start the bytes already in the part file (0: a new part file).
/// @return the reason as a sentence when it failed.
async fn send(
    sftp: &SftpSession,
    job: &FileJob,
    part: &str,
    permissions: Option<u32>,
    protect: &Protect,
    start: u64,
) -> Result<(), String> {
    // The mode a read-only part had before it was made writable, given back at the end.
    let mut earlier_bits: Option<u32> = None;
    let mut remote = if start > 0 {
        // Going on: the part file is opened for writing only, never truncated. A part that was
        // complete and got the copied read-only bits before a stop is made writable first.
        let opened = match sftp.open_with_flags(part, OpenFlags::WRITE).await {
            Ok(opened) => Ok(opened),
            Err(_) => {
                earlier_bits = sftp
                    .metadata(part)
                    .await
                    .ok()
                    .and_then(|attributes| attributes.permissions)
                    .map(|bits| bits & 0o7777);
                let writable = FileAttributes {
                    permissions: Some(0o600),
                    ..FileAttributes::empty()
                };
                let _ = sftp.set_metadata(part, writable).await;
                sftp.open_with_flags(part, OpenFlags::WRITE).await
            }
        };
        let mut remote = opened.map_err(|error| errors::sftp_text(&error))?;
        remote
            .seek(SeekFrom::Start(start))
            .await
            .map_err(|error| errors::io_text(&error))?;
        remote
    } else {
        // EXCLUDE never truncates. A part name is usually new; when a part file of the same
        // name is there (one that did not match, or one of an earlier PenSSH), it goes and the
        // open is tried once more.
        let _protected = protect.guard();
        let flags = OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE;
        let created = match sftp.open_with_flags(part, flags).await {
            Ok(created) => created,
            Err(_) => {
                let _ = sftp.remove_file(part).await;
                sftp.open_with_flags(part, flags)
                    .await
                    .map_err(|error| errors::sftp_text(&error))?
            }
        };
        job.track.set_part(PartFile {
            path: part.to_owned(),
            size: job.size,
            modified: job.modified,
        });
        created
    };
    let mut source = tokio::fs::File::open(&job.source)
        .await
        .map_err(|error| errors::io_text(&error))?;
    if start > 0 {
        source
            .seek(SeekFrom::Start(start))
            .await
            .map_err(|error| errors::io_text(&error))?;
    }
    let mut buffer = vec![0_u8; BUFFER];
    loop {
        let read = source
            .read(&mut buffer)
            .await
            .map_err(|error| errors::io_text(&error))?;
        let Some(chunk) = buffer.get(..read).filter(|chunk| !chunk.is_empty()) else {
            break;
        };
        remote
            .write_all(chunk)
            .await
            .map_err(|error| errors::io_text(&error))?;
        job.progress
            .fetch_add(u64::try_from(read).unwrap_or(0), Ordering::Relaxed);
    }
    // The time and the copied permission bits are set through the open file after the last
    // write (the server handles one file's requests in order), so they need no path lookup.
    // The bits come last: a read-only mode set at the start would keep the part file from
    // being opened for writing again when the upload goes on.
    let permissions = permissions.or(earlier_bits);
    let time = sftp_time(job.modified);
    let mut attributes_set = Ok(());
    if time.is_some() || permissions.is_some() {
        let attributes = FileAttributes {
            permissions,
            atime: time,
            mtime: time,
            ..FileAttributes::empty()
        };
        attributes_set = remote
            .set_metadata(attributes)
            .await
            .map_err(|error| errors::sftp_text(&error));
    }
    // A failed write shows when the file closes, and comes before a failed time.
    remote
        .shutdown()
        .await
        .map_err(|error| errors::io_text(&error))?;
    attributes_set
}

/// Gives a finished upload part file its real name.
///
/// @param sftp the session.
/// @param job the file.
/// @param part the part file.
/// @param destination the real path.
/// @return the reason as a sentence when it failed.
async fn finish_upload(
    sftp: &SftpSession,
    job: &FileJob,
    part: &str,
    destination: &str,
) -> Result<(), String> {
    if job.overwrite {
        match sftp.posix_rename(part, destination).await {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => return Err(errors::sftp_text(&error)),
        }
        match sftp.remove_file(destination).await {
            Ok(()) => {}
            Err(error) if is_missing(&error) => {}
            Err(error) => return Err(errors::sftp_text(&error)),
        }
    }
    // SSH_FXP_RENAME never replaces a file on OpenSSH.
    match sftp.rename(part, destination).await {
        Ok(()) => Ok(()),
        Err(error) => match sftp.symlink_metadata(destination).await {
            Ok(_) => Err(conflict::FILE_EXISTS.to_owned()),
            Err(_) => Err(errors::sftp_text(&error)),
        },
    }
}

/// Removes a remote part file (best effort).
///
/// @param sftp the session.
/// @param part the part file's path.
/// @return true when it is gone (or was never there), false when the server could not be
///   reached or refused.
pub async fn remove_remote_part(sftp: &SftpSession, part: &str) -> bool {
    match tokio::time::timeout(CLEANUP_TIMEOUT, sftp.remove_file(part)).await {
        Ok(Ok(())) => true,
        Ok(Err(error)) => is_missing(&error),
        Err(_) => false,
    }
}

/// Creates a row's new remote folders, parents first: one depth at a time, up to
/// [`REMOTE_REQUESTS`] folders of a depth at once. A folder under one that failed is not
/// tried.
///
/// @param sftp the session.
/// @param folders (relative path, full path) in order, parents first.
/// @return (relative path, reason) of the folders that could not be made, in the order given.
pub async fn make_remote_folders<S: RemoteFs>(
    sftp: &S,
    folders: &[(Vec<String>, String)],
) -> Vec<(Vec<String>, String)> {
    let mut depths: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, (relative, _)) in folders.iter().enumerate() {
        depths.entry(relative.len()).or_default().push(index);
    }
    // (index in the folders, relative path, reason)
    let mut failed: Vec<(usize, &Vec<String>, String)> = Vec::new();
    for indexes in depths.values() {
        let mut level_paths: HashSet<&[String]> = HashSet::new();
        let level: Vec<(usize, &Vec<String>, &str)> = indexes
            .iter()
            .filter_map(|index| {
                folders
                    .get(*index)
                    .map(|(relative, path)| (*index, relative, path.as_str()))
            })
            .filter(|(_, relative, _)| {
                // The same folder twice is made once: the second try would change nothing.
                level_paths.insert(relative.as_slice())
                    && !failed
                        .iter()
                        .any(|(_, parent, _)| relative.starts_with(parent))
            })
            .collect();
        let paths: Vec<String> = level
            .iter()
            .map(|(_, _, path)| (*path).to_owned())
            .collect();
        let made = all_in_order(paths, REMOTE_REQUESTS, |path: String| {
            make_remote_folder(sftp, path)
        })
        .await;
        for ((index, relative, _), result) in level.into_iter().zip(made) {
            if let Err(reason) = result {
                failed.push((index, relative, reason));
            }
        }
    }
    failed.sort_by_key(|(index, _, _)| *index);
    failed
        .into_iter()
        .map(|(_, relative, reason)| (relative.clone(), reason))
        .collect()
}

/// Makes one remote folder; one that is there already counts as made.
///
/// @param sftp the session.
/// @param path the folder.
/// @return the reason when it could not be made.
async fn make_remote_folder<S: RemoteFs>(sftp: &S, path: String) -> Result<(), String> {
    let Err(reason) = sftp.make_folder(&path).await else {
        return Ok(());
    };
    let there = sftp
        .stat(&path)
        .await
        .is_ok_and(|attributes| attributes.is_dir());
    if there { Ok(()) } else { Err(reason) }
}

/// Creates a row's new local folders, parents first. Blocks: run it in `spawn_blocking`.
///
/// @param folders (relative path, full path) in order.
/// @return (relative path, reason) of the folders that could not be made.
pub fn make_local_folders(folders: &[(Vec<String>, String)]) -> Vec<(Vec<String>, String)> {
    let mut failed: Vec<(Vec<String>, String)> = Vec::new();
    for (relative, path) in folders {
        if failed
            .iter()
            .any(|(parent, _)| relative.starts_with(parent))
        {
            continue;
        }
        if let Err(error) = std::fs::create_dir(path)
            && !Path::new(path).is_dir()
        {
            failed.push((relative.clone(), errors::io_text(&error)));
        }
    }
    failed
}

/// Gives new remote folders their source times, sent in the order given (deepest first), up to
/// [`REMOTE_REQUESTS`] at a time. A time that cannot be set is left.
///
/// @param sftp the session.
/// @param times (full path, seconds since 1970).
pub async fn set_remote_folder_times<S: RemoteFs>(sftp: &S, times: &[(String, i64)]) {
    let settings: Vec<(String, u32)> = times
        .iter()
        .filter_map(|(path, time)| sftp_time(Some(*time)).map(|time| (path.clone(), time)))
        .collect();
    // A time that could not be set is left.
    let _ = all_in_order(settings, REMOTE_REQUESTS, |(path, time): (String, u32)| {
        set_remote_folder_time(sftp, path, time)
    })
    .await;
}

/// Gives one remote folder a time.
///
/// @param sftp the session.
/// @param path the folder.
/// @param time the time.
/// @return the reason when it could not be set.
async fn set_remote_folder_time<S: RemoteFs>(
    sftp: &S,
    path: String,
    time: u32,
) -> Result<(), String> {
    let attributes = FileAttributes {
        atime: Some(time),
        mtime: Some(time),
        ..FileAttributes::empty()
    };
    sftp.set_attributes(&path, attributes).await
}

/// Gives new local folders their source times (deepest first). Blocks: run it in
/// `spawn_blocking`.
///
/// @param times (full path, seconds since 1970).
pub fn set_local_folder_times(times: &[(String, i64)]) {
    for (path, time) in times {
        if let Ok(seconds) = u64::try_from(*time) {
            let _ =
                local::set_folder_time(Path::new(path), UNIX_EPOCH + Duration::from_secs(seconds));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;
    use std::time::Duration;

    use super::{
        Protect, adopt_earlier_part, download_part_name, make_remote_folders, recheck_outcome,
        set_remote_folder_times, temp_part_path, unprotected, upload_part_allowed,
        upload_part_name,
    };
    use crate::sftp::fake_fs::{FakeFs, REFUSED};
    use crate::sftp::in_flight::REMOTE_REQUESTS;
    use crate::transfer::Direction;
    use crate::transfer::conflict::DestEntry;
    use crate::transfer::queue::{FileJob, FileOutcome};

    /// A restarted file whose overwrite was agreed for a 1-byte file of time 900.
    ///
    /// @param overwrite whether the overwrite was agreed.
    /// @return the job.
    fn restarted(overwrite: bool) -> FileJob {
        FileJob {
            job: 1,
            row: 1,
            direction: Direction::Upload,
            source: "D:\\a.jpg".to_owned(),
            folder: "/srv".to_owned(),
            name: "a.jpg".to_owned(),
            size: 5,
            modified: Some(1_000),
            overwrite,
            recheck: true,
            agreed: overwrite.then_some((1, Some(900))),
            resume: None,
            progress: Arc::new(AtomicU64::new(0)),
            track: Arc::default(),
        }
    }

    /// The file `a.jpg` the destination has.
    ///
    /// @param size its size.
    /// @param modified its modified time.
    /// @return the entry.
    fn there(size: u64, modified: i64) -> DestEntry {
        DestEntry {
            name: "a.jpg".to_owned(),
            folder: false,
            size,
            modified: Some(modified),
            permissions: None,
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    /// (relative path, full path under /r) of a folder.
    fn made(path: &str) -> (Vec<String>, String) {
        (
            path.split('/').map(str::to_owned).collect(),
            format!("/r/{path}"),
        )
    }

    #[test]
    fn remote_folders_are_made_a_depth_at_a_time_and_skip_those_under_a_failure() {
        let tree = FakeFs::default()
            .folder("/r", 1)
            .folder("/r/e", 1)
            .failing("/r/a/m")
            .failing("/r/z");
        let folders = [
            made("a"),
            made("a/b"),
            made("a/b/c"),
            made("a/m"),
            made("a/m/n"),
            made("z"),
            made("z/q"),
            made("e"),
            made("a/b"),
        ];
        let failed = runtime().block_on(make_remote_folders(&tree, &folders));
        assert_eq!(
            failed,
            [
                (made("a/m").0, REFUSED.to_owned()),
                (made("z").0, REFUSED.to_owned()),
            ],
            "the failures in the order given"
        );
        for path in ["/r/a", "/r/a/b", "/r/a/b/c", "/r/e"] {
            assert!(tree.has_folder(path), "{path}");
        }
        let requests = tree.requests();
        for skipped in ["mkdir /r/a/m/n", "mkdir /r/z/q"] {
            assert!(
                !requests.iter().any(|request| request == skipped),
                "{requests:?}"
            );
        }
        assert_eq!(
            requests
                .iter()
                .filter(|request| *request == "mkdir /r/a/b")
                .count(),
            1,
            "the same folder twice is made once"
        );
        let level = |path: &str| requests.iter().position(|request| request == path);
        assert!(level("mkdir /r/z") < level("mkdir /r/a/b"), "{requests:?}");
        assert!(
            level("mkdir /r/a/m") < level("mkdir /r/a/b/c"),
            "{requests:?}"
        );
    }

    #[test]
    fn many_remote_folders_are_made_and_timed_together() {
        let mut tree = FakeFs::default().folder("/r", 1);
        let mut folders = vec![made("top")];
        for index in 0..40 {
            folders.push(made(&format!("top/f{index:02}")));
        }
        tree = tree.folder("/r/old", 5);
        let failed = runtime().block_on(make_remote_folders(&tree, &folders));
        assert!(failed.is_empty(), "{failed:?}");
        let most = tree.most_in_flight();
        assert!(most > 1 && most <= REMOTE_REQUESTS, "{most}");

        let mut times: Vec<(String, i64)> = folders
            .iter()
            .rev()
            .map(|(_, path)| (path.clone(), 1_600_000_000))
            .collect();
        // Before 1970: not set.
        times.push(("/r/old".to_owned(), -5));
        runtime().block_on(set_remote_folder_times(&tree, &times));
        for (_, path) in &folders {
            assert_eq!(tree.mtime(path), Some(1_600_000_000), "{path}");
        }
        assert_eq!(tree.mtime("/r/old"), Some(5));
        let setstats: Vec<String> = tree
            .requests()
            .into_iter()
            .filter(|request| request.starts_with("setstat"))
            .collect();
        let expected: Vec<String> = folders
            .iter()
            .rev()
            .map(|(_, path)| format!("setstat {path}"))
            .collect();
        assert_eq!(setstats, expected, "sent deepest first, in the order given");
    }

    #[test]
    fn a_restart_asks_again_only_when_the_agreed_file_changed() {
        let job = restarted(true);
        assert_eq!(
            recheck_outcome(&job, there(1, 900)),
            None,
            "still the same file"
        );
        assert_eq!(
            recheck_outcome(&job, there(2, 900)),
            Some(FileOutcome::Exists(there(2, 900)))
        );
        assert_eq!(
            recheck_outcome(&job, there(5, 1_000)),
            Some(FileOutcome::AlreadyThere),
            "the file got its name before the stop"
        );
        let job = restarted(false);
        assert_eq!(
            recheck_outcome(&job, there(1, 900)),
            Some(FileOutcome::Exists(there(1, 900)))
        );
        let mut folder = there(0, 0);
        folder.folder = true;
        assert!(matches!(
            recheck_outcome(&job, folder),
            Some(FileOutcome::Failed(_))
        ));
    }

    #[test]
    fn a_stop_waits_for_a_protected_step() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (protect, mut protected) = Protect::new();
            // Nothing protected: no wait.
            tokio::time::timeout(Duration::from_millis(50), unprotected(&mut protected))
                .await
                .unwrap();
            let guard = protect.guard();
            let waited =
                tokio::time::timeout(Duration::from_millis(50), unprotected(&mut protected)).await;
            assert!(waited.is_err(), "the protected step is not cut");
            drop(guard);
            tokio::time::timeout(Duration::from_millis(50), unprotected(&mut protected))
                .await
                .unwrap();
        });
    }

    #[test]
    fn part_names_hide_the_unfinished_file() {
        assert_eq!(upload_part_name("IMG_1.jpg"), ".IMG_1.jpg.penssh-part");
        assert_eq!(download_part_name("IMG_1.jpg"), "IMG_1.jpg.penssh-part");
        let first = temp_part_path("/home/a/.penssh-tmp");
        let name = first.strip_prefix("/home/a/.penssh-tmp/").unwrap();
        assert_eq!(name.len(), 16 + ".penssh-part".len(), "{first}");
        assert!(name.ends_with(".penssh-part"));
        assert_ne!(
            first,
            temp_part_path("/home/a/.penssh-tmp"),
            "each part file is new"
        );
    }

    #[test]
    fn a_renamed_download_takes_over_or_deletes_the_earlier_part_file() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-adopt-test-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let earlier = folder.join("a.jpg.penssh-part");
        let renamed = folder.join("a (1).jpg.penssh-part");
        std::fs::write(&earlier, b"half").unwrap();
        adopt_earlier_part(&earlier, &renamed);
        assert!(!earlier.exists());
        assert_eq!(std::fs::read(&renamed).unwrap(), b"half");
        // The new name has a part file already: the earlier one goes.
        std::fs::write(&earlier, b"old").unwrap();
        adopt_earlier_part(&earlier, &renamed);
        assert!(!earlier.exists());
        assert_eq!(std::fs::read(&renamed).unwrap(), b"half");
        // The same name: nothing moves.
        adopt_earlier_part(&renamed, &renamed);
        assert!(renamed.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_part_files_penssh_makes_are_used_or_deleted_on_the_server() {
        let temp = Some("/home/a/.penssh-tmp");
        let made = temp_part_path("/home/a/.penssh-tmp");
        assert!(upload_part_allowed(&made, temp));
        assert!(upload_part_allowed("/srv/.big.mp4.penssh-part", temp));
        assert!(upload_part_allowed("/srv/.big.mp4.penssh-part", None));
        for (part, why) in [
            (made.as_str(), None),
            ("/home/b/.penssh-tmp/0123456789abcdef.penssh-part", temp),
            ("/home/a/.penssh-tmp/0f.penssh-part", temp),
            ("/home/a/.penssh-tmp/0123456789ABCDEF.penssh-part", temp),
            ("/srv/big.mp4", temp),
            ("/srv/big.mp4.penssh-part", temp),
            ("/srv/..penssh-part", temp),
        ] {
            assert!(!upload_part_allowed(part, why), "{part} {why:?}");
        }
    }
}
