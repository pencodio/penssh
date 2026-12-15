//! Paste in a window's task (docs/spec.md, Milestone 13, "What a paste does", "Local copy and
//! move" and "Server copy and move"): a paste in one pane is prepared off the async loop (the
//! names planned, a cut moved by renames: on one drive of this PC, or over SFTP on the server);
//! what is left becomes a copy or move row of the job list. A local row runs `paste::local` in
//! `spawn_blocking`; a row on the server runs the server's `cp` or `mv` (`paste::remote`). Both
//! use the job's counters and stop flag.

use std::path::PathBuf;
use std::sync::Arc;

use super::super::lock;
use super::super::removing::parent_folder;
use super::{JobDone, PaneRefresh, STOPPED_UNEXPECTEDLY, TransferDone, Transfers};
use crate::archive::remote::Server;
use crate::archive::{JobError, JobProgress};
use crate::jobs::JobRequest;
use crate::jobs::progress::EarlierTry;
use crate::paste::{
    ClashChoice, PasteDone, PasteEntry, PasteKind, Prepared, local, remote, what_text,
};
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::RowId;

/// Why a paste on the server cannot start without a connection.
const NOT_CONNECTED: &str = "Not connected.";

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
                side: Side::Local,
                to,
                kind,
                prepared,
            }));
        });
    }

    /// A paste of server items into the remote pane of the same server: prepared on the
    /// window's first session (the names planned, a cut moved by SFTP renames), then
    /// [`JobDone::PasteReady`] logs the renames and adds the job row. Refused with the error
    /// banner when the server cannot do it (the window's Paste is off then).
    ///
    /// @param folder the folder the items were cut or copied in.
    /// @param names their names.
    /// @param to the folder the pane shows.
    /// @param kind copy or move.
    /// @param clash Keep both or Skip for names that exist.
    pub(in crate::sftp) fn paste_remote(
        &mut self,
        folder: Folder,
        names: Vec<String>,
        to: Folder,
        kind: PasteKind,
        clash: ClashChoice,
    ) {
        if names.is_empty() {
            return;
        }
        let session = lock(&self.pool).main.clone();
        let refusal = match &session {
            None => Some(NOT_CONNECTED),
            Some(_) => self.archive_tools.paste_off_reason(kind == PasteKind::Move),
        };
        let (Some(sftp), None) = (session, refusal) else {
            self.dirty = true;
            self.banners.push((
                format!("Could not paste into {}.", to.text()),
                refusal.unwrap_or(NOT_CONNECTED).to_owned(),
            ));
            return;
        };
        let mv = self.archive_tools.has_mv();
        let done = self.done.clone();
        tokio::spawn(async move {
            let prepared = remote::prepare(&sftp, &folder, &names, &to, kind, clash, mv).await;
            let _ = done.send(TransferDone::Job(JobDone::PasteReady {
                side: Side::Remote,
                to,
                kind,
                prepared,
            }));
        });
    }

    /// A paste in one pane was prepared: the Log names what was moved and skipped, an item
    /// that could not be moved or read shows the error banner, the pane is listed again, and
    /// the rest becomes a job row.
    ///
    /// @param side the pane.
    /// @param to the destination folder.
    /// @param kind copy or move.
    /// @param prepared what was done, or why nothing could be pasted.
    pub(super) fn paste_ready(
        &mut self,
        side: Side,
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
        let verb = kind.verb().to_lowercase();
        for (name, reason) in prepared.failed {
            self.banners
                .push((format!("Could not {verb} {name}."), reason));
        }
        if !prepared.moved.is_empty() {
            self.logs.push((
                LogLevel::Info,
                format!("Moved {} to {}", what_text(&prepared.moved), to.text()),
            ));
            self.refreshes
                .push(refresh_after(side, kind, &prepared.moved, to));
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
            side,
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
        quiet: false,
        gone: Vec::new(),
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

/// The names of a paste job on the server, checked when it first starts: an item whose name was
/// taken since the paste gets the next free name.
///
/// @param row the row.
/// @param server the window's connection.
/// @param entries the items with their planned names.
/// @param to the destination folder.
/// @param named the names were checked by an earlier try (a Retry keeps them).
/// @param done where the names report.
/// @return the items with their names, or why the folder could not be read.
pub(super) async fn name_remotely(
    row: RowId,
    server: &Server,
    entries: Vec<PasteEntry>,
    to: &Folder,
    named: bool,
    done: &tokio::sync::mpsc::UnboundedSender<TransferDone>,
) -> Result<Vec<PasteEntry>, JobError> {
    let mut entries = entries;
    if named {
        return Ok(entries);
    }
    if let Err(reason) = remote::settle(&server.sftp, &mut entries, &to.text()).await {
        let _ = done.send(TransferDone::Job(JobDone::Checked {
            row,
            result: Err(reason.clone()),
        }));
        return Err(JobError::Failed(reason));
    }
    let _ = done.send(TransferDone::Job(JobDone::Named {
        row,
        entries: entries.clone(),
    }));
    Ok(entries)
}

/// Clears what an earlier try of a paste on the server left, before a Retry: first stops its
/// script if the connection broke while it ran (the server keeps it running) and waits until it
/// ended, then deletes the item a copy was writing and the half copies of the items that
/// failed, with the delete engine and its safety rules (errors are ignored). A move's target is
/// never deleted (it is never noted).
///
/// @param server the window's connection.
/// @param earlier what the earlier try left.
/// @param progress this try: it keeps `earlier` for the next Retry when the script's end
///   cannot be confirmed.
/// @return the row's reason when the earlier script may still run.
pub(super) async fn clear_earlier(
    server: &Server,
    earlier: EarlierTry,
    progress: &JobProgress,
) -> Result<(), String> {
    if let Some(script) = &earlier.process
        && let Err(reason) = remote::stop_earlier(&server.handle, script).await
    {
        progress.keep_earlier(earlier);
        return Err(reason);
    }
    let paths: Vec<String> = earlier
        .cut
        .iter()
        .chain(&earlier.half_copies)
        .cloned()
        .collect();
    if !paths.is_empty() {
        // Its own counters: the half copies do not count as the paste's progress.
        let clearing = JobProgress::default();
        let _ = crate::delete::remote::delete_paths(server, &paths, &clearing).await;
    }
    Ok(())
}

/// Runs a paste job on the server after its names were checked: Checking walks the items over
/// SFTP for the Size column, then the server's `cp` or `mv` runs.
///
/// @param row the row.
/// @param server the window's connection.
/// @param kind copy or move.
/// @param entries the items with their names (a Retry: only those that did not arrive).
/// @param to the destination folder.
/// @param progress the try's counters and stop flag.
/// @param done where Checking reports.
/// @return how the job ended.
pub(super) async fn paste_remotely(
    row: RowId,
    server: &Server,
    kind: PasteKind,
    entries: &[PasteEntry],
    to: &Folder,
    progress: &JobProgress,
    done: &tokio::sync::mpsc::UnboundedSender<TransferDone>,
) -> Result<PasteDone, JobError> {
    let sizes = remote::check(&server.sftp, entries).await;
    let items = u64::try_from(entries.len()).unwrap_or(u64::MAX);
    let _ = done.send(TransferDone::Job(JobDone::Checked {
        row,
        result: Ok((items, sizes.iter().sum(), Vec::new())),
    }));
    if progress.stopped() {
        return Err(JobError::Stopped);
    }
    remote::paste(server, entries, &to.text(), kind, &sizes, progress).await
}
