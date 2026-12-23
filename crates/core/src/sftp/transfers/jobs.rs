//! Compress, extract, paste and delete jobs in a window's task (docs/spec.md, Milestone 12,
//! "Local jobs" and "When a job ends"; Milestone 13, `pasting.rs`; Milestone 16,
//! `deleting.rs`). The rows are kept by `jobs::JobList`,
//! next to the transfer
//! queue and the opened files; this file starts the jobs it hands out (at most one local and one
//! remote at a time, outside the transfer slots), takes how they ended, and tells the window
//! which pane to list again.
//!
//! A local job runs in `spawn_blocking` with the counters and stop flag of
//! `archive::JobProgress`: Cancel and a closing window set the flag, and the job deletes its
//! part file. A job on the server (`archive::remote`) runs the server's tools on the window's
//! connection: the same flag kills the tool. After each connection the server's tools are
//! probed (`ArchiveTools` in the snapshot; `cp` and `mv` too, for a paste on the server); a lost
//! connection fails the remote rows that run, and remote rows wait while the window is not
//! connected.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use russh::client::Handle;

use super::{TransferDone, Transfers, lock};
use crate::archive::remote::{self, Server};
use crate::archive::{self, ArchiveTools, CompressDone, ExtractDone, JobError, JobProgress, names};
use crate::delete::DeleteDone;
use crate::jobs::progress::EarlierTry;
use crate::jobs::{JobRequest, JobStart};
use crate::paste::{self, PasteDone, PasteEntry, PasteKind};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::ssh::connect::Client;
use crate::transfer::Direction;
use crate::transfer::queue::RowId;

mod deleting;
mod pasting;

pub(in crate::sftp) use deleting::refused_line;

/// Why a job ended when its blocking thread did not answer (a panic).
const STOPPED_UNEXPECTEDLY: &str = "The job stopped unexpectedly.";

/// What a compress, extract or paste job reports back to the window's task.
pub(in crate::sftp) enum JobDone {
    /// A compress's Checking ended: (files, bytes, the walk's Log lines), or the reason.
    Checked {
        row: RowId,
        result: Result<(u64, u64, Vec<String>), String>,
    },
    /// A compress ended.
    Compressed {
        row: RowId,
        refresh: PaneRefresh,
        result: Result<CompressDone, JobError>,
    },
    /// An extract ended.
    Extracted {
        row: RowId,
        refresh: PaneRefresh,
        result: Result<ExtractDone, JobError>,
    },
    /// A tool's messages for the Log as warnings (tar's "Removing leading" notices, and its
    /// "file changed as we read it" of a compress that ended well).
    Messages { lines: Vec<String> },
    /// A paste in one pane was prepared: its renames were done and its job planned.
    PasteReady {
        side: Side,
        to: Folder,
        kind: PasteKind,
        prepared: Result<paste::Prepared, String>,
    },
    /// A paste job checked its names when it first started.
    Named {
        row: RowId,
        entries: Vec<PasteEntry>,
    },
    /// A paste job ended.
    Pasted {
        row: RowId,
        refresh: PaneRefresh,
        result: Result<PasteDone, JobError>,
    },
    /// The real paths of a remote Delete were checked: its row is made, or it is refused.
    DeleteReady(deleting::DeleteReady),
    /// A delete on the server ended.
    Deleted {
        row: RowId,
        refresh: PaneRefresh,
        result: Result<DeleteDone, JobError>,
    },
    /// The tools probe of a connection answered.
    Tools {
        /// The connection it ran on; an older one's answer is ignored.
        generation: u64,
        tools: ArchiveTools,
    },
}

/// A pane to list again after a job ended, when it still shows one of the folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::sftp) struct PaneRefresh {
    pub side: Side,
    /// The pane is listed again when it shows one of these folders.
    pub folders: Vec<Folder>,
    /// The entry to select (a new archive); None keeps the selection by name.
    pub select: Option<String>,
    /// A queue row ended (Milestone 15): the pane is listed quietly, at its pace, when it shows
    /// one of the folders or a folder inside one.
    pub quiet: bool,
    /// Folders that are gone (a delete's items): a pane that shows one of them, or a folder
    /// inside one, opens the first of `folders` instead.
    pub gone: Vec<Folder>,
}

impl PaneRefresh {
    /// The refresh after a job: a compress lists its folder with the new archive selected; an
    /// extract lists the destination folder or a folder that holds it, at any depth: the job
    /// makes every missing folder on the way (several archives go into `<into>/<stem>`, and
    /// `<into>` may be new too).
    ///
    /// @param side the pane.
    /// @param request what the job did.
    /// @return the refresh.
    fn after(side: Side, request: &JobRequest) -> PaneRefresh {
        match request {
            JobRequest::Compress {
                folder, archive, ..
            } => PaneRefresh {
                side,
                folders: vec![folder.clone()],
                select: Some(archive.clone()),
                quiet: false,
                gone: Vec::new(),
            },
            JobRequest::Extract { into, .. } => {
                let mut folders = vec![into.clone()];
                let mut holder = into.clone();
                while holder.parts.pop().is_some() {
                    folders.push(holder.clone());
                }
                PaneRefresh {
                    side,
                    folders,
                    select: None,
                    quiet: false,
                    gone: Vec::new(),
                }
            }
            JobRequest::Paste {
                kind, entries, to, ..
            } => pasting::refresh_after(side, *kind, entries, to),
            JobRequest::Delete { folder, names, .. } => deleting::refresh_after(folder, names),
        }
    }
}

impl Transfers {
    /// Compress: adds a row that packs the selected names of a folder into a new archive in
    /// that folder.
    ///
    /// @param side the pane.
    /// @param folder the pane's folder.
    /// @param names the selected names.
    /// @param archive the new archive's name.
    /// @param what the Log text of the selection ("Holiday/", "3 files", "4 items").
    pub(in crate::sftp) fn compress(
        &mut self,
        side: Side,
        folder: Folder,
        names: Vec<String>,
        archive: String,
        what: &str,
    ) {
        if names.is_empty() {
            return;
        }
        self.logs.push((
            LogLevel::Info,
            format!("Compress {what} in {} to {archive}", folder.text()),
        ));
        let id = self.queue.new_row_id();
        self.job_list.add(
            id,
            side,
            JobRequest::Compress {
                folder,
                names,
                archive,
            },
        );
        self.dirty = true;
        self.jobs_pump();
    }

    /// Extract here or Extract to…: adds one row per archive.
    ///
    /// @param side the pane.
    /// @param folder the folder of the archives.
    /// @param archives the selected archives with their sizes from the listing.
    /// @param into None for the pane's folder; Some folder for one archive, or the folder that
    ///   gets a `<stem>` folder per archive for several.
    pub(in crate::sftp) fn extract(
        &mut self,
        side: Side,
        folder: &Folder,
        archives: Vec<(String, Option<u64>)>,
        into: Option<&Folder>,
    ) {
        let several = archives.len() > 1;
        for (archive, size) in archives {
            let destination = extract_destination(folder, &archive, into, several);
            self.logs.push((
                LogLevel::Info,
                format!("Extract {archive} to {}", destination.text()),
            ));
            let id = self.queue.new_row_id();
            self.job_list.add(
                id,
                side,
                JobRequest::Extract {
                    folder: folder.clone(),
                    archive,
                    into: destination,
                    size,
                },
            );
        }
        self.dirty = true;
        self.jobs_pump();
    }

    /// The window connected: the server's tools are probed (Unknown until the answer) and
    /// remote rows that wait may start.
    ///
    /// @param connection the destination's SSH session.
    /// @param generation the connection's number, so an older probe's answer is ignored.
    pub(super) fn jobs_connected(&mut self, connection: Arc<Handle<Client>>, generation: u64) {
        self.archive_tools = ArchiveTools::Unknown;
        self.job_list.set_server_online(true);
        let done = self.done.clone();
        tokio::spawn(async move {
            let tools = remote::probe(&connection).await;
            let _ = done.send(TransferDone::Job(JobDone::Tools { generation, tools }));
        });
        self.jobs_pump();
    }

    /// The connection dropped: remote rows that run fail and remember what they may have left
    /// on the server; their tasks stop. Local rows go on.
    pub(super) fn jobs_disconnected(&mut self) {
        self.archive_tools = ArchiveTools::Unknown;
        for row in self.job_list.connection_lost(Instant::now()) {
            if let Some(task) = self.archive_tasks.remove(&row) {
                task.abort();
            }
        }
    }

    /// Takes the panes to list again after jobs ended, and after queue rows ended: an upload's
    /// remote pane, a download's local pane.
    ///
    /// @return the refreshes in the order the jobs ended, then the rows'.
    pub(in crate::sftp) fn take_refreshes(&mut self) -> Vec<PaneRefresh> {
        for ended in self.queue.take_ended_rows() {
            self.refreshes.push(PaneRefresh {
                side: match ended.direction {
                    Direction::Upload => Side::Remote,
                    Direction::Download => Side::Local,
                },
                folders: vec![ended.destination],
                select: None,
                quiet: true,
                gone: Vec::new(),
            });
        }
        std::mem::take(&mut self.refreshes)
    }

    /// Cancel on an archive row: its job is told to stop (it deletes its part file) and the
    /// row goes.
    ///
    /// @param row the row.
    /// @return false when the row is not an archive row.
    pub(super) fn cancel_archive(&mut self, row: RowId) -> bool {
        if !self.job_list.has(row) {
            return false;
        }
        // The job's task ends by itself once it sees the stop flag; a closing window waits for
        // the ones that still run.
        if self.job_list.cancel(row).is_some()
            && let Some(task) = self.archive_tasks.remove(&row)
        {
            self.stopping.push(task);
        }
        self.dirty = true;
        self.jobs_pump();
        true
    }

    /// Starts the waiting archive jobs whose side is free.
    pub(super) fn jobs_pump(&mut self) {
        for start in self.job_list.start(Instant::now()) {
            self.start_archive(start);
        }
    }

    /// Starts one archive job.
    ///
    /// @param start the job.
    fn start_archive(&mut self, start: JobStart) {
        let JobStart {
            row,
            side,
            request,
            progress,
            cleanup,
        } = start;
        let refresh = PaneRefresh::after(side, &request);
        let done = self.done.clone();
        if side == Side::Remote {
            let server = self.server();
            let task = tokio::spawn(async move {
                let report = match server {
                    Some(server) => {
                        run_remotely(row, &server, request, refresh, progress, cleanup, &done).await
                    }
                    None => not_connected(row, request, refresh),
                };
                let _ = done.send(TransferDone::Job(report));
            });
            self.archive_tasks.insert(row, task);
            return;
        }
        let task = tokio::spawn(async move {
            let report = match request {
                JobRequest::Compress {
                    folder,
                    names,
                    archive,
                } => {
                    let result =
                        compress_locally(row, folder.local_path(), names, archive, progress, &done)
                            .await;
                    JobDone::Compressed {
                        row,
                        refresh,
                        result,
                    }
                }
                JobRequest::Extract {
                    folder,
                    archive,
                    into,
                    ..
                } => {
                    let source = PathBuf::from(folder.path_of(&archive));
                    let destination = into.local_path();
                    let result = tokio::task::spawn_blocking(move || {
                        archive::extract(&source, &destination, &progress)
                    })
                    .await
                    .unwrap_or_else(|_| Err(JobError::Failed(STOPPED_UNEXPECTEDLY.to_owned())));
                    JobDone::Extracted {
                        row,
                        refresh,
                        result,
                    }
                }
                JobRequest::Paste {
                    kind,
                    entries,
                    to,
                    named,
                    ..
                } => {
                    let result =
                        pasting::paste_locally(row, kind, entries, &to, named, progress, &done)
                            .await;
                    JobDone::Pasted {
                        row,
                        refresh,
                        result,
                    }
                }
                // A delete is only ever on the server.
                request @ JobRequest::Delete { .. } => not_connected(row, request, refresh),
            };
            let _ = done.send(TransferDone::Job(report));
        });
        self.archive_tasks.insert(row, task);
    }

    /// Handles a report of an archive job.
    ///
    /// @param report the report.
    /// @param now the time.
    pub(super) fn job_finished(&mut self, report: JobDone, now: Instant) {
        match report {
            JobDone::Checked { row, result } => self.job_list.checked(row, result, now),
            JobDone::Messages { lines } => {
                self.logs
                    .extend(lines.into_iter().map(|line| (LogLevel::Warning, line)));
            }
            JobDone::PasteReady {
                side,
                to,
                kind,
                prepared,
            } => self.paste_ready(side, &to, kind, prepared),
            JobDone::Named { row, entries } => self.job_list.named(row, entries),
            JobDone::DeleteReady(ready) => self.delete_ready(ready),
            JobDone::Deleted {
                row,
                refresh,
                result,
            } => self.job_deleted(row, refresh, result, now),
            JobDone::Pasted {
                row,
                refresh,
                result,
            } => {
                self.archive_tasks.remove(&row);
                match result {
                    Ok(done) => self.job_list.pasted(row, &done, now),
                    // Files copied before a stop stay: the pane shows them.
                    Err(JobError::Stopped) => self.job_list.stopped(row),
                    Err(JobError::Failed(reason)) => self.job_list.failed(row, &reason, now),
                }
                self.refreshes.push(refresh);
            }
            JobDone::Tools { generation, tools } => {
                if lock(&self.pool).generation == generation {
                    self.archive_tools = tools;
                    if let Some(line) = remote::tools_line(tools) {
                        self.logs.push((LogLevel::Info, line));
                    }
                    if let Some(line) = remote::copy_tools_line(tools) {
                        self.logs.push((LogLevel::Info, line));
                    }
                    if let Some(line) = remote::delete_tools_line(tools) {
                        self.logs.push((LogLevel::Info, line));
                    }
                }
            }
            JobDone::Compressed {
                row,
                refresh,
                result,
            } => {
                self.archive_tasks.remove(&row);
                match result {
                    Ok(done) => {
                        self.job_list.compressed(row, &done, now);
                        self.refreshes.push(refresh);
                    }
                    Err(JobError::Stopped) => self.job_list.stopped(row),
                    Err(JobError::Failed(reason)) => self.job_list.failed(row, &reason, now),
                }
            }
            JobDone::Extracted {
                row,
                refresh,
                result,
            } => {
                self.archive_tasks.remove(&row);
                match result {
                    Ok(done) => {
                        self.job_list.extracted(row, &done, now);
                        self.refreshes.push(refresh);
                    }
                    // Files extracted before a stop stay: the pane shows them.
                    Err(JobError::Stopped) => {
                        self.job_list.stopped(row);
                        self.refreshes.push(refresh);
                    }
                    Err(JobError::Failed(reason)) => {
                        self.job_list.failed(row, &reason, now);
                        self.refreshes.push(refresh);
                    }
                }
            }
        }
        self.jobs_pump();
    }

    /// The window closes: running archive jobs are told to stop.
    ///
    /// @return their tasks, which end once the jobs stopped and deleted their part files.
    pub(super) fn close_jobs(&mut self) -> Vec<tokio::task::JoinHandle<()>> {
        self.job_list.stop_all();
        self.archive_tasks.drain().map(|(_, task)| task).collect()
    }
}

/// Runs a job on the server: deletes what an earlier try left, then the compress (Checking
/// walks the selection over SFTP first) or the extract.
///
/// @param row the row.
/// @param server the window's connection.
/// @param request what to do.
/// @param refresh the pane to list again when it ends.
/// @param progress the try's counters and stop flag.
/// @param cleanup what an earlier try left: a cut file, and for a paste also a script that may
///   still run and the half copies of failed items.
/// @param done where Checking and the tool's messages report.
/// @return the report of how the job ended.
async fn run_remotely(
    row: RowId,
    server: &Server,
    request: JobRequest,
    refresh: PaneRefresh,
    progress: Arc<JobProgress>,
    cleanup: EarlierTry,
    done: &tokio::sync::mpsc::UnboundedSender<TransferDone>,
) -> JobDone {
    if matches!(request, JobRequest::Paste { .. }) {
        if let Err(reason) = pasting::clear_earlier(server, cleanup, &progress).await {
            return JobDone::Pasted {
                row,
                refresh,
                result: Err(JobError::Failed(reason)),
            };
        }
    } else if let Some(path) = &cleanup.cut {
        remote::remove_leftover(&server.sftp, path).await;
    }
    match request {
        JobRequest::Compress {
            folder,
            names,
            archive,
        } => {
            let folder = folder.text();
            let plan = remote::check_compress(&server.sftp, &folder, &names).await;
            let _ = done.send(TransferDone::Job(JobDone::Checked {
                row,
                result: Ok((plan.files, plan.bytes, Vec::new())),
            }));
            let result = if progress.stopped() {
                Err(JobError::Stopped)
            } else {
                let (result, messages) =
                    remote::compress(server, &folder, &names, &archive, &plan, &progress).await;
                send_messages(done, messages);
                result
            };
            JobDone::Compressed {
                row,
                refresh,
                result,
            }
        }
        JobRequest::Extract {
            folder,
            archive,
            into,
            ..
        } => {
            let (result, messages) =
                remote::extract(server, &folder.path_of(&archive), &into.text(), &progress).await;
            send_messages(done, messages);
            JobDone::Extracted {
                row,
                refresh,
                result,
            }
        }
        JobRequest::Paste {
            kind,
            entries,
            to,
            named,
            ..
        } => {
            let result = match pasting::name_remotely(row, server, entries, &to, named, done).await
            {
                Ok(entries) => {
                    pasting::paste_remotely(row, server, kind, &entries, &to, &progress, done).await
                }
                Err(error) => Err(error),
            };
            JobDone::Pasted {
                row,
                refresh,
                result,
            }
        }
        JobRequest::Delete { folder, names, .. } => JobDone::Deleted {
            row,
            refresh,
            result: deleting::delete_remotely(server, &folder, &names, &progress, done).await,
        },
    }
}

/// Hands a tool's messages to the window's task for the Log.
///
/// @param done where they go.
/// @param messages the lines; nothing is sent without any.
fn send_messages(done: &tokio::sync::mpsc::UnboundedSender<TransferDone>, messages: Vec<String>) {
    if !messages.is_empty() {
        let _ = done.send(TransferDone::Job(JobDone::Messages { lines: messages }));
    }
}

/// The report of a remote job that found no connection (it waits for one, so this is rare).
///
/// @param row the row.
/// @param request what it was to do.
/// @param refresh the pane to list again.
/// @return a failed report.
fn not_connected(row: RowId, request: JobRequest, refresh: PaneRefresh) -> JobDone {
    let failed = JobError::Failed(remote::CONNECTION_LOST.to_owned());
    match request {
        JobRequest::Compress { .. } => JobDone::Compressed {
            row,
            refresh,
            result: Err(failed),
        },
        JobRequest::Extract { .. } => JobDone::Extracted {
            row,
            refresh,
            result: Err(failed),
        },
        JobRequest::Paste { .. } => JobDone::Pasted {
            row,
            refresh,
            result: Err(failed),
        },
        JobRequest::Delete { .. } => JobDone::Deleted {
            row,
            refresh,
            result: Err(failed),
        },
    }
}

/// Runs a local compress: Checking walks the selection, then the archive is written.
///
/// @param row the row.
/// @param folder the pane's folder.
/// @param names the selected names.
/// @param archive the new archive's name.
/// @param progress the try's counters and stop flag.
/// @param done where Checking reports.
/// @return how the compress ended.
async fn compress_locally(
    row: RowId,
    folder: PathBuf,
    names: Vec<String>,
    archive: String,
    progress: Arc<JobProgress>,
    done: &tokio::sync::mpsc::UnboundedSender<TransferDone>,
) -> Result<CompressDone, JobError> {
    let walked_folder = folder.clone();
    let checked =
        tokio::task::spawn_blocking(move || archive::check_compress(&walked_folder, &names))
            .await
            .unwrap_or_else(|_| Err(STOPPED_UNEXPECTEDLY.to_owned()));
    let plan = match checked {
        Ok(plan) => plan,
        Err(reason) => {
            let _ = done.send(TransferDone::Job(JobDone::Checked {
                row,
                result: Err(reason.clone()),
            }));
            return Err(JobError::Failed(reason));
        }
    };
    let _ = done.send(TransferDone::Job(JobDone::Checked {
        row,
        result: Ok((plan.files, plan.bytes, plan.skipped.clone())),
    }));
    if progress.stopped() {
        return Err(JobError::Stopped);
    }
    tokio::task::spawn_blocking(move || archive::compress(&plan, &folder, &archive, &progress))
        .await
        .unwrap_or_else(|_| Err(JobError::Failed(STOPPED_UNEXPECTEDLY.to_owned())))
}

/// The folder an archive is extracted into.
///
/// @param folder the folder of the archive.
/// @param archive the archive's name.
/// @param into the folder of Extract to…, or None for Extract here.
/// @param several several archives are extracted: each goes into `<into>/<stem>`.
/// @return the destination folder.
pub(in crate::sftp) fn extract_destination(
    folder: &Folder,
    archive: &str,
    into: Option<&Folder>,
    several: bool,
) -> Folder {
    match into {
        None => folder.clone(),
        Some(into) if several => {
            let mut destination = into.clone();
            destination.parts.push(names::stem(archive).to_owned());
            destination
        }
        Some(into) => into.clone(),
    }
}

/// The Log text of a selection: "index.php", "Holiday/", "3 files", "4 items".
///
/// @param entries the selected names, each with whether it is a folder.
/// @return the text.
pub(in crate::sftp) fn selection_text(entries: &[(String, bool)]) -> String {
    match entries {
        [(name, true)] => format!("{name}/"),
        [(name, false)] => name.clone(),
        many if many.iter().all(|(_, folder)| !folder) => {
            crate::transfer::queue::files_text(many.len())
        }
        many => crate::paste::items_text(many.len()),
    }
}

#[cfg(test)]
mod tests;
