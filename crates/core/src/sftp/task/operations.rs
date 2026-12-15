//! The file operations of a pane in the SFTP task: New folder, Rename and Delete, each followed
//! by a listing of the folder.

use super::listing::{Cover, local_list, open_error, remote_list};
use super::{
    Core, Done, ErrorBanner, Folder, ListKind, Lister, LogLevel, SftpCommand, SftpSession, Side,
    local, remote,
};

impl Core {
    /// Handles New folder, Rename and Delete.
    ///
    /// @param command the command; others are ignored.
    pub(super) fn file_command(&mut self, command: SftpCommand) {
        match command {
            SftpCommand::NewFolder { side, folder, name } => {
                let title = format!("Could not create the folder {name}.");
                let path = folder.path_of(&name);
                self.log(LogLevel::Info, &format!("New folder {path}"));
                self.operation(
                    side,
                    folder,
                    title,
                    Some(name),
                    false,
                    Operation::NewFolder(path),
                );
            }
            SftpCommand::Rename {
                side,
                folder,
                from,
                to,
            } => {
                let title = format!("Could not rename {from}.");
                let from_path = folder.path_of(&from);
                let to_path = folder.path_of(&to);
                self.log(LogLevel::Info, &format!("Rename {from_path} to {to}"));
                self.operation(
                    side,
                    folder,
                    title,
                    Some(to),
                    false,
                    Operation::Rename(from_path, to_path),
                );
            }
            SftpCommand::Delete {
                side,
                folder,
                names,
            } => {
                let title = match names.as_slice() {
                    [one] => format!("Could not delete {one}."),
                    _ => format!("Could not delete {} items.", names.len()),
                };
                let paths: Vec<String> = names.iter().map(|name| folder.path_of(name)).collect();
                let action = if side.is_local() {
                    "Moved to the Recycle Bin"
                } else {
                    "Delete"
                };
                self.log(LogLevel::Info, &format!("{action}: {}", paths.join(", ")));
                self.snapshot.pane_mut(side).busy = true;
                self.operation(side, folder, title, None, true, Operation::Delete(paths));
            }
            _ => {}
        }
    }

    /// Runs a file operation, then lists the folder again without marking the pane as loading.
    ///
    /// @param side the pane.
    /// @param folder the folder.
    /// @param title the banner title when it fails.
    /// @param select the entry to select after.
    /// @param busy a delete (the footer spinner).
    /// @param operation what to do.
    pub(super) fn operation(
        &mut self,
        side: Side,
        folder: Folder,
        title: String,
        select: Option<String>,
        busy: bool,
        operation: Operation,
    ) {
        let sftp = if side.is_local() {
            None
        } else {
            match self.sftp() {
                Some(sftp) => Some(sftp),
                None => {
                    self.snapshot.pane_mut(side).busy = false;
                    return;
                }
            }
        };
        let lister = if side.is_local() {
            None
        } else {
            self.lister()
                .or_else(|| sftp.clone().map(|first| Lister::new(None, None, first)))
        };
        if side == Side::Remote {
            self.gate.begin_operation();
        }
        // Quiet: the old rows stay usable while the operation and its listing run.
        let request = self.take_request(side, Cover::Quiet);
        let done = self.done.clone();
        tokio::spawn(async move {
            let result = match sftp.as_ref() {
                Some(sftp) => operation.run_remote(sftp).await,
                None => operation.run_local().await,
            };
            let listing = match lister.as_ref() {
                Some(lister) => remote_list(lister, folder.clone()).await,
                None => local_list(folder.clone()).await,
            }
            .map_err(|reason| open_error(&folder, reason));
            let (failed, select) = match result {
                Ok(()) => (None, select),
                Err(reason) => (Some(ErrorBanner { title, reason }), None),
            };
            let _ = done.send(Done::Pane {
                side,
                request,
                failed,
                listing,
                kind: ListKind::Refresh,
                select,
                ends_busy: busy,
                ends_operation: side == Side::Remote,
            });
        });
    }
}

/// A file operation of a pane.
pub(super) enum Operation {
    NewFolder(String),
    Rename(String, String),
    Delete(Vec<String>),
}

impl Operation {
    /// Runs it on the server.
    ///
    /// @param sftp the session.
    /// @return the reason when it failed.
    pub(super) async fn run_remote(&self, sftp: &SftpSession) -> Result<(), String> {
        match self {
            Operation::NewFolder(path) => remote::create_folder(sftp, path).await,
            Operation::Rename(from, to) => remote::rename(sftp, from, to).await,
            Operation::Delete(paths) => {
                for path in paths {
                    remote::delete(sftp, path).await?;
                }
                Ok(())
            }
        }
    }

    /// Runs it on the local disk, off the async loop.
    ///
    /// @return the reason when it failed.
    pub(super) async fn run_local(&self) -> Result<(), String> {
        let work: Box<dyn FnOnce() -> Result<(), String> + Send> = match self {
            Operation::NewFolder(path) => {
                let path = std::path::PathBuf::from(path);
                Box::new(move || local::create_folder(&path))
            }
            Operation::Rename(from, to) => {
                let from = std::path::PathBuf::from(from);
                let to = std::path::PathBuf::from(to);
                Box::new(move || local::rename(&from, &to))
            }
            Operation::Delete(paths) => {
                let paths: Vec<std::path::PathBuf> =
                    paths.iter().map(std::path::PathBuf::from).collect();
                Box::new(move || local::recycle(&paths))
            }
        };
        tokio::task::spawn_blocking(work)
            .await
            .unwrap_or_else(|_| Err("The operation stopped unexpectedly.".to_owned()))
    }
}
