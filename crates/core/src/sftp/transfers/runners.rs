//! The jobs a transfer runs: sending or fetching one file, a tar batch, and the checks and clean-up
//! around them.

use super::{
    ARCHIVE_REMOVE_WAIT, Arc, DestEntry, Direction, FileJob, FileOutcome, Ordering, SentFile,
    SftpSession, SharedPool, Stop, StreamEnd, StreamFile, TAR_CLEANUP_WAIT, TarJob, TarOutcome,
    acquire, checking, conflict, discard, discards, lock, pipelined, release, stopped, tar_stream,
    transfer, watch,
};
use crate::sftp::in_flight::{REMOTE_REQUESTS, all_in_order};
use crate::sftp::remote::RemoteFs;

/// Runs one file: takes a session, sends the file, gives the session back. A stop lets a
/// protected step finish (see [`pipelined::Protect`]); then Cancel deletes the part file, while
/// Pause, a lost connection or a closing window keep it for the next try.
///
/// @param pool the sessions.
/// @param limit the most slot sessions.
/// @param job the file.
/// @param stop the stop flag.
/// @return how it ended.
pub(super) async fn run_file(
    pool: &SharedPool,
    limit: usize,
    job: &FileJob,
    stop: &mut watch::Receiver<Stop>,
) -> FileOutcome {
    let lease = tokio::select! {
        lease = acquire(pool, limit) => lease,
        () = stopped(stop) => return FileOutcome::Cancelled,
    };
    let lease = match lease {
        Ok(lease) => lease,
        Err(reason) => return FileOutcome::Failed(reason),
    };
    let part = match (job.direction, &job.resume) {
        // The earlier try's part file, wherever it is (this server's temp folder or the
        // destination folder); one anywhere else is never touched, the file starts again.
        (Direction::Upload, Some(recorded))
            if pipelined::upload_part_allowed(&recorded.path, lock(pool).temp.as_deref()) =>
        {
            recorded.path.clone()
        }
        (Direction::Upload, _) => {
            // The rename try may be another job's: a stop does not wait for it.
            tokio::select! {
                part = upload_part(pool, &lease.session, job) => part,
                () = stopped(stop) => {
                    // A try of this job runs on to its end in a task of its own (it removes its
                    // empty file), so the session is given back, not closed under it.
                    release(pool, lease);
                    return FileOutcome::Cancelled;
                }
            }
        }
        (Direction::Download, _) => String::new(),
    };
    let (protect, mut protected) = pipelined::Protect::new();
    let finished = {
        let mut sending = std::pin::pin!(transfer(&lease.session, job, &part, &protect));
        let finished = tokio::select! {
            outcome = &mut sending => Some(outcome),
            () = stopped(stop) => None,
        };
        match finished {
            Some(outcome) => Some(outcome),
            // Stopped: a protected step runs to its end (or the file finishes meanwhile).
            None => tokio::select! {
                outcome = &mut sending => Some(outcome),
                () = pipelined::unprotected(&mut protected) => None,
            },
        }
    };
    if let Some(outcome) = finished {
        release(pool, lease);
        return outcome;
    }
    let discard_part = discards(stop);
    match job.direction {
        Direction::Upload => {
            if discard_part {
                // The slot's channel still carries the writes that were in flight, so the
                // part file is removed through the first session.
                let main = lock(pool).main.clone();
                let cleaner = main.unwrap_or_else(|| lease.session.clone());
                if !pipelined::remove_remote_part(&cleaner, &part).await {
                    lock(pool).leftovers.push(part);
                }
            }
        }
        Direction::Download => {
            if discard_part {
                pipelined::remove_download_part(job).await;
            }
        }
    }
    // Replies to the requests in flight may still come: the slot session is closed instead
    // of given back.
    discard(pool, lease);
    FileOutcome::Cancelled
}

/// The part file of an upload: `<random>.penssh-part` in the server temp folder when a rename
/// from there into the destination folder works (tried once per folder and connection),
/// otherwise `.<name>.penssh-part` in the destination folder.
///
/// @param pool the sessions (the temp folder and the remembered tries).
/// @param sftp the slot's session.
/// @param job the file.
/// @return the part file's full path.
pub(super) async fn upload_part(
    pool: &SharedPool,
    sftp: &Arc<SftpSession>,
    job: &FileJob,
) -> String {
    let folder = job.folder.clone();
    let sftp = Arc::clone(sftp);
    choose_upload_part(pool, job, |temp: String| {
        try_to_end(async move { pipelined::rename_works(&sftp, &temp, &folder).await })
    })
    .await
}

/// Runs a rename try in a task of its own: a job that is stopped stops waiting for it, but the
/// try still runs to its end, so the empty file it renamed into the destination folder is
/// removed again.
///
/// @param try_rename the try.
/// @return what the try gave; false when its task ended without an answer.
pub(super) async fn try_to_end<Trying>(try_rename: Trying) -> bool
where
    Trying: std::future::Future<Output = bool> + Send + 'static,
{
    tokio::spawn(try_rename).await.unwrap_or(false)
}

/// Chooses the part file of an upload (see [`upload_part`]). Jobs that need the same folder
/// while its try runs wait for that try instead of trying again.
///
/// @param pool the sessions (the temp folder and the remembered tries).
/// @param job the file.
/// @param try_rename tries a rename from the temp folder into the job's folder.
/// @return the part file's full path.
pub(super) async fn choose_upload_part<Try, Trying>(
    pool: &SharedPool,
    job: &FileJob,
    try_rename: Try,
) -> String
where
    Try: FnOnce(String) -> Trying,
    Trying: std::future::Future<Output = bool>,
{
    let fallback = pipelined::upload_part_path(job);
    let (temp, tried) = {
        let mut pool = lock(pool);
        let Some(temp) = pool.temp.clone() else {
            return fallback;
        };
        let tried = Arc::clone(pool.renames.entry(job.folder.clone()).or_default());
        (temp, tried)
    };
    let works = *tried.get_or_init(|| try_rename(temp.clone())).await;
    if works {
        pipelined::temp_part_path(&temp)
    } else {
        fallback
    }
}

/// A batch that ended before tar ran: nothing in the destination changed.
///
/// @param end how it ended.
/// @return the outcome.
pub(super) fn unchanged(end: StreamEnd) -> TarOutcome {
    TarOutcome {
        end,
        clashes: Vec::new(),
        already: Vec::new(),
        unreadable: Vec::new(),
        whole: Some(std::collections::HashSet::new()),
    }
}

/// The window's first session while the connection a job started on is still up.
///
/// @param pool the sessions.
/// @param generation the job's connection.
/// @return the session, or None after a lost connection.
pub(super) fn main_of(pool: &SharedPool, generation: u64) -> Option<Arc<SftpSession>> {
    let pool = lock(pool);
    if pool.generation == generation {
        pool.main.clone()
    } else {
        None
    }
}

/// Deletes a batch's archive on the server (best effort; one left behind is removed by the
/// 1-hour clean-up of the temp folder).
///
/// @param sftp a session on the window's connection.
/// @param archive the archive's full path.
pub(super) async fn remove_archive(sftp: &SftpSession, archive: &str) {
    let _ = tokio::time::timeout(ARCHIVE_REMOVE_WAIT, sftp.remove_file(archive)).await;
}

/// Runs one tar batch: lists the folders that may hold its files now (a file that appeared
/// since Checking goes through the dialog instead), uploads the archive whole to the server
/// temp folder, checks its size and unpacks it. A stop during the upload deletes the archive;
/// the unpack is let finish. When tar fails, the half copies are deleted while the connection
/// is there.
///
/// @param pool the sessions.
/// @param limit the most slot sessions.
/// @param job the batch.
/// @param stop the stop flag.
/// @return how it ended, and the files a clean-up may look at: those that went into the
///   archive, or after a failed unpack those tar named.
pub(super) async fn run_batch(
    pool: &SharedPool,
    limit: usize,
    job: &TarJob,
    stop: &mut watch::Receiver<Stop>,
) -> (TarOutcome, Vec<SentFile>) {
    let (connection, main, generation, temp) = {
        let pool = lock(pool);
        (
            pool.connection.clone(),
            pool.main.clone(),
            pool.generation,
            pool.temp.clone(),
        )
    };
    let (Some(connection), Some(main)) = (connection, main) else {
        let reason = tar_stream::stopped_text(crate::errors::RESET);
        return (unchanged(StreamEnd::Failed(reason)), Vec::new());
    };
    let present = tokio::select! {
        present = present_files(&main, job) => present,
        () = stopped(stop) => return (unchanged(StreamEnd::Stopped), Vec::new()),
    };
    let (clashes, already) = classify(job, present);
    let kept: Vec<usize> = (0..job.files.len())
        .filter(|index| !already.contains(index) && clashes.iter().all(|(clash, _)| clash != index))
        .collect();
    let files: Vec<StreamFile> = kept
        .iter()
        .filter_map(|index| job.files.get(*index).cloned())
        .collect();
    let sent: Vec<SentFile> = kept
        .iter()
        .filter_map(|index| job.sent.get(*index).cloned())
        .collect();
    let outcome = |end: StreamEnd,
                   unreadable: Vec<(usize, String)>,
                   whole: Option<std::collections::HashSet<usize>>| TarOutcome {
        end,
        clashes: clashes.clone(),
        already: already.clone(),
        unreadable,
        whole,
    };
    if files.is_empty() && job.folders.is_empty() {
        return (outcome(StreamEnd::Finished, Vec::new(), None), Vec::new());
    }
    let nothing_whole = Some(std::collections::HashSet::new());
    let lease = tokio::select! {
        lease = acquire(pool, limit) => lease,
        () = stopped(stop) => return (outcome(StreamEnd::Stopped, Vec::new(), nothing_whole), Vec::new()),
    };
    let lease = match lease {
        Ok(lease) => lease,
        Err(reason) => {
            let end = StreamEnd::Failed(tar_stream::stopped_text(&reason));
            return (outcome(end, Vec::new(), nothing_whole), Vec::new());
        }
    };
    let archive = tar_stream::archive_path_on_server(temp.as_deref(), &job.destination);
    let uploaded = tokio::select! {
        result = tar_stream::upload_archive(
            &lease.session,
            &archive,
            job.folders.clone(),
            files,
            job.progress.clone(),
        ) => Some(result),
        () = stopped(stop) => None,
    };
    let unreadable = match uploaded {
        Some(Ok(unreadable)) => {
            release(pool, lease);
            unreadable
        }
        Some(Err(reason)) => {
            discard(pool, lease);
            if let Some(main) = main_of(pool, generation) {
                remove_archive(&main, &archive).await;
            }
            return (
                outcome(StreamEnd::Failed(reason), Vec::new(), nothing_whole),
                Vec::new(),
            );
        }
        None => {
            // The slot's channel still carries writes: the archive goes through the first
            // session, and the slot session is closed.
            discard(pool, lease);
            if let Some(main) = main_of(pool, generation) {
                remove_archive(&main, &archive).await;
            }
            return (
                outcome(StreamEnd::Stopped, Vec::new(), nothing_whole),
                Vec::new(),
            );
        }
    };
    let unreadable: Vec<(usize, String)> = unreadable
        .iter()
        .filter_map(|(position, reason)| kept.get(*position).map(|index| (*index, reason.clone())))
        .collect();
    // From here a stop waits: tar on the server is not cut half way.
    job.unpacking.store(true, Ordering::Relaxed);
    let command = tar_stream::unpack_command(&job.destination, &archive, job.overwrite);
    let reason = match tar_stream::unpack(&connection, &command, &job.report).await {
        Ok(()) => return (outcome(StreamEnd::Finished, unreadable, None), sent),
        Err(reason) => reason,
    };
    let touched = written_files(job, &kept, &sent);
    let whole = match main_of(pool, generation) {
        Some(main) => {
            let whole = delete_half_copies(&main, &touched)
                .await
                .map(|whole_paths| {
                    kept.iter()
                        .zip(&sent)
                        .filter(|(_, file)| whole_paths.contains(&file.path))
                        .map(|(index, _)| *index)
                        .collect()
                });
            remove_archive(&main, &archive).await;
            whole
        }
        None => None,
    };
    (
        outcome(StreamEnd::Failed(reason), unreadable, whole),
        touched,
    )
}

/// Lists the folders a batch must look at before it starts, up to [`REMOTE_REQUESTS`] at a
/// time.
///
/// @param sftp the window's first session.
/// @param job the batch.
/// @return what each of the batch's files finds at its path: (index in the job's files, what
///   is there).
pub(super) async fn present_files<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    job: &TarJob,
) -> Vec<(usize, DestEntry)> {
    let mut present: std::collections::HashMap<String, DestEntry> =
        std::collections::HashMap::new();
    let listings = all_in_order(
        job.existing_folders.clone(),
        REMOTE_REQUESTS,
        |folder: String| list_present(sftp, folder),
    )
    .await;
    for (folder, listing) in job.existing_folders.iter().zip(listings) {
        let Ok(entries) = listing else {
            continue;
        };
        for entry in entries {
            present.insert(
                crate::sftp::remote::join(folder, &entry.name),
                checking::dest_entry(entry),
            );
        }
    }
    job.files
        .iter()
        .enumerate()
        .filter_map(|(index, file)| {
            present
                .get(&job.remote_path(file))
                .map(|entry| (index, entry.clone()))
        })
        .collect()
}

/// Lists one folder a batch looks at.
///
/// @param sftp the window's first session.
/// @param folder the folder.
/// @return its entries, or the reason.
async fn list_present<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    folder: String,
) -> Result<Vec<crate::entry::Entry>, String> {
    crate::sftp::remote::list_kinds(sftp, &folder).await
}

/// Sorts what a batch found at its files' paths: on a restart a file with the same size and
/// time is done; an overwrite batch replaces a file; anything else (and a folder always) is a
/// clash for the queue.
///
/// @param job the batch.
/// @param present (index in the job's files, what is there).
/// @return the clashes, and the indexes of the files already there.
pub(super) fn classify(
    job: &TarJob,
    present: Vec<(usize, DestEntry)>,
) -> (Vec<(usize, DestEntry)>, Vec<usize>) {
    let mut clashes = Vec::new();
    let mut already = Vec::new();
    for (index, entry) in present {
        let Some(file) = job.files.get(index) else {
            continue;
        };
        if !entry.folder
            && job.recheck
            && conflict::same_size_and_time(file.size, file.modified, &entry)
        {
            already.push(index);
        } else if entry.folder || !job.overwrite {
            clashes.push((index, entry));
        }
    }
    (clashes, already)
}

/// The files of a failed unpack that may be half copies: only those tar named. A file it
/// never named, or refused because it was already there (`-k`), is not touched and does not
/// count as whole.
///
/// @param job the batch, with what tar printed.
/// @param kept the indexes (in the job's files) of the files that went into the archive.
/// @param sent the clean-up data of those files, in the same order.
/// @return the files tar may have written.
pub(super) fn written_files(job: &TarJob, kept: &[usize], sent: &[SentFile]) -> Vec<SentFile> {
    let written = tar_stream::written_names(&job.report);
    kept.iter()
        .zip(sent)
        .filter(|(index, _)| {
            job.files
                .get(**index)
                .is_some_and(|file| written.contains(&tar_stream::archive_path(&file.relative)))
        })
        .map(|(_, file)| file.clone())
        .collect()
}

/// Deletes the half copies a failed tar batch left, within [`TAR_CLEANUP_WAIT`].
///
/// @param sftp a session on the window's connection.
/// @param files the batch's files.
/// @return the paths of the whole files, or None when it could not run.
pub(super) async fn delete_half_copies(
    sftp: &SftpSession,
    files: &[SentFile],
) -> Option<std::collections::HashSet<String>> {
    tokio::time::timeout(TAR_CLEANUP_WAIT, tar_stream::clean_up(sftp, files))
        .await
        .ok()
        .flatten()
}
