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

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, UNIX_EPOCH};

use russh::client::Handle;
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

use super::conflict::{self, DestEntry};
use super::queue::{FileJob, FileOutcome};
use crate::errors;
use crate::local;
use crate::sftp::remote::join;
use crate::ssh::connect::Client;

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

/// Sends one file to the server. The caller handles Cancel by dropping the future (after any
/// protected step) and calling [`remove_remote_part`].
///
/// @param sftp the slot's session.
/// @param job the file.
/// @param part the part file's full path.
/// @param protect marks the steps Cancel must let finish.
/// @return how it ended.
pub async fn upload(
    sftp: &SftpSession,
    job: &FileJob,
    part: &str,
    protect: &Protect,
) -> FileOutcome {
    let destination = join(&job.folder, &job.name);
    if job.recheck {
        // A restart after a lost connection: the stopped try's part file may still be there,
        // also when the file is not sent again (already there, or the answer is Skip).
        let _ = sftp.remove_file(part).await;
    }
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
                if entry.folder {
                    return FileOutcome::Failed(conflict::FOLDER_EXISTS.to_owned());
                }
                if job.recheck && conflict::same_size_and_time(job.size, job.modified, &entry) {
                    return FileOutcome::AlreadyThere;
                }
                if !job.overwrite {
                    return FileOutcome::Exists(entry);
                }
                permissions = attributes.permissions.map(|bits| bits & 0o7777);
            }
            Err(error) if is_missing(&error) => {}
            Err(error) => return FileOutcome::Failed(errors::sftp_text(&error)),
        }
    }
    let result = send(sftp, job, part, permissions, protect).await;
    let result = match result {
        Ok(()) => {
            let _protected = protect.guard();
            finish_upload(sftp, job, part, &destination).await
        }
        Err(reason) => Err(reason),
    };
    match result {
        Ok(()) => FileOutcome::Done,
        Err(reason) => {
            let _ = sftp.remove_file(part).await;
            FileOutcome::Failed(reason)
        }
    }
}

/// Writes the part file of an upload, closes it and sets its time.
///
/// @param sftp the session.
/// @param job the file.
/// @param part the part file's path.
/// @param permissions the permission bits to copy (an agreed overwrite).
/// @param protect marks the creation of the part file as a step Cancel lets finish.
/// @return the reason as a sentence when it failed.
async fn send(
    sftp: &SftpSession,
    job: &FileJob,
    part: &str,
    permissions: Option<u32>,
    protect: &Protect,
) -> Result<(), String> {
    // An old PenSSH part file of the same name goes first; EXCLUDE then never truncates.
    let _ = sftp.remove_file(part).await;
    let mut remote = {
        let _protected = protect.guard();
        sftp.open_with_flags(
            part,
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await
        .map_err(|error| errors::sftp_text(&error))?
    };
    if let Some(bits) = permissions {
        let attributes = FileAttributes {
            permissions: Some(bits),
            ..FileAttributes::empty()
        };
        remote
            .set_metadata(attributes)
            .await
            .map_err(|error| errors::sftp_text(&error))?;
    }
    let mut source = tokio::fs::File::open(&job.source)
        .await
        .map_err(|error| errors::io_text(&error))?;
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
    remote
        .shutdown()
        .await
        .map_err(|error| errors::io_text(&error))?;
    if let Some(time) = sftp_time(job.modified) {
        let attributes = FileAttributes {
            atime: Some(time),
            mtime: Some(time),
            ..FileAttributes::empty()
        };
        sftp.set_metadata(part, attributes)
            .await
            .map_err(|error| errors::sftp_text(&error))?;
    }
    Ok(())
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

/// The local paths of a download: the real file and its part file.
///
/// @param job the file.
/// @return (destination, part).
pub fn download_paths(job: &FileJob) -> (PathBuf, PathBuf) {
    let folder = PathBuf::from(&job.folder);
    (
        folder.join(&job.name),
        folder.join(download_part_name(&job.name)),
    )
}

/// What the local destination of a download holds.
///
/// @param path the real path.
/// @param name the name.
/// @return the entry, None when nothing is there, or the reason it could not be read.
fn local_entry(path: &Path, name: &str) -> Result<Option<DestEntry>, String> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(DestEntry {
            name: name.to_owned(),
            folder: metadata.is_dir(),
            size: metadata.len(),
            modified: metadata.modified().ok().and_then(super::walk::unix_seconds),
            permissions: None,
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(errors::io_text(&error)),
    }
}

/// Brings one file from the server. The caller handles Cancel by dropping the future (after
/// any protected step) and calling [`remove_download_part`].
///
/// @param sftp the slot's session.
/// @param job the file.
/// @param protect marks the steps Cancel must let finish.
/// @return how it ended.
pub async fn download(sftp: &SftpSession, job: &FileJob, protect: &Protect) -> FileOutcome {
    let (destination, part) = download_paths(job);
    if job.recheck {
        let checked = {
            let destination = destination.clone();
            let name = job.name.clone();
            tokio::task::spawn_blocking(move || local_entry(&destination, &name)).await
        };
        match checked {
            Ok(Ok(Some(entry))) => {
                if entry.folder {
                    return FileOutcome::Failed(conflict::FOLDER_EXISTS.to_owned());
                }
                if conflict::same_size_and_time(job.size, job.modified, &entry) {
                    return FileOutcome::AlreadyThere;
                }
                if !job.overwrite {
                    return FileOutcome::Exists(entry);
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(reason)) => return FileOutcome::Failed(reason),
            Err(_) => return FileOutcome::Failed(STOPPED.to_owned()),
        }
    }
    match receive(sftp, job, &part, protect).await {
        Ok(()) => {}
        Err(reason) => {
            remove_local(part).await;
            return FileOutcome::Failed(reason);
        }
    }
    let overwrite = job.overwrite;
    let finish = {
        let _protected = protect.guard();
        let part = part.clone();
        tokio::task::spawn_blocking(move || {
            local::set_hidden(&part, false)?;
            if overwrite {
                local::replace_file(&part, &destination)
            } else {
                local::rename(&part, &destination)
            }
        })
        .await
        .unwrap_or_else(|_| Err(STOPPED.to_owned()))
    };
    match finish {
        Ok(()) => FileOutcome::Done,
        Err(reason) => {
            remove_local(part).await;
            FileOutcome::Failed(reason)
        }
    }
}

/// The sentence for a blocking task that ended without an answer.
const STOPPED: &str = "The transfer stopped unexpectedly.";

/// Writes the part file of a download and sets its time.
///
/// @param sftp the session.
/// @param job the file.
/// @param part the part file.
/// @param protect marks the creation of the part file as a step Cancel lets finish.
/// @return the reason as a sentence when it failed.
async fn receive(
    sftp: &SftpSession,
    job: &FileJob,
    part: &Path,
    protect: &Protect,
) -> Result<(), String> {
    let created = {
        let _protected = protect.guard();
        let part = part.to_path_buf();
        tokio::task::spawn_blocking(move || {
            use std::os::windows::fs::OpenOptionsExt;
            // An old PenSSH part file of the same name goes first; create_new then never
            // truncates anything.
            let _ = std::fs::remove_file(&part);
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .attributes(windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN)
                .open(&part)
                .map_err(|error| errors::io_text(&error))
        })
        .await
        .unwrap_or_else(|_| Err(STOPPED.to_owned()))?
    };
    let mut local = tokio::fs::File::from_std(created);
    let mut remote = sftp
        .open(job.source.as_str())
        .await
        .map_err(|error| errors::sftp_text(&error))?;
    let mut buffer = vec![0_u8; BUFFER];
    loop {
        let read = remote
            .read(&mut buffer)
            .await
            .map_err(|error| errors::io_text(&error))?;
        let Some(chunk) = buffer.get(..read).filter(|chunk| !chunk.is_empty()) else {
            break;
        };
        local
            .write_all(chunk)
            .await
            .map_err(|error| errors::io_text(&error))?;
        job.progress
            .fetch_add(u64::try_from(read).unwrap_or(0), Ordering::Relaxed);
    }
    drop(remote);
    local
        .flush()
        .await
        .map_err(|error| errors::io_text(&error))?;
    let file = local.into_std().await;
    let modified = job.modified;
    tokio::task::spawn_blocking(move || {
        if let Some(time) = modified.and_then(|time| u64::try_from(time).ok()) {
            file.set_modified(UNIX_EPOCH + Duration::from_secs(time))
                .map_err(|error| errors::io_text(&error))?;
        }
        Ok(())
    })
    .await
    .unwrap_or_else(|_| Err(STOPPED.to_owned()))
}

/// Deletes a local file off the async loop (best effort).
///
/// @param path the file.
async fn remove_local(path: PathBuf) {
    let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(path)).await;
}

/// Removes the part file of a download after Cancel or a lost connection.
///
/// @param job the file.
pub async fn remove_download_part(job: &FileJob) {
    let (_, part) = download_paths(job);
    remove_local(part).await;
}

/// Creates a row's new remote folders, parents first. A folder under one that failed is not
/// tried.
///
/// @param sftp the session.
/// @param folders (relative path, full path) in order.
/// @return (relative path, reason) of the folders that could not be made.
pub async fn make_remote_folders(
    sftp: &SftpSession,
    folders: &[(Vec<String>, String)],
) -> Vec<(Vec<String>, String)> {
    let mut failed: Vec<(Vec<String>, String)> = Vec::new();
    for (relative, path) in folders {
        if failed
            .iter()
            .any(|(parent, _)| relative.starts_with(parent))
        {
            continue;
        }
        if let Err(error) = sftp.create_dir(path.as_str()).await {
            let there = sftp
                .metadata(path.as_str())
                .await
                .is_ok_and(|attributes| attributes.is_dir());
            if !there {
                failed.push((relative.clone(), errors::sftp_text(&error)));
            }
        }
    }
    failed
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

/// Gives new remote folders their source times (deepest first). A time that cannot be set is
/// left.
///
/// @param sftp the session.
/// @param times (full path, seconds since 1970).
pub async fn set_remote_folder_times(sftp: &SftpSession, times: &[(String, i64)]) {
    for (path, time) in times {
        if let Some(time) = sftp_time(Some(*time)) {
            let attributes = FileAttributes {
                atime: Some(time),
                mtime: Some(time),
                ..FileAttributes::empty()
            };
            let _ = sftp.set_metadata(path.as_str(), attributes).await;
        }
    }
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
    use std::time::Duration;

    use super::{Protect, download_part_name, temp_part_path, unprotected, upload_part_name};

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
}
