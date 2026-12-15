//! Deletes on the server that are Queue rows, in a window's task (docs/spec.md, Milestone 16,
//! "Queue rows", "When a job ends" and "When the connection drops"): the real paths of the
//! items are checked before a row is made (a refusal shows the error banner and makes no row),
//! then the row waits for the remote side like the other jobs on the server, checks the items
//! again when it starts, and runs the `delete::remote` engine: the server's `rm` or SFTP, as the
//! tools probe found. After it ended the remote pane lists the job's folder again, or opens it
//! when it showed a folder inside a deleted item.

use std::time::Instant;

use super::super::lock;
use super::{JobDone, PaneRefresh, TransferDone, Transfers};
use crate::archive::remote::{self, Server};
use crate::archive::{ArchiveTools, JobError, JobProgress};
use crate::delete::{self, DeleteDone};
use crate::jobs::JobRequest;
use crate::sftp::remote::RemoteFs;
use crate::sftp::{Folder, Side};
use crate::ssh::LogLevel;
use crate::transfer::queue::RowId;

/// A remote Delete whose real paths were checked, before its row is made.
pub(in crate::sftp) struct DeleteReady {
    pub folder: Folder,
    pub names: Vec<String>,
    /// The selection as the row names it: "logs/", "3 items".
    pub what: String,
    /// The error banner's title when an item is refused ("Could not delete logs.").
    pub title: String,
    /// Each refused item's name with its sentence; empty when all may go.
    pub refused: Vec<(String, String)>,
}

impl Transfers {
    /// A remote Delete that is a job row (it holds a folder, or more than 100 items): the
    /// items' real paths are checked on the window's first session, then
    /// [`JobDone::DeleteReady`] adds the row or shows the refusal.
    ///
    /// @param folder the pane's folder.
    /// @param names the selected names, already checked by `delete::check_targets`.
    /// @param what the selection's text for the row.
    /// @param title the error banner's title.
    pub(in crate::sftp) fn delete_on_server(
        &mut self,
        folder: Folder,
        names: Vec<String>,
        what: String,
        title: String,
    ) {
        let (sftp, home) = {
            let pool = lock(&self.pool);
            (pool.main.clone(), pool.home.clone())
        };
        let Some(sftp) = sftp else {
            self.dirty = true;
            self.banners.push((title, delete::NOT_CONNECTED.to_owned()));
            return;
        };
        let done = self.done.clone();
        tokio::spawn(async move {
            let paths: Vec<String> = names.iter().map(|name| folder.path_of(name)).collect();
            let refused = delete::check_real_paths(sftp.as_ref(), &paths, home.as_ref()).await;
            let ready = DeleteReady {
                folder,
                names,
                what,
                title,
                refused,
            };
            let _ = done.send(TransferDone::Job(JobDone::DeleteReady(ready)));
        });
    }

    /// The real paths of a remote Delete were checked: a refusal shows the error banner with
    /// the first reason and logs each refused item, and no row is made; otherwise the row is
    /// added and waits for the remote side.
    ///
    /// @param ready the checked Delete.
    pub(super) fn delete_ready(&mut self, ready: DeleteReady) {
        self.dirty = true;
        if let Some((_, first)) = ready.refused.first() {
            self.banners.push((ready.title.clone(), first.clone()));
            for (name, reason) in &ready.refused {
                self.logs.push((
                    LogLevel::Warning,
                    refused_line(&ready.folder.path_of(name), reason),
                ));
            }
            return;
        }
        let id = self.queue.new_row_id();
        self.job_list.add(
            id,
            Side::Remote,
            JobRequest::Delete {
                folder: ready.folder,
                names: ready.names,
                what: ready.what,
            },
        );
        self.jobs_pump();
    }

    /// A delete job ended: Done, Failed or (after Cancel) Cancelled; the remote pane is listed
    /// again in every case, so the user sees what is left.
    ///
    /// @param row the row.
    /// @param refresh the pane to list again.
    /// @param result what was deleted, or how the job stopped.
    /// @param now the time.
    pub(super) fn job_deleted(
        &mut self,
        row: RowId,
        refresh: PaneRefresh,
        result: Result<DeleteDone, JobError>,
        now: Instant,
    ) {
        self.archive_tasks.remove(&row);
        match result {
            Ok(done) => self.job_list.deleted(row, &done, now),
            Err(JobError::Stopped) => self.job_list.stopped(row),
            Err(JobError::Failed(reason)) => self.job_list.failed(row, &reason, now),
        }
        self.refreshes.push(refresh);
    }
}

/// The Log line of an item the safety rules refused.
///
/// @param path the item's full path.
/// @param reason the sentence.
/// @return "Did not delete <path>: <reason>".
pub(in crate::sftp) fn refused_line(path: &str, reason: &str) -> String {
    format!("Did not delete {path}: {reason}")
}

/// The refresh after a delete: the job's folder is listed again; a pane that shows a folder
/// inside a deleted item opens the job's folder instead.
///
/// @param folder the job's folder.
/// @param names the deleted names.
/// @return the refresh.
pub(super) fn refresh_after(folder: &Folder, names: &[String]) -> PaneRefresh {
    PaneRefresh {
        side: Side::Remote,
        folders: vec![folder.clone()],
        select: None,
        quiet: false,
        gone: names
            .iter()
            .map(|name| {
                let mut item = folder.clone();
                item.parts.push(name.clone());
                item
            })
            .collect(),
    }
}

/// Runs a delete job on the server: the safety rules again (the row may have waited), the
/// tools probe when it has not answered yet (the row stays Checking meanwhile), then the
/// engine.
///
/// @param server the window's connection.
/// @param folder the pane's folder.
/// @param names the selected names.
/// @param progress the try's counters and stop flag.
/// @param done where the Log lines of refused items go.
/// @return what was deleted, or how the job stopped.
pub(super) async fn delete_remotely(
    server: &Server,
    folder: &Folder,
    names: &[String],
    progress: &JobProgress,
    done: &tokio::sync::mpsc::UnboundedSender<TransferDone>,
) -> Result<DeleteDone, JobError> {
    let checked = checked_paths(server.sftp.as_ref(), folder, names, server.home.as_ref()).await;
    let paths = match checked {
        Ok(paths) => paths,
        Err((reason, lines)) => {
            super::send_messages(done, lines);
            return Err(JobError::Failed(reason));
        }
    };
    let tools = match server.tools {
        ArchiveTools::Unknown => remote::probe(&server.handle).await,
        known => known,
    };
    if progress.stopped() {
        return Err(JobError::Stopped);
    }
    delete::remote::delete(server, &paths, tools, progress).await
}

/// The safety rules of a delete job, checked again when it starts.
///
/// @param sftp the window's first session.
/// @param folder the pane's folder.
/// @param names the selected names.
/// @param home the login folder, if known.
/// @return the paths, or the row's reason (the first refusal) with a "Did not delete" Log
///   line per refused item.
async fn checked_paths<S: RemoteFs>(
    sftp: &S,
    folder: &Folder,
    names: &[String],
    home: Option<&Folder>,
) -> Result<Vec<String>, (String, Vec<String>)> {
    let refusal = |refused: Vec<(String, String)>| {
        let lines = refused
            .iter()
            .map(|(name, reason)| refused_line(&folder.path_of(name), reason))
            .collect();
        let first = refused.into_iter().next().map(|(_, reason)| reason);
        (first.unwrap_or_default(), lines)
    };
    let paths = delete::check_targets(folder, names, home).map_err(refusal)?;
    let refused = delete::check_real_paths(sftp, &paths, home).await;
    if refused.is_empty() {
        Ok(paths)
    } else {
        Err(refusal(refused))
    }
}

#[cfg(test)]
mod tests {
    use super::checked_paths;
    use crate::sftp::Folder;
    use crate::sftp::fake_fs::FakeFs;

    #[test]
    fn a_refusal_when_the_job_starts_gives_a_log_line_per_refused_item() {
        // `/data` is a link to `/home`, so `/data/me` is the home folder by its real path.
        let tree = FakeFs::default()
            .folder("/home", 1)
            .folder("/home/me", 1)
            .link("/data", "/home")
            .folder("/srv", 1)
            .folder("/srv/old", 1);
        let home = Folder::from_remote_path("/home/me");
        let names =
            |list: &[&str]| -> Vec<String> { list.iter().map(|name| (*name).to_owned()).collect() };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let data = Folder::from_remote_path("/data");
        let refused = runtime.block_on(checked_paths(&tree, &data, &names(&["me"]), Some(&home)));
        let reason = "me is your home folder on the server. PenSSH does not delete it.";
        assert_eq!(
            refused,
            Err((
                reason.to_owned(),
                vec![format!("Did not delete /data/me: {reason}")]
            ))
        );
        let srv = Folder::from_remote_path("/srv");
        let refused = runtime.block_on(checked_paths(&tree, &srv, &names(&["old", ".."]), None));
        assert_eq!(
            refused,
            Err((
                "Not connected.".to_owned(),
                vec![
                    "Did not delete /srv/old: Not connected.".to_owned(),
                    "Did not delete /srv/..: .. is not a name PenSSH can delete.".to_owned(),
                ]
            ))
        );
        let checked = runtime.block_on(checked_paths(&tree, &srv, &names(&["old"]), Some(&home)));
        assert_eq!(checked, Ok(vec!["/srv/old".to_owned()]));
        assert!(tree.has("/srv/old"));
    }
}
