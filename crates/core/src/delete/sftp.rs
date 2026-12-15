//! The SFTP delete (docs/spec.md, Milestone 16, "The SFTP delete"): for servers without
//! commands or without `rm`, for top-level names with a line break, and for the quick delete
//! of a few files.
//!
//! - Each item is looked at with `lstat`: a file, a link (never followed) or another kind is one
//!   remove; a folder is listed, its files and links removed, its folders listed in turn, and
//!   each folder removed as soon as it is listed and everything in it is gone, deepest first.
//! - Up to [`LISTINGS`] looks and listings and up to [`REMOVES`] removes are in flight together
//!   on the one session. Only the folders not yet removed and the entries of the listings wait
//!   in memory.
//! - "No such file" counts as gone. Another error is noted and that entry skipped; the folders
//!   above it then fail with "not empty", which is not noted again. The rest goes on, like
//!   `rm -rf`.
//! - After a stop no new request goes out; the ones in flight are awaited.

use std::collections::{HashMap, VecDeque};

use russh_sftp::protocol::FileAttributes;

use super::{DeleteDone, is_gone, not_a_name, under_item_folder};
use crate::jobs::progress::{JobError, JobProgress};
use crate::sftp::in_flight::{InFlight, REMOTE_REQUESTS};
use crate::sftp::remote::{RemoteFs, join};

/// The most looks and listings in flight at once.
pub const LISTINGS: usize = REMOTE_REQUESTS;
/// The most removes in flight at once.
pub const REMOVES: usize = 64;

/// One request of the delete.
#[derive(Debug)]
enum Request {
    /// `lstat` of the item of this index.
    Look { item: usize },
    /// List a folder.
    List { folder: String, item: usize },
    /// Remove a file, a link or another entry that is not a folder.
    RemoveFile {
        path: String,
        parent: Option<String>,
        item: usize,
    },
    /// Remove a folder that was emptied.
    RemoveFolder {
        path: String,
        parent: Option<String>,
        item: usize,
    },
}

impl Request {
    /// Tells whether this request goes to the removes (else to the looks and listings).
    ///
    /// @return true for a remove.
    fn is_remove(&self) -> bool {
        matches!(
            self,
            Request::RemoveFile { .. } | Request::RemoveFolder { .. }
        )
    }
}

/// The server's answer to a request.
enum Answer {
    Looked(Result<FileAttributes, String>),
    Listed(Result<Vec<(String, FileAttributes)>, String>),
    Removed(Result<(), String>),
    /// The delete was stopped before the request went out.
    Skipped,
}

/// A folder that is not removed yet.
struct Pending {
    /// The folder it is in, or None for an item.
    parent: Option<String>,
    /// Its entries not gone yet (removes and folders in flight or waiting).
    waiting: usize,
    /// Its listing came.
    listed: bool,
    /// Something inside could not be deleted: its own "not empty" is not noted again.
    failed_inside: bool,
}

/// The state of one delete.
struct Tree<'a> {
    items: &'a [String],
    folders: HashMap<String, Pending>,
    lists: VecDeque<Request>,
    removes: VecDeque<Request>,
    /// The first error of each item.
    failures: Vec<Option<String>>,
    /// The entries deleted.
    deleted: u64,
}

/// Deletes items on the server over SFTP (see the module's doc). Each deleted entry is counted
/// in the progress's files done; each item that ended in its items done.
///
/// @param sftp the window's first session.
/// @param items the full paths, checked by the safety rules.
/// @param progress the job's counters and stop flag.
/// @return what was deleted and each item that failed, or `Stopped` after a stop.
pub async fn delete<S: RemoteFs>(
    sftp: &S,
    items: &[String],
    progress: &JobProgress,
) -> Result<DeleteDone, JobError> {
    let mut tree = Tree {
        items,
        folders: HashMap::new(),
        lists: (0..items.len())
            .map(|item| Request::Look { item })
            .collect(),
        removes: VecDeque::new(),
        failures: vec![None; items.len()],
        deleted: 0,
    };
    let send = |request: Request| ask(sftp, items, progress, request);
    let mut listing = InFlight::new(LISTINGS, send);
    let mut removing = InFlight::new(REMOVES, send);
    let (mut listings_out, mut removes_out) = (0_usize, 0_usize);
    loop {
        // Only as many as have a place go in, so nothing waits inside the sets after a stop.
        if !progress.stopped() {
            while listings_out < LISTINGS
                && let Some(request) = tree.lists.pop_front()
            {
                listing.push(request);
                listings_out += 1;
            }
            while removes_out < REMOVES
                && let Some(request) = tree.removes.pop_front()
            {
                removing.push(request);
                removes_out += 1;
            }
        }
        let answered = tokio::select! {
            Some(answered) = listing.next(), if listings_out > 0 => answered,
            Some(answered) = removing.next(), if removes_out > 0 => answered,
            else => break,
        };
        if answered.0.is_remove() {
            removes_out -= 1;
        } else {
            listings_out -= 1;
        }
        tree.take(answered, progress);
    }
    if progress.stopped() {
        return Err(JobError::Stopped);
    }
    let failures = items
        .iter()
        .zip(tree.failures)
        .filter_map(|(item, failure)| failure.map(|reason| (item.clone(), reason)))
        .collect();
    Ok(DeleteDone {
        deleted: Some(tree.deleted),
        failures,
    })
}

/// Sends one request, unless the delete was stopped before it went out.
///
/// @param sftp the session.
/// @param items the items' paths.
/// @param progress the stop flag.
/// @param request the request.
/// @return the request with the answer.
async fn ask<S: RemoteFs>(
    sftp: &S,
    items: &[String],
    progress: &JobProgress,
    request: Request,
) -> (Request, Answer) {
    if progress.stopped() {
        return (request, Answer::Skipped);
    }
    let answer = match &request {
        Request::Look { item } => match items.get(*item) {
            Some(path) => Answer::Looked(sftp.lstat(path).await),
            None => Answer::Skipped,
        },
        Request::List { folder, .. } => Answer::Listed(sftp.read_folder(folder).await),
        Request::RemoveFile { path, .. } => Answer::Removed(sftp.remove_file(path).await),
        Request::RemoveFolder { path, .. } => Answer::Removed(sftp.remove_folder(path).await),
    };
    (request, answer)
}

impl Tree<'_> {
    /// Takes an answer: queues what it leads to and counts what is gone.
    ///
    /// @param answered the request and its answer.
    /// @param progress the job's counters.
    fn take(&mut self, answered: (Request, Answer), progress: &JobProgress) {
        match answered {
            (_, Answer::Skipped) => {}
            (Request::Look { item }, Answer::Looked(looked)) => self.looked(item, looked, progress),
            (Request::List { folder, item }, Answer::Listed(listed)) => {
                self.listed(&folder, item, listed, progress);
            }
            (Request::RemoveFile { path, parent, item }, Answer::Removed(removed)) => {
                self.removed(&path, parent, item, removed, false, progress);
            }
            (Request::RemoveFolder { path, parent, item }, Answer::Removed(removed)) => {
                self.removed(&path, parent, item, removed, true, progress);
            }
            // A request never gets another kind of answer.
            _ => {}
        }
    }

    /// An item was looked at.
    ///
    /// @param item its index.
    /// @param looked its own attributes, or the reason.
    /// @param progress the job's counters.
    fn looked(
        &mut self,
        item: usize,
        looked: Result<FileAttributes, String>,
        progress: &JobProgress,
    ) {
        let Some(path) = self.items.get(item).cloned() else {
            return;
        };
        match looked {
            Ok(attributes) if attributes.is_dir() && !attributes.is_symlink() => {
                self.add_folder(path, None, item);
            }
            Ok(_) => self.removes.push_back(Request::RemoveFile {
                path,
                parent: None,
                item,
            }),
            Err(reason) => {
                if !is_gone(&reason) {
                    self.note(item, &path, &reason);
                }
                progress.add_item();
            }
        }
    }

    /// Notes a folder to list and remove.
    ///
    /// @param path the folder.
    /// @param parent the folder it is in, or None for an item.
    /// @param item the index of its item.
    fn add_folder(&mut self, path: String, parent: Option<String>, item: usize) {
        self.folders.insert(
            path.clone(),
            Pending {
                parent,
                waiting: 0,
                listed: false,
                failed_inside: false,
            },
        );
        self.lists.push_back(Request::List { folder: path, item });
    }

    /// A folder was listed: its entries go to the removes and listings.
    ///
    /// @param folder the folder.
    /// @param item the index of its item.
    /// @param listed the names and own attributes, or the reason.
    /// @param progress the job's counters.
    fn listed(
        &mut self,
        folder: &str,
        item: usize,
        listed: Result<Vec<(String, FileAttributes)>, String>,
        progress: &JobProgress,
    ) {
        let entries = match listed {
            Ok(entries) => entries,
            Err(reason) if is_gone(&reason) => {
                // Gone meanwhile: it counts as removed.
                let parent = self
                    .folders
                    .remove(folder)
                    .and_then(|pending| pending.parent);
                self.child_gone(parent, item, false, progress);
                return;
            }
            Err(reason) => {
                self.note(item, folder, &reason);
                self.mark_failed(folder);
                self.mark_listed(folder, item);
                return;
            }
        };
        let mut waiting = 0;
        for (name, attributes) in entries {
            if name == "." || name == ".." {
                continue;
            }
            // A server's odd answer never leads outside the folder.
            if name.is_empty() || name.contains(['/', '\0']) {
                self.note(item, folder, &not_a_name(&name));
                self.mark_failed(folder);
                continue;
            }
            waiting += 1;
            let path = join(folder, &name);
            if attributes.is_dir() && !attributes.is_symlink() {
                self.add_folder(path, Some(folder.to_owned()), item);
            } else {
                self.removes.push_back(Request::RemoveFile {
                    path,
                    parent: Some(folder.to_owned()),
                    item,
                });
            }
        }
        if let Some(pending) = self.folders.get_mut(folder) {
            pending.waiting += waiting;
        }
        self.mark_listed(folder, item);
    }

    /// Notes that a folder's listing came, and removes it when nothing in it waits.
    ///
    /// @param folder the folder.
    /// @param item the index of its item.
    fn mark_listed(&mut self, folder: &str, item: usize) {
        if let Some(pending) = self.folders.get_mut(folder) {
            pending.listed = true;
        }
        self.remove_when_empty(folder, item);
    }

    /// Queues the removal of a folder once it is listed and nothing in it waits.
    ///
    /// @param folder the folder.
    /// @param item the index of its item.
    fn remove_when_empty(&mut self, folder: &str, item: usize) {
        let Some(pending) = self.folders.get(folder) else {
            return;
        };
        if pending.listed && pending.waiting == 0 {
            self.removes.push_back(Request::RemoveFolder {
                path: folder.to_owned(),
                parent: pending.parent.clone(),
                item,
            });
        }
    }

    /// A remove was answered.
    ///
    /// @param path the entry.
    /// @param parent the folder it is in, or None for an item.
    /// @param item the index of its item.
    /// @param removed the answer.
    /// @param folder the entry is a folder.
    /// @param progress the job's counters.
    fn removed(
        &mut self,
        path: &str,
        parent: Option<String>,
        item: usize,
        removed: Result<(), String>,
        folder: bool,
        progress: &JobProgress,
    ) {
        let failed_inside = if folder {
            self.folders
                .remove(path)
                .is_some_and(|pending| pending.failed_inside)
        } else {
            false
        };
        let failed = match removed {
            Ok(()) => {
                self.deleted += 1;
                progress.add_file();
                false
            }
            Err(reason) if is_gone(&reason) => false,
            Err(reason) => {
                if !failed_inside {
                    self.note(item, path, &reason);
                }
                true
            }
        };
        self.child_gone(parent, item, failed, progress);
    }

    /// An entry of a folder ended (removed, gone or failed): the folder waits for one less.
    ///
    /// @param parent the folder, or None when the entry was an item.
    /// @param item the index of its item.
    /// @param failed the entry could not be removed.
    /// @param progress the job's counters.
    fn child_gone(
        &mut self,
        parent: Option<String>,
        item: usize,
        failed: bool,
        progress: &JobProgress,
    ) {
        let Some(parent) = parent else {
            progress.add_item();
            return;
        };
        if let Some(pending) = self.folders.get_mut(&parent) {
            pending.waiting = pending.waiting.saturating_sub(1);
            pending.failed_inside |= failed;
        }
        self.remove_when_empty(&parent, item);
    }

    /// Notes that something in a folder could not be deleted.
    ///
    /// @param folder the folder.
    fn mark_failed(&mut self, folder: &str) {
        if let Some(pending) = self.folders.get_mut(folder) {
            pending.failed_inside = true;
        }
    }

    /// Notes an item's first error.
    ///
    /// @param item the index of the item.
    /// @param path the entry that failed.
    /// @param reason the sentence.
    fn note(&mut self, item: usize, path: &str, reason: &str) {
        let Some(item_path) = self.items.get(item) else {
            return;
        };
        let shown = format!("{}: {reason}", under_item_folder(item_path, path));
        if let Some(slot @ None) = self.failures.get_mut(item) {
            *slot = Some(shown);
        }
    }
}

#[cfg(test)]
mod tests;
