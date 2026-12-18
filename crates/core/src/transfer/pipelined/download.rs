//! The download side of the pipelined transfers: fetching one file into a part file, resuming an
//! earlier part, and removing what a stopped download left behind.

use super::{
    AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BUFFER, DestEntry, Duration, FileJob, FileOutcome,
    LocalReader, Ordering, PartFile, Path, PathBuf, Protect, RemoteReader, SeekFrom, SftpSession,
    UNIX_EPOCH, download_part_name, errors, local, recheck_outcome, resume, went_on,
};
use std::sync::atomic::AtomicU64;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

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
    job.track.note_started();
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
    copy_gathered(&mut remote, &mut local, &job.progress).await?;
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

/// Copies a download into its part file. Each read gives at most one request's bytes; the
/// bytes that are already there are gathered and written up to a [`BUFFER`] at a time, so the
/// disk is not asked for each request. Before waiting for the server, what was gathered is
/// written: a stop (which drops this future while it waits) never loses bytes, and the progress
/// counts only bytes handed to the part file.
///
/// @param remote the remote file.
/// @param local the part file.
/// @param progress the bytes written so far.
/// @return the reason as a sentence when a read or a write failed.
pub(super) async fn copy_gathered<Remote, Local>(
    remote: &mut Remote,
    local: &mut Local,
    progress: &AtomicU64,
) -> Result<(), String>
where
    Remote: AsyncRead + Unpin,
    Local: AsyncWrite + Unpin,
{
    let mut buffer = vec![0_u8; BUFFER];
    let mut filled = 0;
    loop {
        let free = buffer.get_mut(filled..).unwrap_or_default();
        let read = match read_now(remote, free).await {
            Some(result) => result,
            None => {
                write_gathered(local, &buffer, filled, progress).await?;
                filled = 0;
                remote.read(&mut buffer).await
            }
        };
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                // What was read before the failure goes to the part file, for the next try;
                // the flush lets a failed earlier write show and end before the next try.
                write_gathered(local, &buffer, filled, progress).await?;
                local
                    .flush()
                    .await
                    .map_err(|flush_error| errors::io_text(&flush_error))?;
                return Err(errors::io_text(&error));
            }
        };
        filled += read;
        if read == 0 || filled >= BUFFER {
            write_gathered(local, &buffer, filled, progress).await?;
            filled = 0;
        }
        if read == 0 {
            return Ok(());
        }
    }
}

/// Reads from the remote file only when bytes are there without waiting.
///
/// @param remote the remote file.
/// @param free where the bytes go (not empty).
/// @return the bytes read or the error, or None when the read would wait.
async fn read_now<Remote: AsyncRead + Unpin>(
    remote: &mut Remote,
    free: &mut [u8],
) -> Option<std::io::Result<usize>> {
    std::future::poll_fn(|context| {
        let mut read = ReadBuf::new(free);
        match std::pin::Pin::new(&mut *remote).poll_read(context, &mut read) {
            std::task::Poll::Ready(result) => {
                std::task::Poll::Ready(Some(result.map(|()| read.filled().len())))
            }
            std::task::Poll::Pending => std::task::Poll::Ready(None),
        }
    })
    .await
}

/// Writes the gathered bytes of a download to its part file and counts them.
///
/// @param local the part file.
/// @param buffer the buffer.
/// @param filled the bytes at its start to write.
/// @param progress the bytes written so far.
/// @return the reason as a sentence when the write failed.
async fn write_gathered<Local: AsyncWrite + Unpin>(
    local: &mut Local,
    buffer: &[u8],
    filled: usize,
    progress: &AtomicU64,
) -> Result<(), String> {
    let Some(gathered) = buffer.get(..filled).filter(|gathered| !gathered.is_empty()) else {
        return Ok(());
    };
    local
        .write_all(gathered)
        .await
        .map_err(|error| errors::io_text(&error))?;
    progress.fetch_add(u64::try_from(filled).unwrap_or(0), Ordering::Relaxed);
    Ok(())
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

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::task::{Context, Poll};

    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    use super::copy_gathered;

    /// A remote file that answers each read with at most one request of bytes, and fails after
    /// a number of bytes when asked.
    struct Requests {
        data: Vec<u8>,
        at: usize,
        request: usize,
        fail_at: Option<usize>,
        /// After this many bytes the server goes quiet: reads wait for ever.
        quiet_at: Option<usize>,
    }

    impl AsyncRead for Requests {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _context: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if self.quiet_at.is_some_and(|quiet_at| self.at >= quiet_at) {
                return Poll::Pending;
            }
            if self.fail_at.is_some_and(|fail_at| self.at >= fail_at) {
                return Poll::Ready(Err(std::io::Error::other("connection lost")));
            }
            let end = (self.at + self.request)
                .min(self.data.len())
                .min(self.at + buffer.remaining());
            let at = self.at;
            buffer.put_slice(&self.data[at..end]);
            self.at = end;
            Poll::Ready(Ok(()))
        }
    }

    /// A part file that keeps what it gets and counts the writes.
    #[derive(Default)]
    struct Disk {
        data: Vec<u8>,
        writes: usize,
        flushes: usize,
    }

    impl AsyncWrite for Disk {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _context: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.data.extend_from_slice(bytes);
            self.writes += 1;
            Poll::Ready(Ok(bytes.len()))
        }

        fn poll_flush(
            mut self: Pin<&mut Self>,
            _context: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            self.flushes += 1;
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: Pin<&mut Self>,
            _context: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    fn data(size: usize) -> Vec<u8> {
        (0..size)
            .map(|index| u8::try_from(index % 251).unwrap())
            .collect()
    }

    #[test]
    fn a_download_is_written_a_buffer_at_a_time() {
        let size = 3 * 1024 * 1024 + 512 * 1024;
        let mut remote = Requests {
            data: data(size),
            at: 0,
            request: 128 * 1024,
            fail_at: None,
            quiet_at: None,
        };
        let mut disk = Disk::default();
        let progress = AtomicU64::new(0);
        runtime()
            .block_on(copy_gathered(&mut remote, &mut disk, &progress))
            .unwrap();
        assert_eq!(disk.data, data(size));
        assert_eq!(
            disk.writes, 4,
            "28 reads of 128 KiB, written as 1 + 1 + 1 + 0.5 MiB"
        );
        assert_eq!(progress.load(Ordering::Relaxed), size as u64);
    }

    #[test]
    fn what_came_before_a_failed_read_is_kept() {
        let mut remote = Requests {
            data: data(1024 * 1024),
            at: 0,
            request: 100 * 1024,
            fail_at: Some(300 * 1024),
            quiet_at: None,
        };
        let mut disk = Disk::default();
        let progress = AtomicU64::new(0);
        let result = runtime().block_on(copy_gathered(&mut remote, &mut disk, &progress));
        assert_eq!(
            result,
            Err(crate::errors::io_text(&std::io::Error::other(
                "connection lost"
            )))
        );
        assert_eq!(disk.data, data(300 * 1024));
        assert_eq!(progress.load(Ordering::Relaxed), 300 * 1024);
        assert_eq!(
            disk.flushes, 1,
            "the part file is flushed before the failure is given"
        );
    }

    #[test]
    fn a_stop_while_the_server_is_quiet_loses_nothing_that_was_counted() {
        let mut remote = Requests {
            data: data(1024 * 1024),
            at: 0,
            request: 100 * 1024,
            fail_at: None,
            quiet_at: Some(300 * 1024),
        };
        let mut disk = Disk::default();
        let progress = AtomicU64::new(0);
        runtime().block_on(async {
            tokio::select! {
                _ = copy_gathered(&mut remote, &mut disk, &progress) => {
                    panic!("the copy ended while the server was quiet");
                }
                () = tokio::task::yield_now() => {}
            }
        });
        assert_eq!(disk.data, data(300 * 1024), "what came is in the part file");
        assert_eq!(progress.load(Ordering::Relaxed), 300 * 1024);
    }
}
