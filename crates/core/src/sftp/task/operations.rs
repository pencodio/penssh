//! The file operations of a pane in the SFTP task: New folder, Rename and Delete, each followed
//! by a listing of the folder. A remote Delete meets the safety rules first (docs/spec.md,
//! Milestone 16): a few files and links are deleted at once over SFTP (the quick delete); a
//! folder, or more than 100 items, becomes a job row (`transfers::jobs::deleting`).

use tokio::sync::mpsc;

use super::listing::{Cover, local_list, open_error, remote_list};
use super::transfers::{refused_line, selection_text};
use super::{
    Core, Done, Entry, ErrorBanner, Folder, ListKind, Lister, LogLevel, SftpCommand, SftpSession,
    Side, local, remote,
};
use crate::archive::JobProgress;
use crate::delete;
use crate::entry::EntryKind;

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
                    _ => format!(
                        "Could not delete {}.",
                        crate::paste::items_text(names.len())
                    ),
                };
                if side == Side::Remote {
                    self.delete_remote(folder, names, title);
                    return;
                }
                let paths: Vec<String> = names.iter().map(|name| folder.path_of(name)).collect();
                self.log(
                    LogLevel::Info,
                    &format!("Moved to the Recycle Bin: {}", paths.join(", ")),
                );
                self.snapshot.pane_mut(side).busy = true;
                self.operation(side, folder, title, None, true, Operation::Delete(paths));
            }
            _ => {}
        }
    }

    /// A Delete in the remote pane: the safety rules (`delete::check_targets`; a refusal shows
    /// the error banner and deletes nothing), then the quick delete for a few files and links,
    /// or a job row for a folder or more than 100 items.
    ///
    /// @param folder the pane's folder.
    /// @param names the selected names.
    /// @param title the error banner's title.
    fn delete_remote(&mut self, folder: Folder, names: Vec<String>, title: String) {
        let home = self.snapshot.remote.home.clone();
        let paths = match delete::check_targets(&folder, &names, home.as_ref()) {
            Ok(paths) => paths,
            Err(refused) => {
                for (name, reason) in &refused {
                    self.log(
                        LogLevel::Warning,
                        &refused_line(&folder.path_of(name), reason),
                    );
                }
                if let Some((_, first)) = refused.first() {
                    self.snapshot.show_error(&title, first);
                }
                return;
            }
        };
        self.log(LogLevel::Info, &format!("Delete: {}", paths.join(", ")));
        let entries: Vec<Option<&Entry>> = names
            .iter()
            .map(|name| self.listed_entry(Side::Remote, &folder, name))
            .collect();
        if delete_needs_job(&entries) {
            let picked: Vec<(String, bool)> = names
                .iter()
                .zip(&entries)
                .map(|(name, entry)| {
                    let is_folder = entry.is_some_and(|entry| entry.kind == EntryKind::Folder);
                    (name.clone(), is_folder)
                })
                .collect();
            let what = selection_text(&picked);
            self.transfers.delete_on_server(folder, names, what, title);
            return;
        }
        self.snapshot.pane_mut(Side::Remote).busy = true;
        self.operation(
            Side::Remote,
            folder,
            title,
            None,
            true,
            Operation::DeleteRemote { paths, home },
        );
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
                Some(sftp) => operation.run_remote(sftp, &done).await,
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

/// Tells whether a remote Delete is a job row rather than a quick delete: it holds a folder,
/// more than 100 items, or a name the listing does not know (its kind is not known).
///
/// @param entries the selected entries as the pane lists them (None when not listed).
/// @return true for a job row.
pub(super) fn delete_needs_job(entries: &[Option<&Entry>]) -> bool {
    entries.iter().any(Option::is_none) || delete::needs_job(entries.iter().flatten().copied())
}

/// A file operation of a pane.
pub(super) enum Operation {
    NewFolder(String),
    Rename(String, String),
    /// Local paths to the Recycle Bin.
    Delete(Vec<String>),
    /// The quick delete of a few files and links on the server, checked by `check_targets`.
    DeleteRemote {
        paths: Vec<String>,
        home: Option<Folder>,
    },
}

impl Operation {
    /// Runs it on the server.
    ///
    /// @param sftp the session.
    /// @param done where a delete's Log lines go.
    /// @return the reason when it failed.
    pub(super) async fn run_remote(
        &self,
        sftp: &SftpSession,
        done: &mpsc::UnboundedSender<Done>,
    ) -> Result<(), String> {
        match self {
            Operation::NewFolder(path) => remote::create_folder(sftp, path).await,
            Operation::Rename(from, to) => remote::rename(sftp, from, to).await,
            Operation::Delete(_) => Ok(()),
            Operation::DeleteRemote { paths, home } => {
                let (result, lines) = delete_quickly(sftp, paths, home.as_ref()).await;
                for line in lines {
                    let _ = done.send(Done::Log(LogLevel::Warning, line));
                }
                result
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
            Operation::DeleteRemote { .. } => Box::new(|| Ok(())),
        };
        tokio::task::spawn_blocking(work)
            .await
            .unwrap_or_else(|_| Err("The operation stopped unexpectedly.".to_owned()))
    }
}

/// The quick delete: the real paths are checked (rule 5), then the items go over SFTP with the
/// removes in flight together. A refusal deletes nothing.
///
/// @param sftp the window's first session.
/// @param paths the checked paths.
/// @param home the login folder.
/// @return the first reason when an item was refused or failed, and the Log lines ("Did not
///   delete <path>: <reason>" per refused item, "<path>: <reason>" per failed one).
pub(super) async fn delete_quickly<S: crate::sftp::remote::RemoteFs>(
    sftp: &S,
    paths: &[String],
    home: Option<&Folder>,
) -> (Result<(), String>, Vec<String>) {
    let refused = delete::check_real_paths(sftp, paths, home).await;
    if let Some((_, first)) = refused.first() {
        let folder = paths
            .first()
            .and_then(|path| path.rsplit_once('/'))
            .map_or("", |(folder, _)| folder);
        let lines = refused
            .iter()
            .map(|(name, reason)| refused_line(&format!("{folder}/{name}"), reason))
            .collect();
        return (Err(first.clone()), lines);
    }
    match delete::sftp::delete(sftp, paths, &JobProgress::default()).await {
        Ok(done) => {
            let lines = done
                .failures
                .iter()
                .map(|(path, reason)| delete::failure_line(path, reason))
                .collect();
            let result = done
                .failures
                .into_iter()
                .next()
                .map_or(Ok(()), |(_, reason)| Err(reason));
            (result, lines)
        }
        Err(_) => (Err("The delete was stopped.".to_owned()), Vec::new()),
    }
}

#[cfg(test)]
mod tests;
