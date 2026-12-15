//! Paste in a window's task (docs/spec.md, Milestone 13, "What a paste does" and "Local copy
//! and move"): a paste into the local pane is prepared off the async loop (the names planned,
//! a cut moved by renames on one drive); what is left becomes a copy or move row of the job
//! list, which runs `paste::local` in `spawn_blocking` with the job's counters and stop flag.

use std::path::PathBuf;
use std::sync::Arc;

use super::super::removing::parent_folder;
use super::{JobDone, PaneRefresh, STOPPED_UNEXPECTEDLY, TransferDone, Transfers};
use crate::archive::{JobError, JobProgress};
use crate::jobs::JobRequest;
use crate::paste::local::{self, Prepared};
use crate::paste::{ClashChoice, PasteDone, PasteEntry, PasteKind, what_text};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::RowId;

/// Why a paste job on the server fails until the server's copy and move are built.
pub(super) const NOT_ON_THE_SERVER_YET: &str = "Pasting on the server is not available yet.";

impl Transfers {
    /// A paste of local items into the local pane: prepared off the async loop, then
    /// [`JobDone::PasteReady`] logs the renames and adds the job row.
    ///
    /// @param paths the cut or copied paths.
    /// @param to the folder the pane shows.
    /// @param kind copy or move.
    /// @param clash Keep both or Skip for names that exist.
    pub(in crate::sftp) fn paste_local(
        &mut self,
        paths: Vec<PathBuf>,
        to: Folder,
        kind: PasteKind,
        clash: ClashChoice,
    ) {
        if paths.is_empty() {
            return;
        }
        let done = self.done.clone();
        tokio::spawn(async move {
            let target = to.clone();
            let prepared =
                tokio::task::spawn_blocking(move || local::prepare(&paths, &target, kind, clash))
                    .await
                    .unwrap_or_else(|_| Err(STOPPED_UNEXPECTEDLY.to_owned()));
            let _ = done.send(TransferDone::Job(JobDone::PasteReady {
                to,
                kind,
                prepared,
            }));
        });
    }

    /// A paste into the local pane was prepared: the Log names what was moved and skipped, a
    /// failed rename shows the error banner, the pane is listed again, and the rest becomes a
    /// job row.
    ///
    /// @param to the destination folder.
    /// @param kind copy or move.
    /// @param prepared what was done, or why nothing could be pasted.
    pub(super) fn paste_ready(
        &mut self,
        to: &Folder,
        kind: PasteKind,
        prepared: Result<Prepared, String>,
    ) {
        self.dirty = true;
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(reason) => {
                self.banners
                    .push((format!("Could not paste into {}.", to.text()), reason));
                return;
            }
        };
        if !prepared.skipped.is_empty() {
            self.logs.push((
                LogLevel::Info,
                format!(
                    "Skipped {}: already in {}",
                    prepared.skipped.join(", "),
                    to.text()
                ),
            ));
        }
        for (name, reason) in prepared.failed {
            self.banners
                .push((format!("Could not move {name}."), reason));
        }
        if !prepared.moved.is_empty() {
            self.logs.push((
                LogLevel::Info,
                format!("Moved {} to {}", what_text(&prepared.moved), to.text()),
            ));
            self.refreshes
                .push(refresh_after(Side::Local, kind, &prepared.moved, to));
        }
        if prepared.job.is_empty() {
            return;
        }
        let what = what_text(&prepared.job);
        self.logs.push((
            LogLevel::Info,
            format!("{} {what} to {}", kind.verb(), to.text()),
        ));
        let id = self.queue.new_row_id();
        self.job_list.add(
            id,
            Side::Local,
            JobRequest::Paste {
                kind,
                entries: prepared.job,
                to: to.clone(),
                what,
                named: false,
            },
        );
        self.jobs_pump();
    }
}

/// The panes to list again after a paste: the destination, and for a move the folders the
/// items came from. One item is selected by its new name.
///
/// @param side the pane.
/// @param kind copy or move.
/// @param entries the pasted items.
/// @param to the destination folder.
/// @return the refresh.
pub(super) fn refresh_after(
    side: Side,
    kind: PasteKind,
    entries: &[PasteEntry],
    to: &Folder,
) -> PaneRefresh {
    let mut folders = vec![to.clone()];
    if kind == PasteKind::Move {
        for parent in entries
            .iter()
            .filter_map(|entry| parent_folder(side, &entry.source))
        {
            if !folders.contains(&parent) {
                folders.push(parent);
            }
        }
    }
    let select = match entries {
        [one] => Some(one.name.clone()),
        _ => None,
    };
    PaneRefresh {
        side,
        folders,
        select,
    }
}

/// Runs a local paste job: the names are checked when it first starts, Checking walks the
/// items, then they are copied (and for a move, their sources go to the Recycle Bin).
///
/// @param row the row.
/// @param kind copy or move.
/// @param entries the items with their names.
/// @param to the destination folder.
/// @param named the names were checked by an earlier try (a Retry keeps them).
/// @param progress the try's counters and stop flag.
/// @param done where the names and Checking report.
/// @return how the job ended.
pub(super) async fn paste_locally(
    row: RowId,
    kind: PasteKind,
    entries: Vec<PasteEntry>,
    to: &Folder,
    named: bool,
    progress: Arc<JobProgress>,
    done: &tokio::sync::mpsc::UnboundedSender<TransferDone>,
) -> Result<PasteDone, JobError> {
    let destination = to.local_path();
    let mut entries = entries;
    if !named {
        let folder = destination.clone();
        let (settled, result) = tokio::task::spawn_blocking(move || {
            let result = local::settle(&mut entries, &folder);
            (entries, result)
        })
        .await
        .unwrap_or_else(|_| (Vec::new(), Err(STOPPED_UNEXPECTEDLY.to_owned())));
        if let Err(reason) = result {
            let _ = done.send(TransferDone::Job(JobDone::Checked {
                row,
                result: Err(reason.clone()),
            }));
            return Err(JobError::Failed(reason));
        }
        let _ = done.send(TransferDone::Job(JobDone::Named {
            row,
            entries: settled.clone(),
        }));
        entries = settled;
    }
    let walked = entries.clone();
    let Ok(checked) = tokio::task::spawn_blocking(move || local::check(&walked)).await else {
        return Err(JobError::Failed(STOPPED_UNEXPECTEDLY.to_owned()));
    };
    let _ = done.send(TransferDone::Job(JobDone::Checked {
        row,
        result: Ok((checked.files, checked.bytes, checked.skipped_lines())),
    }));
    if progress.stopped() {
        return Err(JobError::Stopped);
    }
    tokio::task::spawn_blocking(move || {
        local::copy(&checked, &entries, &destination, kind, &progress)
    })
    .await
    .unwrap_or_else(|_| Err(JobError::Failed(STOPPED_UNEXPECTEDLY.to_owned())))
}
