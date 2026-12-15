//! Changing permissions in the SFTP task: starting a change, and ending it when it is done or the
//! connection is lost.

use super::listing::Cover;
use super::{
    ChmodItem, ChmodOutcome, ChmodProgress, ChmodRequest, Core, Done, Folder, ListKind, LogLevel,
    ModeChange, RunningChmod, Scope, permissions,
};

impl Core {
    /// Starts a permissions change of remote entries (screens 2.12, 2.12b). The kinds and bits
    /// of the entries come from the listing the pane shows; the change itself runs on the
    /// first session. Nothing starts while another change runs.
    ///
    /// @param folder the folder of the entries.
    /// @param names the selected entries.
    /// @param change the masks.
    /// @param recursive the scope inside the selected folders, or None.
    pub(super) fn change_permissions(
        &mut self,
        folder: Folder,
        names: Vec<String>,
        change: ModeChange,
        recursive: Option<Scope>,
    ) {
        if self.chmod.is_some() || names.is_empty() {
            return;
        }
        let Some(sftp) = self.sftp() else {
            return;
        };
        let listing = self
            .snapshot
            .remote
            .listing
            .as_ref()
            .filter(|listing| listing.folder == folder);
        let items: Vec<ChmodItem> = names
            .iter()
            .map(|name| {
                let entry = listing
                    .and_then(|listing| listing.entries.iter().find(|entry| entry.name == *name));
                ChmodItem {
                    name: name.clone(),
                    kind: entry.map(|entry| entry.kind),
                    mode: entry.and_then(|entry| entry.permissions),
                }
            })
            .collect();
        let one_name = match (names.as_slice(), recursive) {
            ([one], None) => Some(one.clone()),
            _ => None,
        };
        self.chmod_serial += 1;
        let serial = self.chmod_serial;
        let request = ChmodRequest {
            folder: folder.text(),
            items,
            change,
            recursive,
        };
        let done = self.done.clone();
        let job = tokio::spawn(async move {
            let progress_done = done.clone();
            let outcome = permissions::change(sftp, request, move |progress| {
                let _ = progress_done.send(Done::PermissionsProgress { serial, progress });
            })
            .await;
            let _ = done.send(Done::PermissionsEnded { serial, outcome });
        });
        self.chmod = Some(RunningChmod {
            serial,
            job,
            folder: folder.text(),
            one_name,
        });
        self.snapshot.permissions = Some(ChmodProgress {
            done: 0,
            total: names.len(),
            more: recursive.is_some(),
        });
        self.snapshot.remote.busy = true;
    }

    /// Ends the running permissions change: the spinner and footer go, and the remote folder
    /// shown is listed again (keeping the selection by name).
    ///
    /// @return the change that ran, or None.
    pub(super) fn end_chmod(&mut self) -> Option<RunningChmod> {
        let running = self.chmod.take()?;
        self.snapshot.permissions = None;
        self.snapshot.remote.busy = false;
        Some(running)
    }

    /// Stops the running permissions change because the connection dropped; it does not start
    /// again after reconnecting.
    pub(super) fn chmod_lost(&mut self) {
        let progress = self.snapshot.permissions.unwrap_or_default();
        let Some(running) = self.end_chmod() else {
            return;
        };
        running.job.abort();
        let unfinished = progress.total.saturating_sub(progress.done).max(1);
        let title =
            permissions::failure_title(running.one_name.as_deref(), unfinished, progress.total);
        self.snapshot
            .show_error(&title, permissions::CONNECTION_LOST);
    }

    /// The permissions change ended: its Log lines, the banner when something failed, and the
    /// remote folder listed again.
    ///
    /// @param serial the change's number.
    /// @param outcome what it did.
    pub(super) fn chmod_done(&mut self, serial: u64, outcome: &ChmodOutcome) {
        if self
            .chmod
            .as_ref()
            .is_none_or(|running| running.serial != serial)
        {
            return;
        }
        let Some(running) = self.end_chmod() else {
            return;
        };
        let messages = outcome.messages(&running.folder);
        for line in &messages.info {
            self.log(LogLevel::Info, line);
        }
        for line in &messages.errors {
            self.log(LogLevel::Error, line);
        }
        if let Some((title, reason)) = messages.banner {
            self.snapshot.show_error(&title, &reason);
        }
        if self.link.is_connected()
            && let Some(folder) = self.remote_folder.clone()
        {
            self.list_remote(folder, ListKind::Refresh, None, Cover::Quiet);
        }
    }
}
