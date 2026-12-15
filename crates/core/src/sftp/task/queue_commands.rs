//! The commands of the queue in the SFTP task: transfers, row buttons, opened files, archive
//! jobs and pastes, handed to the window's transfers.

use super::{Core, Entry, Folder, SftpCommand, Side};
use crate::paste::{PasteItems, PasteKind};

impl Core {
    /// Handles a command of the queue, the transfers, the opened files or the archive jobs.
    ///
    /// @param command the command; others are ignored.
    pub(super) fn queue_command(&mut self, command: SftpCommand) {
        match command {
            SftpCommand::Upload {
                paths,
                to,
                remove_sources,
            } => {
                self.transfers.upload(paths, to, remove_sources);
            }
            SftpCommand::Download {
                from,
                names,
                to,
                remove_sources,
            } => self.download(&from, names, &to, remove_sources),
            SftpCommand::Paste {
                side,
                to,
                items,
                cut,
                clash,
            } => match (side, items) {
                (Side::Local, PasteItems::Local(paths)) => {
                    self.transfers
                        .paste_local(paths, to, PasteKind::of(cut), clash);
                }
                (Side::Remote, PasteItems::Local(paths)) => self.transfers.upload(paths, to, cut),
                (Side::Local, PasteItems::Remote { folder, names }) => {
                    self.download(&folder, names, &to, cut);
                }
                (Side::Remote, PasteItems::Remote { folder, names }) => {
                    self.transfers
                        .paste_remote(folder, names, to, PasteKind::of(cut), clash);
                }
            },
            SftpCommand::CancelRow { row } => self.transfers.cancel(row),
            SftpCommand::PauseRow { row } => self.transfers.pause(row),
            SftpCommand::ResumeRow { row } => self.transfers.resume(row),
            SftpCommand::PauseAll => self.transfers.pause_all(),
            SftpCommand::ResumeAll => self.transfers.resume_all(),
            SftpCommand::DiscardRestored => self.transfers.discard_restored(),
            SftpCommand::RetryRow { row } => self.transfers.retry(row),
            SftpCommand::RetryFailed => self.transfers.retry_failed(),
            SftpCommand::ClearFinished => self.transfers.clear_finished(),
            SftpCommand::AnswerFileExists {
                serial,
                answer,
                same_for_others,
            } => self.transfers.answer(serial, answer, same_for_others),
            SftpCommand::OpenRemote { folder, name } => {
                self.transfers.open_remote(&folder, &name);
            }
            SftpCommand::StopEditing { row } => self.transfers.stop_editing(row),
            SftpCommand::AnswerEditChanged { serial, answer } => {
                self.transfers.answer_edit(serial, answer);
            }
            SftpCommand::Compress {
                side,
                folder,
                names,
                archive,
            } => self.compress(side, folder, names, archive),
            SftpCommand::Extract {
                side,
                folder,
                names,
                into,
            } => self.extract(side, &folder, names, into.as_ref()),
            _ => {}
        }
        // A row may have ended (a Skip answer) or been cancelled after it started sending.
        self.refresh_after_jobs();
    }

    /// Download: one row per picked entry, a folder as the remote listing shows it.
    ///
    /// @param from the remote folder.
    /// @param names the picked names.
    /// @param to the local folder.
    /// @param remove_sources a pasted cut: each row's sources are deleted once it arrived whole.
    fn download(&mut self, from: &Folder, names: Vec<String>, to: &Folder, remove_sources: bool) {
        let listing = self.snapshot.remote.listing.as_ref();
        let entries: Vec<(String, bool)> = names
            .into_iter()
            .map(|name| {
                let folder = listing
                    .filter(|listing| listing.folder == *from)
                    .and_then(|listing| listing.entries.iter().find(|entry| entry.name == name))
                    .is_some_and(Entry::opens_as_folder);
                (name, folder)
            })
            .collect();
        self.transfers
            .download(from, entries, to, remove_sources, &mut self.snapshot);
    }
}
