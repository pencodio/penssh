//! Compress and extract jobs in a window's task (docs/spec.md, Milestone 12, "Local jobs" and
//! "When a job ends"). The rows are kept by `archive::jobs::ArchiveJobs`, next to the transfer
//! queue and the opened files; this file starts the jobs it hands out (at most one local and one
//! remote at a time, outside the transfer slots), takes how they ended, and tells the window
//! which pane to list again.
//!
//! A local job runs in `spawn_blocking` with the counters and stop flag of
//! `archive::JobProgress`: Cancel and a closing window set the flag, and the job deletes its
//! part file. Jobs on the server come with the tools probe (step 4 of the milestone); until
//! then a remote row fails with [`REMOTE_NOT_YET`].

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use super::{TransferDone, Transfers};
use crate::archive::jobs::{JobRequest, JobStart};
use crate::archive::{self, CompressDone, ExtractDone, JobError, JobProgress, names};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::RowId;

/// Why a remote archive row fails while the server side is not built (milestone 12 step 4).
pub(in crate::sftp) const REMOTE_NOT_YET: &str =
    "Compress and extract on the server are not available in this version.";
/// Why a job ended when its blocking thread did not answer (a panic).
const STOPPED_UNEXPECTEDLY: &str = "The job stopped unexpectedly.";

/// What an archive job reports back to the window's task.
pub(in crate::sftp) enum ArchiveDone {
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
}

/// A pane to list again after a job ended, when it still shows one of the folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::sftp) struct PaneRefresh {
    pub side: Side,
    /// The pane is listed again when it shows one of these folders.
    pub folders: Vec<Folder>,
    /// The entry to select (a new archive); None keeps the selection by name.
    pub select: Option<String>,
}

impl PaneRefresh {
    /// The refresh after a job: a compress lists its folder with the new archive selected; an
    /// extract lists the destination folder or the folder that holds it.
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
            },
            JobRequest::Extract { into, .. } => {
                let mut folders = vec![into.clone()];
                if !into.parts.is_empty() {
                    let mut parent = into.clone();
                    parent.parts.pop();
                    folders.push(parent);
                }
                PaneRefresh {
                    side,
                    folders,
                    select: None,
                }
            }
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
        self.archives.add(
            id,
            side,
            JobRequest::Compress {
                folder,
                names,
                archive,
            },
        );
        self.dirty = true;
        self.archives_pump();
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
            self.archives.add(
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
        self.archives_pump();
    }

    /// Takes the panes to list again after jobs ended.
    ///
    /// @return the refreshes in the order the jobs ended.
    pub(in crate::sftp) fn take_refreshes(&mut self) -> Vec<PaneRefresh> {
        std::mem::take(&mut self.refreshes)
    }

    /// Cancel on an archive row: its job is told to stop (it deletes its part file) and the
    /// row goes.
    ///
    /// @param row the row.
    /// @return false when the row is not an archive row.
    pub(super) fn cancel_archive(&mut self, row: RowId) -> bool {
        if !self.archives.has(row) {
            return false;
        }
        // The job's task ends by itself once it sees the stop flag; a closing window waits for
        // the ones that still run.
        if self.archives.cancel(row).is_some()
            && let Some(task) = self.archive_tasks.remove(&row)
        {
            self.stopping.push(task);
        }
        self.dirty = true;
        self.archives_pump();
        true
    }

    /// Starts the waiting archive jobs whose side is free.
    pub(super) fn archives_pump(&mut self) {
        for start in self.archives.start(Instant::now()) {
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
        } = start;
        let refresh = PaneRefresh::after(side, &request);
        let done = self.done.clone();
        if side == Side::Remote {
            let failed = JobError::Failed(REMOTE_NOT_YET.to_owned());
            let report = match request {
                JobRequest::Compress { .. } => ArchiveDone::Compressed {
                    row,
                    refresh,
                    result: Err(failed),
                },
                JobRequest::Extract { .. } => ArchiveDone::Extracted {
                    row,
                    refresh,
                    result: Err(failed),
                },
            };
            let _ = done.send(TransferDone::Archive(report));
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
                    ArchiveDone::Compressed {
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
                    ArchiveDone::Extracted {
                        row,
                        refresh,
                        result,
                    }
                }
            };
            let _ = done.send(TransferDone::Archive(report));
        });
        self.archive_tasks.insert(row, task);
    }

    /// Handles a report of an archive job.
    ///
    /// @param report the report.
    /// @param now the time.
    pub(super) fn archive_finished(&mut self, report: ArchiveDone, now: Instant) {
        match report {
            ArchiveDone::Checked { row, result } => self.archives.checked(row, result, now),
            ArchiveDone::Compressed {
                row,
                refresh,
                result,
            } => {
                self.archive_tasks.remove(&row);
                match result {
                    Ok(done) => {
                        self.archives.compressed(row, &done, now);
                        self.refreshes.push(refresh);
                    }
                    Err(JobError::Stopped) => self.archives.stopped(row),
                    Err(JobError::Failed(reason)) => self.archives.failed(row, &reason, now),
                }
            }
            ArchiveDone::Extracted {
                row,
                refresh,
                result,
            } => {
                self.archive_tasks.remove(&row);
                match result {
                    Ok(done) => {
                        self.archives.extracted(row, &done, now);
                        self.refreshes.push(refresh);
                    }
                    // Files extracted before a stop stay: the pane shows them.
                    Err(JobError::Stopped) => {
                        self.archives.stopped(row);
                        self.refreshes.push(refresh);
                    }
                    Err(JobError::Failed(reason)) => {
                        self.archives.failed(row, &reason, now);
                        self.refreshes.push(refresh);
                    }
                }
            }
        }
        self.archives_pump();
    }

    /// The window closes: running archive jobs are told to stop.
    ///
    /// @return their tasks, which end once the jobs stopped and deleted their part files.
    pub(super) fn close_archives(&mut self) -> Vec<tokio::task::JoinHandle<()>> {
        self.archives.stop_all();
        self.archive_tasks.drain().map(|(_, task)| task).collect()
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
            let _ = done.send(TransferDone::Archive(ArchiveDone::Checked {
                row,
                result: Err(reason.clone()),
            }));
            return Err(JobError::Failed(reason));
        }
    };
    let _ = done.send(TransferDone::Archive(ArchiveDone::Checked {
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
        many => format!("{} items", many.len()),
    }
}

#[cfg(test)]
mod tests;
