//! The sources of a pasted cut that crossed panes (docs/spec.md, Milestone 13, "Cross pane"):
//! once an Upload or Download row with `remove_sources` arrived whole, its local sources go to
//! the Recycle Bin or its server sources are deleted for good (with the delete engine and its
//! safety rules, Milestone 16, "Other callers"), and the pane they came from is listed again.

use std::path::{Path, PathBuf};

use super::{PaneRefresh, TransferDone, Transfers, lock};
use crate::archive::JobProgress;
use crate::archive::remote::Server;
use crate::local;
use crate::sftp::{Folder, Side};
use crate::transfer::Direction;
use crate::transfer::queue::SourceRemoval;

/// Why the server sources of a row could not be deleted without a connection.
const NOT_CONNECTED: &str = "Not connected.";

impl Transfers {
    /// Removes the sources of the rows of pasted cuts that arrived whole; each reports back
    /// with [`TransferDone::Removed`].
    pub(super) fn remove_arrived_sources(&mut self) {
        for removal in self.queue.take_removals() {
            let done = self.done.clone();
            let server = self.server();
            tokio::spawn(async move {
                let result = match removal.direction {
                    Direction::Upload => {
                        let paths: Vec<PathBuf> =
                            removal.sources.iter().map(PathBuf::from).collect();
                        tokio::task::spawn_blocking(move || local::recycle(&paths))
                            .await
                            .unwrap_or_else(|_| Err("The removal stopped unexpectedly.".to_owned()))
                    }
                    Direction::Download => match server {
                        Some(server) => {
                            let progress = JobProgress::default();
                            crate::delete::remote::delete_paths(
                                &server,
                                &removal.sources,
                                &progress,
                            )
                            .await
                        }
                        None => Err(NOT_CONNECTED.to_owned()),
                    },
                };
                let _ = done.send(TransferDone::Removed { removal, result });
            });
        }
    }

    /// The sources of a row were removed, or not: the row and the Log say so, and the pane the
    /// sources came from is listed again.
    ///
    /// @param removal the row's sources.
    /// @param result Ok, or the reason as a sentence.
    pub(super) fn sources_removed(&mut self, removal: &SourceRemoval, result: Result<(), String>) {
        self.queue.sources_removed(removal.row, result);
        let side = match removal.direction {
            Direction::Upload => Side::Local,
            Direction::Download => Side::Remote,
        };
        let mut folders: Vec<Folder> = Vec::new();
        for parent in removal
            .sources
            .iter()
            .filter_map(|source| parent_folder(side, source))
        {
            if !folders.contains(&parent) {
                folders.push(parent);
            }
        }
        self.refreshes.push(PaneRefresh {
            side,
            folders,
            select: None,
            quiet: false,
            gone: Vec::new(),
        });
    }

    /// The window's connection for work on the server: its sessions, home folder and tools.
    ///
    /// @return the connection, or None while not connected.
    pub(super) fn server(&self) -> Option<Server> {
        let pool = lock(&self.pool);
        pool.connection
            .clone()
            .zip(pool.main.clone())
            .map(|(handle, sftp)| Server {
                handle,
                sftp,
                home: pool.home.clone(),
                tools: self.archive_tools,
            })
    }
}

/// The folder a path of a pane is in.
///
/// @param side the pane.
/// @param path a full path (local or remote).
/// @return the folder, or None for a drive or the server's root.
pub(super) fn parent_folder(side: Side, path: &str) -> Option<Folder> {
    match side {
        Side::Local => Path::new(path).parent().and_then(Folder::from_local_path),
        Side::Remote => {
            let mut folder = Folder::from_remote_path(path);
            folder.parts.pop().map(|_| folder)
        }
    }
}
