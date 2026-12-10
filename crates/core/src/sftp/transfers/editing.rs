//! Remote files opened for editing in a window's task (docs/spec.md, Milestone 7, "Opening
//! files"): the copy is downloaded to
//! `%LOCALAPPDATA%\penssh\temp\<instance>\<16 random hex>\<name>` with the remote time and opened with its Windows app; once a second the copies are looked at
//! (`transfer::edit::Watch`), and each save is uploaded to the original path (part file and
//! rename, the copy's time kept) after the server's file was compared with the one this row
//! last downloaded or uploaded. When they differ, the 2.2b question asks first.
//!
//! Opening starts at once, outside the parallel limit. A lost connection stops the work; the
//! download and the waiting saves go on after reconnecting. Stop and closing the window end the
//! watch and delete the copy's folder (a copy its app still holds stays until PenSSH starts
//! again). The Log has the paths, never the content.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use tokio::sync::watch;

use super::{SharedPool, Stop, TransferDone, Transfers, lock, run_file};
use crate::local;
use crate::sftp::Folder;
use crate::ssh::LogLevel;
use crate::transfer::Direction;
use crate::transfer::conflict;
use crate::transfer::edit::{self, CopyFacts, EditAnswer, RemoteFacts, SaveUpload, WATCH_EVERY};
use crate::transfer::pipelined;
use crate::transfer::queue::{FileJob, FileOutcome, RowId};
use crate::transfer::resume::FileTrack;

/// Deleting a stopped file's copy waits this long for its work to end.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// How the download of a copy ended.
pub(in crate::sftp) enum Downloaded {
    /// The copy is there: the server's file as downloaded, and the copy as it is now.
    Done(RemoteFacts, CopyFacts),
    Failed(String),
    /// Stopped by a lost connection (or Stop): it starts again after reconnecting.
    Stopped,
}

/// How the look at the server's file before a save ended.
pub(in crate::sftp) enum Checked {
    /// The server's file is the one this row last downloaded or uploaded.
    Same,
    /// It changed (None: deleted); Keep both would upload as `free_name`.
    Changed {
        server: Option<RemoteFacts>,
        free_name: String,
    },
    Failed(String),
    Stopped,
}

/// How the upload of a save ended.
pub(in crate::sftp) enum Saved {
    /// Uploaded; for the original path, the server's file after it.
    Done(Option<RemoteFacts>),
    /// Uploaded, but the copy changed while it was read: the server has a mix of two saves.
    /// For the original path, the server's file after it.
    Overtaken(Option<RemoteFacts>),
    Failed(String),
    Stopped,
}

/// What the work of an opened file reports back.
pub(in crate::sftp) enum EditDone {
    /// The remote size, known when the download starts (for the progress bar).
    Size {
        row: RowId,
        size: u64,
    },
    Downloaded {
        row: RowId,
        result: Downloaded,
    },
    /// The copies were looked at: (row, facts and whether the copy opens for reading).
    Looked {
        looks: Vec<(RowId, Option<(CopyFacts, bool)>)>,
    },
    Checked {
        row: RowId,
        result: Checked,
    },
    Saved {
        row: RowId,
        upload: SaveUpload,
        result: Saved,
    },
    /// The copy's app could not be started.
    LaunchFailed {
        name: String,
        reason: String,
    },
}

impl Transfers {
    /// Tells whether the window is connected.
    ///
    /// @return true with a live first session.
    fn has_connection(&self) -> bool {
        lock(&self.pool).main.is_some()
    }

    /// Open on a remote file: downloads it to a new temp copy and opens that, or opens the
    /// copy again when the path is open already.
    ///
    /// @param folder the remote folder.
    /// @param name the file name.
    pub(in crate::sftp) fn open_remote(&mut self, folder: &Folder, name: &str) {
        let title = format!("Could not open {name}.");
        let path = folder.path_of(name);
        if let Some(row) = self.edits.find_path(&path) {
            if row.is_open() {
                let copy = row.copy();
                self.logs
                    .push((LogLevel::Info, format!("Opened {path} for editing")));
                self.launch(name, copy);
            }
            return;
        }
        if let Some(reason) = conflict::windows_name_problem(name) {
            self.banners.push((title, reason));
            return;
        }
        let Some(root) = self.edit_temp.clone() else {
            self.banners.push((
                title,
                "The temp folder for opened files could not be made in %LOCALAPPDATA%\\penssh\\temp."
                    .to_owned(),
            ));
            return;
        };
        if !self.has_connection() {
            self.banners.push((
                title,
                "Not connected. Wait for the connection, then try again.".to_owned(),
            ));
            return;
        }
        let id = self.queue.new_row_id();
        self.edits
            .add(id, folder, name, edit::new_copy_folder(&root));
        self.dirty = true;
        self.edits_pump();
    }

    /// Stop on an Editing row: ends the watch and the row's work, removes the row and deletes
    /// the copy's folder once the work ended.
    ///
    /// @param row the row.
    pub(in crate::sftp) fn stop_editing(&mut self, row: RowId) {
        let Some(removed) = self.edits.remove(row) else {
            return;
        };
        let job = self.edit_jobs.remove(&row).map(|(stop, task)| {
            let _ = stop.send(Stop::Discard);
            task
        });
        let folder = removed.copy_folder;
        tokio::spawn(async move {
            if let Some(task) = job {
                let _ = tokio::time::timeout(STOP_WAIT, task).await;
            }
            // A copy its app still holds stays until PenSSH starts again.
            let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(folder)).await;
        });
        self.logs.push((
            LogLevel::Info,
            format!("Stopped editing {}", removed.remote_path),
        ));
        self.dirty = true;
    }

    /// An answer of the 2.2b dialog.
    ///
    /// @param serial the question's serial.
    /// @param answer the chosen option.
    pub(in crate::sftp) fn answer_edit(&mut self, serial: u64, answer: EditAnswer) {
        let row = self
            .edits
            .question()
            .filter(|question| question.serial == serial);
        match self.edits.answer(serial, answer) {
            Some(upload) => self.start_save(upload),
            None => {
                if let Some(question) = row
                    && answer == EditAnswer::DontUpload
                {
                    self.logs.push((
                        LogLevel::Info,
                        format!(
                            "Did not upload a save of {}",
                            crate::sftp::remote::join(&question.folder, &question.name)
                        ),
                    ));
                }
            }
        }
        self.dirty = true;
    }

    /// The folders of the opened copies, deleted when the window closes.
    ///
    /// @return the folders.
    pub(in crate::sftp) fn edit_folders(&self) -> Vec<PathBuf> {
        self.edits
            .rows()
            .iter()
            .map(|row| row.copy_folder.clone())
            .collect()
    }

    /// The connection dropped: the opened files' work stops (its results come back as
    /// stopped) and open questions go.
    pub(super) fn edits_disconnected(&mut self) {
        for (stop, _) in self.edit_jobs.values() {
            let _ = stop.send(Stop::Discard);
        }
        self.edits.disconnected();
    }

    /// Starts the downloads and save checks that can start now.
    pub(super) fn edits_pump(&mut self) {
        if !self.server_ready || !self.has_connection() {
            return;
        }
        for row in self.edits.start_downloads() {
            self.start_download(row);
        }
        for (row, path) in self.edits.start_checks() {
            self.start_check_save(row, path);
        }
    }

    /// Looks at the watched copies once a second.
    ///
    /// @param now the time.
    pub(super) fn edits_tick(&mut self, now: Instant) {
        if self.looking || now.saturating_duration_since(self.last_look) < WATCH_EVERY {
            return;
        }
        let watched = self.edits.watched();
        if watched.is_empty() {
            return;
        }
        self.looking = true;
        self.last_look = now;
        let done = self.done.clone();
        tokio::spawn(async move {
            let looks = tokio::task::spawn_blocking(move || {
                watched
                    .into_iter()
                    .map(|(row, copy)| (row, edit::read_copy(&copy)))
                    .collect()
            })
            .await
            .unwrap_or_default();
            let _ = done.send(TransferDone::Edit(EditDone::Looked { looks }));
        });
    }

    /// Handles a report of an opened file's work.
    ///
    /// @param done the report.
    /// @param now the time.
    pub(super) fn edit_finished(&mut self, done: EditDone, now: Instant) {
        match done {
            EditDone::Size { row, size } => self.edits.set_size(row, size),
            EditDone::Downloaded { row, result } => {
                self.edit_jobs.remove(&row);
                self.downloaded(row, result);
            }
            EditDone::Looked { looks } => {
                self.looking = false;
                for (row, look) in looks {
                    let (facts, readable) = match look {
                        Some((facts, readable)) => (Some(facts), readable),
                        None => (None, false),
                    };
                    self.edits.looked(row, facts, readable, now);
                }
            }
            EditDone::Checked { row, result } => {
                self.edit_jobs.remove(&row);
                self.checked_save(row, result);
            }
            EditDone::Saved {
                row,
                upload,
                result,
            } => {
                self.edit_jobs.remove(&row);
                self.saved(row, &upload, result);
            }
            EditDone::LaunchFailed { name, reason } => {
                self.banners
                    .push((format!("Could not open {name}."), reason));
            }
        }
    }

    /// A download ended: the copy opens, or the row goes with a banner, or it waits for the
    /// next connection.
    ///
    /// @param row the row.
    /// @param result how it ended.
    fn downloaded(&mut self, row: RowId, result: Downloaded) {
        match result {
            Downloaded::Done(remote, copy) => {
                if !self.edits.opened(row, remote, copy) {
                    return;
                }
                if let Some(opened) = self.edits.row(row) {
                    let (name, path, copy) = (
                        opened.name.clone(),
                        opened.remote_path.clone(),
                        opened.copy(),
                    );
                    self.logs
                        .push((LogLevel::Info, format!("Opened {path} for editing")));
                    self.launch(&name, copy);
                }
            }
            Downloaded::Failed(reason) => {
                if let Some(removed) = self.edits.remove(row) {
                    self.logs.push((
                        LogLevel::Error,
                        format!("{}: {reason}", removed.remote_path),
                    ));
                    self.banners
                        .push((format!("Could not open {}.", removed.name), reason));
                    let folder = removed.copy_folder;
                    tokio::spawn(async move {
                        let _ =
                            tokio::task::spawn_blocking(move || std::fs::remove_dir_all(folder))
                                .await;
                    });
                }
            }
            Downloaded::Stopped => self.edits.download_stopped(row),
        }
    }

    /// The server's file was looked at before a save: the save goes, or the 2.2b question
    /// asks.
    ///
    /// @param row the row.
    /// @param result what the look found.
    fn checked_save(&mut self, row: RowId, result: Checked) {
        match result {
            Checked::Same => {
                if let Some(upload) = self.edits.upload_original(row) {
                    self.start_save(upload);
                }
            }
            Checked::Changed { server, free_name } => self.edits.ask(row, server, free_name),
            Checked::Failed(reason) => self.save_failed(row, None, &reason),
            Checked::Stopped => self.edits.save_stopped(row),
        }
    }

    /// An upload of a save ended.
    ///
    /// @param row the row.
    /// @param upload what was uploaded.
    /// @param result how it ended.
    fn saved(&mut self, row: RowId, upload: &SaveUpload, result: Saved) {
        match result {
            Saved::Done(remote) => {
                let path = crate::sftp::remote::join(&upload.folder, &upload.name);
                self.logs
                    .push((LogLevel::Info, format!("Uploaded {path} after a save")));
                self.edits.save_ended(
                    row,
                    upload.facts,
                    Ok(remote),
                    &crate::time::local_hours_minutes(),
                );
            }
            Saved::Overtaken(remote) => self.edits.save_overtaken(row, upload.facts, remote),
            Saved::Failed(reason) => self.save_failed(row, Some(upload.facts), &reason),
            Saved::Stopped => self.edits.save_stopped(row),
        }
    }

    /// A save could not be uploaded: the row says "Not saved", with a banner and a Log line.
    ///
    /// @param row the row.
    /// @param uploaded the copy's facts the upload was for, or None when the check failed.
    /// @param reason why.
    fn save_failed(&mut self, row: RowId, uploaded: Option<CopyFacts>, reason: &str) {
        if let Some(found) = self.edits.row(row) {
            let (name, path) = (found.name.clone(), found.remote_path.clone());
            self.logs
                .push((LogLevel::Error, format!("{path}: {reason}")));
            self.banners
                .push((format!("Could not upload {name}."), reason.to_owned()));
        }
        match uploaded {
            Some(facts) => self
                .edits
                .save_ended(row, facts, Err(reason.to_owned()), ""),
            None => self.edits.check_failed(row),
        }
    }

    /// Opens a copy with its Windows app, off the async loop.
    ///
    /// @param name the file name, for the banner.
    /// @param copy the copy.
    fn launch(&mut self, name: &str, copy: PathBuf) {
        if !self.open_copies {
            return;
        }
        let done = self.done.clone();
        let name = name.to_owned();
        tokio::spawn(async move {
            let opened = tokio::task::spawn_blocking(move || local::open_with_app(&copy))
                .await
                .unwrap_or_else(|_| Err("The app could not be started.".to_owned()));
            if let Err(reason) = opened {
                let _ = done.send(TransferDone::Edit(EditDone::LaunchFailed { name, reason }));
            }
        });
    }

    /// Starts the download of a row's copy.
    ///
    /// @param row the row.
    fn start_download(&mut self, row: RowId) {
        let Some(found) = self.edits.row(row) else {
            return;
        };
        let target = DownloadTarget {
            row,
            remote_path: found.remote_path.clone(),
            name: found.name.clone(),
            copy_folder: found.copy_folder.clone(),
            progress: found.progress.clone(),
        };
        let (stop, mut stop_receiver) = watch::channel(Stop::Run);
        let pool = self.pool.clone();
        let limit = self.parallel;
        let done = self.done.clone();
        let task = tokio::spawn(async move {
            let result = download_copy(&pool, limit, &target, &done, &mut stop_receiver).await;
            let _ = done.send(TransferDone::Edit(EditDone::Downloaded { row, result }));
        });
        self.edit_jobs.insert(row, (stop, task));
    }

    /// Starts the look at the server's file before a save.
    ///
    /// @param row the row.
    /// @param path the remote file's full path.
    fn start_check_save(&mut self, row: RowId, path: String) {
        let Some(found) = self.edits.row(row) else {
            return;
        };
        let (folder, name) = (found.folder.clone(), found.name.clone());
        let remembered = found.remembered();
        let (stop, mut stop_receiver) = watch::channel(Stop::Run);
        let pool = self.pool.clone();
        let done = self.done.clone();
        let task = tokio::spawn(async move {
            let result = tokio::select! {
                result = check_server(&pool, &path, &folder, &name, remembered) => result,
                () = super::stopped(&mut stop_receiver) => Checked::Stopped,
            };
            let _ = done.send(TransferDone::Edit(EditDone::Checked { row, result }));
        });
        self.edit_jobs.insert(row, (stop, task));
    }

    /// Starts the upload of a save.
    ///
    /// @param upload what to upload where.
    fn start_save(&mut self, upload: SaveUpload) {
        let row = upload.row;
        let (stop, mut stop_receiver) = watch::channel(Stop::Run);
        let pool = self.pool.clone();
        let limit = self.parallel;
        let done = self.done.clone();
        let task = tokio::spawn(async move {
            let result = upload_save(&pool, limit, &upload, &mut stop_receiver).await;
            let _ = done.send(TransferDone::Edit(EditDone::Saved {
                row,
                upload,
                result,
            }));
        });
        self.edit_jobs.insert(row, (stop, task));
    }
}

/// What a download job needs of its row.
struct DownloadTarget {
    row: RowId,
    remote_path: String,
    name: String,
    copy_folder: PathBuf,
    progress: Arc<AtomicU64>,
}

/// The server's facts of a file.
///
/// @param sftp the session.
/// @param path the remote path.
/// @return the facts, None when the file is gone, or the reason it could not be read.
async fn remote_facts(sftp: &SftpSession, path: &str) -> Result<Option<RemoteFacts>, String> {
    match sftp.metadata(path).await {
        Ok(attributes) => {
            if attributes.is_dir() {
                return Err(conflict::FOLDER_EXISTS.to_owned());
            }
            Ok(Some(RemoteFacts {
                size: attributes.size.unwrap_or(0),
                modified: attributes.mtime.map(i64::from),
            }))
        }
        Err(error) if pipelined::is_missing(&error) => Ok(None),
        Err(error) => Err(crate::errors::sftp_text(&error)),
    }
}

/// The connection a job started on, to tell a failure from a lost connection.
///
/// @param pool the sessions.
/// @return the first session and the connection's generation, or None when not connected.
fn session_of(pool: &SharedPool) -> Option<(Arc<SftpSession>, u64)> {
    let pool = lock(pool);
    pool.main.clone().map(|main| (main, pool.generation))
}

/// Tells whether the connection a job started on is gone.
///
/// @param pool the sessions.
/// @param generation the job's connection.
/// @return true after a lost connection.
fn connection_gone(pool: &SharedPool, generation: u64) -> bool {
    let pool = lock(pool);
    pool.generation != generation || pool.main.is_none()
}

/// Downloads a row's copy: reads the server's file, makes the copy's folder and brings the
/// file with its remote time (part file, then its name).
///
/// @param pool the sessions.
/// @param limit the most slot sessions.
/// @param target the row's file.
/// @param done where the size is reported.
/// @param stop the stop flag.
/// @return how it ended.
async fn download_copy(
    pool: &SharedPool,
    limit: usize,
    target: &DownloadTarget,
    done: &tokio::sync::mpsc::UnboundedSender<TransferDone>,
    stop: &mut watch::Receiver<Stop>,
) -> Downloaded {
    let Some((main, generation)) = session_of(pool) else {
        return Downloaded::Stopped;
    };
    let facts = tokio::select! {
        facts = remote_facts(&main, &target.remote_path) => facts,
        () = super::stopped(stop) => return Downloaded::Stopped,
    };
    let remote = match facts {
        Ok(Some(remote)) => remote,
        Ok(None) => return Downloaded::Failed(crate::errors::NOT_FOUND.to_owned()),
        Err(_) if connection_gone(pool, generation) => return Downloaded::Stopped,
        Err(reason) => return Downloaded::Failed(reason),
    };
    let _ = done.send(TransferDone::Edit(EditDone::Size {
        row: target.row,
        size: remote.size,
    }));
    let folder = target.copy_folder.clone();
    let made = tokio::task::spawn_blocking(move || std::fs::create_dir_all(folder))
        .await
        .map_or_else(
            |_| Err("The temp folder could not be made.".to_owned()),
            |made| made.map_err(|error| crate::errors::io_text(&error)),
        );
    if let Err(reason) = made {
        return Downloaded::Failed(reason);
    }
    let job = FileJob {
        job: target.row,
        row: target.row,
        direction: Direction::Download,
        source: target.remote_path.clone(),
        folder: target.copy_folder.to_string_lossy().into_owned(),
        name: target.name.clone(),
        size: remote.size,
        modified: remote.modified,
        overwrite: false,
        recheck: false,
        agreed: None,
        resume: None,
        progress: target.progress.clone(),
        track: Arc::new(FileTrack::default()),
    };
    match run_file(pool, limit, &job, stop).await {
        FileOutcome::Done => {}
        FileOutcome::Cancelled => return Downloaded::Stopped,
        FileOutcome::Failed(_) if connection_gone(pool, generation) => return Downloaded::Stopped,
        FileOutcome::Failed(reason) => return Downloaded::Failed(reason),
        FileOutcome::AlreadyThere | FileOutcome::Exists(_) => {
            return Downloaded::Failed(conflict::FILE_EXISTS.to_owned());
        }
    }
    let copy = target.copy_folder.join(&target.name);
    match tokio::task::spawn_blocking(move || edit::read_copy(&copy)).await {
        Ok(Some((facts, _))) => Downloaded::Done(remote, facts),
        _ => Downloaded::Failed(crate::errors::NOT_FOUND.to_owned()),
    }
}

/// Looks at the server's file before a save is uploaded, and finds the Keep both name when it
/// changed.
///
/// @param pool the sessions.
/// @param path the remote file's full path.
/// @param folder the remote folder's full path.
/// @param name the file name.
/// @param remembered the server's file as this row last downloaded or uploaded it.
/// @return what it found.
async fn check_server(
    pool: &SharedPool,
    path: &str,
    folder: &str,
    name: &str,
    remembered: Option<RemoteFacts>,
) -> Checked {
    let Some((main, generation)) = session_of(pool) else {
        return Checked::Stopped;
    };
    let server = match remote_facts(&main, path).await {
        Ok(server) => server,
        Err(_) if connection_gone(pool, generation) => return Checked::Stopped,
        Err(reason) => return Checked::Failed(reason),
    };
    if edit::server_unchanged(remembered, server) {
        return Checked::Same;
    }
    let names: Vec<String> = match crate::sftp::remote::list(&main, folder).await {
        Ok(entries) => entries.into_iter().map(|entry| entry.name).collect(),
        Err(_) if connection_gone(pool, generation) => return Checked::Stopped,
        Err(_) => vec![name.to_owned()],
    };
    let taken = |candidate: &str| names.iter().any(|existing| existing == candidate);
    Checked::Changed {
        server,
        free_name: conflict::free_name(name, &taken),
    }
}

/// Uploads a save: the copy goes to a part file, gets the copy's time and replaces the
/// original (or takes the Keep both name). After an upload to the original path the server's
/// file is read again, so the next save compares with it.
///
/// @param pool the sessions.
/// @param limit the most slot sessions.
/// @param upload what to upload where.
/// @param stop the stop flag.
/// @return how it ended.
async fn upload_save(
    pool: &SharedPool,
    limit: usize,
    upload: &SaveUpload,
    stop: &mut watch::Receiver<Stop>,
) -> Saved {
    let Some((_, generation)) = session_of(pool) else {
        return Saved::Stopped;
    };
    let job = FileJob {
        job: upload.row,
        row: upload.row,
        direction: Direction::Upload,
        source: upload.copy.to_string_lossy().into_owned(),
        folder: upload.folder.clone(),
        name: upload.name.clone(),
        size: upload.facts.size,
        modified: upload.facts.modified_seconds(),
        overwrite: upload.original,
        recheck: false,
        agreed: None,
        resume: None,
        progress: Arc::new(AtomicU64::new(0)),
        track: Arc::new(FileTrack::default()),
    };
    match run_file(pool, limit, &job, stop).await {
        FileOutcome::Done => {}
        FileOutcome::Cancelled => return Saved::Stopped,
        FileOutcome::Failed(_) if connection_gone(pool, generation) => return Saved::Stopped,
        FileOutcome::Failed(reason) => return Saved::Failed(reason),
        FileOutcome::AlreadyThere | FileOutcome::Exists(_) => {
            return Saved::Failed(conflict::FILE_EXISTS.to_owned());
        }
    }
    // The upload reads the copy to its end: a save made meanwhile can be in it.
    let copy = upload.copy.clone();
    let after = tokio::task::spawn_blocking(move || edit::read_copy(&copy))
        .await
        .ok()
        .flatten()
        .map(|(facts, _)| facts);
    let overtaken = after != Some(upload.facts);
    let remote = if upload.original {
        let written = RemoteFacts {
            size: upload.facts.size,
            modified: upload.facts.modified_seconds(),
        };
        let read_again = match session_of(pool) {
            Some((main, _)) => remote_facts(
                &main,
                &crate::sftp::remote::join(&upload.folder, &upload.name),
            )
            .await
            .ok()
            .flatten(),
            None => None,
        };
        Some(read_again.unwrap_or(written))
    } else {
        None
    };
    if overtaken {
        Saved::Overtaken(remote)
    } else {
        Saved::Done(remote)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant, SystemTime};

    use tokio::sync::mpsc;

    use super::super::Transfers;
    use super::{Checked, Downloaded, EditDone, Saved};
    use crate::sftp::{Folder, SftpSnapshot};
    use crate::ssh::LogLevel;
    use crate::transfer::Direction;
    use crate::transfer::edit::{CopyFacts, EditAnswer, RemoteFacts, SaveUpload};
    use crate::transfer::queue::{RowIcon, RowLabel, RowRequest, RowState};

    /// Transfers that are not connected.
    ///
    /// @param root the temp folder of opened files.
    /// @return the transfers.
    fn transfers(root: Option<PathBuf>) -> Transfers {
        let (done, _reports) = mpsc::unbounded_channel();
        let mut transfers = Transfers::new(4, true, done);
        transfers.set_editing(root, false);
        transfers
    }

    /// An empty snapshot to fill.
    ///
    /// @return the snapshot.
    fn snapshot() -> SftpSnapshot {
        crate::sftp::fake::empty_snapshot("web-01", "")
    }

    /// The copy as a save left it.
    ///
    /// @param size the size.
    /// @param modified seconds since 1970.
    /// @return the facts.
    fn copy(size: u64, modified: u64) -> CopyFacts {
        CopyFacts {
            size,
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(modified)),
        }
    }

    #[test]
    fn opening_needs_a_connection_a_windows_name_and_a_temp_folder() {
        let shop = Folder::from_remote_path("/var/www/shop");
        let mut without_temp = transfers(None);
        without_temp.open_remote(&shop, "config.php");
        let mut offline = transfers(Some(PathBuf::from(r"C:\penssh-test-nowhere")));
        offline.open_remote(&shop, "config.php");
        offline.open_remote(&shop, "aux.txt");
        assert!(without_temp.edits.rows().is_empty());
        assert!(offline.edits.rows().is_empty());
        assert_eq!(without_temp.banners[0].0, "Could not open config.php.");
        assert!(without_temp.banners[0].1.contains("LOCALAPPDATA"));
        assert_eq!(offline.banners[0].0, "Could not open config.php.");
        assert_eq!(
            offline.banners[0].1,
            "Not connected. Wait for the connection, then try again."
        );
        assert_eq!(offline.banners[1].0, "Could not open aux.txt.");
        assert!(offline.banners[1].1.contains("not allowed on Windows"));
        let mut filled = snapshot();
        offline.fill(&mut filled, false, Instant::now());
        assert_eq!(
            filled.error.as_ref().map(|banner| banner.title.as_str()),
            Some("Could not open aux.txt."),
            "the banners show"
        );
    }

    #[test]
    fn editing_rows_sit_between_transfers_in_the_order_picked() {
        let mut transfers = transfers(Some(PathBuf::from(r"C:\penssh-test-nowhere")));
        let request = |name: &str| RowRequest {
            direction: Direction::Download,
            sources: vec![format!("/srv/{name}")],
            destination: Folder::local("D:", Vec::new()),
            label: RowLabel::One {
                name: name.to_owned(),
                folder: false,
            },
        };
        transfers.queue.add(request("a.zip"));
        let id = transfers.queue.new_row_id();
        transfers.edits.add(
            id,
            &Folder::from_remote_path("/srv"),
            "notes.txt",
            PathBuf::from(r"C:\penssh-test-nowhere\0123456789abcdef"),
        );
        transfers.queue.add(request("b.zip"));
        let mut filled = snapshot();
        transfers.fill(&mut filled, true, Instant::now());
        let names: Vec<(&str, RowIcon)> = filled
            .queue
            .iter()
            .map(|row| (row.name.as_str(), row.icon))
            .collect();
        assert_eq!(
            names,
            vec![
                ("a.zip", RowIcon::Download),
                ("notes.txt", RowIcon::Edit),
                ("b.zip", RowIcon::Download)
            ]
        );
        assert_eq!(filled.busy.editing, vec!["notes.txt".to_owned()]);
        assert_eq!(filled.busy.transfers(), 2);
        let summary = filled.queue_summary.unwrap();
        assert!(
            summary.counts.contains("1 open for editing"),
            "{}",
            summary.counts
        );
    }

    #[test]
    fn a_download_opens_the_copy_or_fails_with_a_banner() {
        // A failed download deletes its copy's folder in a task.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _context = runtime.enter();
        let mut transfers = transfers(Some(PathBuf::from(r"C:\penssh-test-nowhere")));
        let shop = Folder::from_remote_path("/var/www/shop");
        for (id, name) in [(1, "config.php"), (2, "gone.php")] {
            transfers.edits.add(
                id,
                &shop,
                name,
                PathBuf::from(format!(r"C:\penssh-test-nowhere\{id}")),
            );
        }
        transfers.edits.start_downloads();
        let now = Instant::now();
        transfers.edit_finished(
            EditDone::Size {
                row: 1,
                size: 3_482,
            },
            now,
        );
        transfers.edit_finished(
            EditDone::Downloaded {
                row: 1,
                result: Downloaded::Done(
                    RemoteFacts {
                        size: 3_482,
                        modified: Some(1_000),
                    },
                    copy(3_482, 1_000),
                ),
            },
            now,
        );
        transfers.edit_finished(
            EditDone::Downloaded {
                row: 2,
                result: Downloaded::Failed("No such file or folder.".to_owned()),
            },
            now,
        );
        assert_eq!(transfers.edits.rows().len(), 1);
        assert!(transfers.edits.rows()[0].is_open());
        assert_eq!(
            transfers.logs,
            vec![
                (
                    LogLevel::Info,
                    "Opened /var/www/shop/config.php for editing".to_owned()
                ),
                (
                    LogLevel::Error,
                    "/var/www/shop/gone.php: No such file or folder.".to_owned()
                ),
            ]
        );
        assert_eq!(
            transfers.banners,
            vec![(
                "Could not open gone.php.".to_owned(),
                "No such file or folder.".to_owned()
            )]
        );
    }

    #[test]
    fn saves_are_uploaded_asked_or_reported() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut transfers = transfers(Some(PathBuf::from(r"C:\penssh-test-nowhere")));
            let shop = Folder::from_remote_path("/var/www/shop");
            transfers.edits.add(
                1,
                &shop,
                "config.php",
                PathBuf::from(r"C:\penssh-test-nowhere\1"),
            );
            transfers.edits.start_downloads();
            let remote = RemoteFacts {
                size: 3_482,
                modified: Some(1_000),
            };
            transfers.edits.opened(1, remote, copy(3_482, 1_000));
            let start = Instant::now();
            let saved = copy(3_500, 2_000);
            for after in [0, 1] {
                transfers.edit_finished(
                    EditDone::Looked {
                        looks: vec![(1, Some((saved, true)))],
                    },
                    start + Duration::from_secs(after),
                );
            }
            // Not connected: the save waits and nothing is checked.
            transfers.edits_pump();
            assert!(transfers.edit_jobs.is_empty());
            let mut filled = snapshot();
            transfers.fill(&mut filled, false, start);
            assert_eq!(filled.queue[0].status, "Paused");

            // A changed server file asks.
            assert_eq!(transfers.edits.start_checks().len(), 1);
            transfers.edit_finished(
                EditDone::Checked {
                    row: 1,
                    result: Checked::Changed {
                        server: None,
                        free_name: "config (1).php".to_owned(),
                    },
                },
                start,
            );
            transfers.fill(&mut filled, true, start);
            let question = filled.edit_changed.clone().unwrap();
            assert_eq!(question.server, None);
            assert_eq!(question.free_name, "config (1).php");
            transfers.answer_edit(question.serial, EditAnswer::DontUpload);
            assert_eq!(
                transfers.logs.last().map(|(_, line)| line.as_str()),
                Some("Did not upload a save of /var/www/shop/config.php")
            );
            transfers.fill(&mut filled, true, start);
            assert!(filled.edit_changed.is_none());

            // An upload that ends well, then one that fails.
            let upload = SaveUpload {
                row: 1,
                copy: PathBuf::from(r"C:\penssh-test-nowhere\1\config.php"),
                facts: saved,
                folder: "/var/www/shop".to_owned(),
                name: "config.php".to_owned(),
                original: true,
            };
            transfers.edit_finished(
                EditDone::Saved {
                    row: 1,
                    upload: upload.clone(),
                    result: Saved::Done(Some(RemoteFacts {
                        size: 3_500,
                        modified: Some(2_000),
                    })),
                },
                start,
            );
            assert_eq!(
                transfers.logs.last().map(|(_, line)| line.as_str()),
                Some("Uploaded /var/www/shop/config.php after a save")
            );
            transfers.fill(&mut filled, true, start);
            assert!(filled.queue[0].status.starts_with("Saved "));
            transfers.edit_finished(
                EditDone::Saved {
                    row: 1,
                    upload,
                    result: Saved::Failed("Permission denied.".to_owned()),
                },
                start,
            );
            transfers.fill(&mut filled, true, start);
            assert_eq!(filled.queue[0].status, "Not saved");
            assert_eq!(filled.queue[0].state, RowState::Editing);
            assert_eq!(
                filled.error.as_ref().map(|banner| banner.title.as_str()),
                Some("Could not upload config.php.")
            );
        });
    }

    #[test]
    fn stop_removes_the_row_and_deletes_the_copy() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let root = std::env::temp_dir()
                .join(format!("penssh-test-stop-{}", crate::profiles::new_id(&[])));
            let copy_folder = root.join("0123456789abcdef");
            std::fs::create_dir_all(&copy_folder).unwrap();
            std::fs::write(copy_folder.join("config.php"), b"<?php").unwrap();
            let mut transfers = transfers(Some(root.clone()));
            transfers.edits.add(
                5,
                &Folder::from_remote_path("/var/www/shop"),
                "config.php",
                copy_folder.clone(),
            );
            assert_eq!(transfers.edit_folders(), vec![copy_folder.clone()]);
            transfers.stop_editing(5);
            assert!(transfers.edits.rows().is_empty());
            assert_eq!(
                transfers.logs,
                vec![(
                    LogLevel::Info,
                    "Stopped editing /var/www/shop/config.php".to_owned()
                )]
            );
            let deadline = Instant::now() + Duration::from_secs(5);
            while copy_folder.exists() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(!copy_folder.exists(), "the copy is deleted");
            std::fs::remove_dir_all(&root).unwrap();
        });
    }
}
