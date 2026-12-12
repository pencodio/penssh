//! The download side of the pipelined transfers: fetching one file into a part file, resuming an
//! earlier part, and removing what a stopped download left behind.

use super::{
    AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BUFFER, DestEntry, Duration, FileJob, FileOutcome,
    LocalReader, Ordering, PartFile, Path, PathBuf, Protect, RemoteReader, SeekFrom, SftpSession,
    UNIX_EPOCH, download_part_name, errors, local, recheck_outcome, resume, went_on,
};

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
pub(super) fn local_entry(path: &Path, name: &str) -> Result<Option<DestEntry>, String> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(DestEntry {
            name: name.to_owned(),
            folder: metadata.is_dir(),
            size: metadata.len(),
            modified: metadata
                .modified()
                .ok()
                .and_then(super::super::walk::unix_seconds),
            permissions: None,
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(errors::io_text(&error)),
    }
}

/// Brings one file from the server. A file with a part file from an earlier try goes on from
/// it when it still matches (`transfer::resume`); the part file stays when the file stops or
/// fails, for the next try. The caller handles Cancel by dropping the future (after any
/// protected step) and calling [`remove_download_part`].
///
/// @param sftp the slot's session.
/// @param job the file.
/// @param protect marks the steps Cancel must let finish.
/// @return how it ended.
pub async fn download(sftp: &SftpSession, job: &FileJob, protect: &Protect) -> FileOutcome {
    let (destination, part) = download_paths(job);
    if job.recheck || job.overwrite {
        let checked = {
            let destination = destination.clone();
            let name = job.name.clone();
            tokio::task::spawn_blocking(move || local_entry(&destination, &name)).await
        };
        match checked {
            Ok(Ok(Some(entry))) => {
                if let Some(outcome) = recheck_outcome(job, entry) {
                    if outcome == FileOutcome::AlreadyThere {
                        // The file got its name before the stop: a part file of it is stale.
                        remove_local(part).await;
                    }
                    return outcome;
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(reason)) => return FileOutcome::Failed(reason),
            Err(_) => return FileOutcome::Failed(STOPPED.to_owned()),
        }
    }
    let start = match &job.resume {
        Some(recorded) => match download_start(sftp, job, recorded, &part).await {
            Ok(start) => start,
            Err(reason) => return FileOutcome::Failed(reason),
        },
        None => 0,
    };
    if let Err(reason) = receive(sftp, job, &part, protect, start).await {
        return FileOutcome::Failed(reason);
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
        Err(reason) => FileOutcome::Failed(reason),
    }
}

/// Moves the part file of an earlier try to the part name of this one when the file got another
/// name since (Keep both after the destination changed), or deletes it when that name is taken,
/// so no part file is left behind. Blocks.
///
/// @param earlier the part file the earlier try recorded.
/// @param part this try's part file.
pub(super) fn adopt_earlier_part(earlier: &Path, part: &Path) {
    if earlier == part || !earlier.is_file() {
        return;
    }
    if part.exists() || std::fs::rename(earlier, part).is_err() {
        let _ = std::fs::remove_file(earlier);
    }
}

/// The check before a download goes on from its part file on this PC: notes where it goes on
/// from, or notes a part that does not match (the new part file replaces it).
///
/// @param sftp the session.
/// @param job the file.
/// @param recorded the part file as the earlier try recorded it.
/// @param part the part file's path.
/// @return the offset to go on from (0: from the beginning), or why the source cannot be read.
pub(super) async fn download_start(
    sftp: &SftpSession,
    job: &FileJob,
    recorded: &PartFile,
    part: &Path,
) -> Result<u64, String> {
    let attributes = sftp
        .metadata(job.source.as_str())
        .await
        .map_err(|error| errors::sftp_text(&error))?;
    let size = attributes.size.unwrap_or(0);
    let modified = attributes.mtime.map(i64::from);
    let part_size = {
        let part = part.to_path_buf();
        let earlier = PathBuf::from(&recorded.path);
        tokio::task::spawn_blocking(move || {
            adopt_earlier_part(&earlier, &part);
            std::fs::metadata(&part)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|metadata| metadata.len())
        })
        .await
        .unwrap_or(None)
    };
    let recorded = PartFile {
        path: part.to_string_lossy().into_owned(),
        ..recorded.clone()
    };
    let checked = resume::check(
        &recorded,
        size,
        modified,
        part_size,
        &mut RemoteReader {
            sftp,
            path: job.source.clone(),
        },
        &mut LocalReader {
            path: part.to_path_buf(),
        },
    )
    .await?;
    Ok(went_on(job, &recorded, checked))
}

/// The sentence for a blocking task that ended without an answer.
pub(super) const STOPPED: &str = "The transfer stopped unexpectedly.";

/// Writes the part file of a download and sets its time.
///
/// @param sftp the session.
/// @param job the file.
/// @param part the part file.
/// @param protect marks the creation of the part file as a step Cancel lets finish.
/// @param start the bytes already in the part file (0: a new part file).
/// @return the reason as a sentence when it failed.
pub(super) async fn receive(
    sftp: &SftpSession,
    job: &FileJob,
    part: &Path,
    protect: &Protect,
    start: u64,
) -> Result<(), String> {
    let opened = {
        let _protected = protect.guard();
        let opening = part.to_path_buf();
        let opened = tokio::task::spawn_blocking(move || {
            use std::os::windows::fs::OpenOptionsExt;
            if start > 0 {
                // Going on: the part file is opened for writing, never truncated.
                return std::fs::OpenOptions::new()
                    .write(true)
                    .open(&opening)
                    .map_err(|error| errors::io_text(&error));
            }
            // An old part file of the same name goes first (one that did not match, or one of
            // an earlier PenSSH); create_new then never truncates anything.
            let _ = std::fs::remove_file(&opening);
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .attributes(windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN)
                .open(&opening)
                .map_err(|error| errors::io_text(&error))
        })
        .await
        .unwrap_or_else(|_| Err(STOPPED.to_owned()))?;
        if start == 0 {
            job.track.set_part(PartFile {
                path: part.to_string_lossy().into_owned(),
                size: job.size,
                modified: job.modified,
            });
        }
        opened
    };
    let mut local = tokio::fs::File::from_std(opened);
    let mut remote = sftp
        .open(job.source.as_str())
        .await
        .map_err(|error| errors::sftp_text(&error))?;
    if start > 0 {
        local
            .seek(SeekFrom::Start(start))
            .await
            .map_err(|error| errors::io_text(&error))?;
        remote
            .seek(SeekFrom::Start(start))
            .await
            .map_err(|error| errors::io_text(&error))?;
    }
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
pub(super) async fn remove_local(path: PathBuf) {
    let _ = tokio::task::spawn_blocking(move || std::fs::remove_file(path)).await;
}

/// Removes the part file of a download after Cancel.
///
/// @param job the file.
pub async fn remove_download_part(job: &FileJob) {
    let (_, part) = download_paths(job);
    remove_local(part).await;
}
