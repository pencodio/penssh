//! Folders and files on the server through SFTP (docs/spec.md, "Remote pane" and "File
//! operations"): listing, New folder, Rename and recursive Delete.
//!
//! The pane lists through the window's listing session (a `RawSftpSession` on an SFTP channel of
//! its own), which keeps each entry's long name, so the owner and group names can be shown
//! (Milestone 9, "Permissions and Owner columns"). When the server refused that channel the
//! first session lists, and the Owner column shows uid numbers.

use std::sync::{Arc, Mutex, MutexGuard};

use russh::client::Handle;

use russh_sftp::client::error::Error;
use russh_sftp::client::{RawSftpSession, SftpSession};
use russh_sftp::protocol::{FileAttributes, StatusCode};

use super::permissions::{MODE_BITS, parse_long_name};
use crate::entry::{Entry, EntryKind};
use crate::errors;
use crate::ssh::connect::Client;

/// The session a window lists its remote folders with: the listing session while it works,
/// else the first session. A listing session whose channel broke (an answer that is not the
/// server's status) is opened again once; when that fails or it breaks again, the first
/// session lists from then on.
#[derive(Clone)]
pub struct Lister {
    slot: Arc<Mutex<ListingSlot>>,
    /// The destination's SSH session, to open the listing session again.
    destination: Option<Arc<Handle<Client>>>,
    first: Arc<SftpSession>,
}

/// The listing session of a connection and whether it was opened again already.
struct ListingSlot {
    session: Option<Arc<RawSftpSession>>,
    reopened: bool,
}

/// Why a listing through the listing session failed.
struct RawFailure {
    reason: String,
    /// The channel broke (no status answer from the server).
    channel: bool,
}

impl Lister {
    /// A lister for a connection.
    ///
    /// @param listing the listing session, or None when the server refused it.
    /// @param destination the destination's SSH session, to open the listing session again.
    /// @param first the first session.
    /// @return the lister.
    pub fn new(
        listing: Option<Arc<RawSftpSession>>,
        destination: Option<Arc<Handle<Client>>>,
        first: Arc<SftpSession>,
    ) -> Lister {
        Lister {
            slot: Arc::new(Mutex::new(ListingSlot {
                session: listing,
                reopened: false,
            })),
            destination,
            first,
        }
    }

    /// Locks the slot, also after a panic elsewhere.
    ///
    /// @return the guard.
    fn slot(&self) -> MutexGuard<'_, ListingSlot> {
        match self.slot.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// The listing session in use.
    ///
    /// @return it, or None when the first session lists.
    pub fn listing_session(&self) -> Option<Arc<RawSftpSession>> {
        self.slot().session.clone()
    }

    /// Lists a folder.
    ///
    /// @param folder the folder path.
    /// @return the entries without `.` and `..`, or the reason as a sentence.
    pub async fn list(&self, folder: &str) -> Result<Vec<Entry>, String> {
        let Some(raw) = self.listing_session() else {
            return list(&self.first, folder).await;
        };
        match list_raw(&raw, folder).await {
            Ok(entries) => return Ok(entries),
            Err(failure) if !failure.channel => return Err(failure.reason),
            Err(_) => {}
        }
        // Open it again once; another listing may have replaced it meanwhile.
        let reopen = {
            let mut slot = self.slot();
            match slot.session.as_ref() {
                Some(current) if Arc::ptr_eq(current, &raw) => {
                    if slot.reopened {
                        slot.session = None;
                        false
                    } else {
                        slot.reopened = true;
                        true
                    }
                }
                _ => false,
            }
        };
        if reopen && let Some(destination) = self.destination.as_ref() {
            let opened = crate::ssh::connect::open_listing(destination)
                .await
                .map(Arc::new);
            self.slot().session.clone_from(&opened);
            if let Some(opened) = opened {
                return list_raw(&opened, folder)
                    .await
                    .map_err(|failure| failure.reason);
            }
        }
        match self.listing_session() {
            Some(other) if !Arc::ptr_eq(&other, &raw) => list_raw(&other, folder)
                .await
                .map_err(|failure| failure.reason),
            _ => list(&self.first, folder).await,
        }
    }
}

/// Joins a folder and a name with `/`.
///
/// @param folder the folder, `/` for the root.
/// @param name the name.
/// @return the path.
pub fn join(folder: &str, name: &str) -> String {
    if folder.ends_with('/') {
        format!("{folder}{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// Makes a listing entry from its name and attributes: kind, size, time, permission bits and
/// the uid and gid numbers (no names; those come from the long name).
///
/// @param name the entry name.
/// @param attributes its attributes as the server sent them.
/// @return the entry.
pub fn entry_of(name: &str, attributes: &FileAttributes) -> Entry {
    let modified = attributes.mtime.map(i64::from);
    let mut entry = if attributes.is_symlink() {
        Entry::new(name, EntryKind::Symlink, 0, modified)
    } else if attributes.is_dir() {
        Entry::new(name, EntryKind::Folder, 0, modified)
    } else {
        Entry::new(
            name,
            EntryKind::File,
            attributes.size.unwrap_or(0),
            modified,
        )
    };
    entry.permissions = attributes.permissions.map(|bits| bits & MODE_BITS);
    entry.uid = attributes.uid;
    entry.gid = attributes.gid;
    entry
}

/// Lists a folder through the listing session: `opendir`, `readdir` until the end, `close`,
/// plus `readlink` and `stat` for each symlink only. Owner and group names are read from each
/// entry's long name.
///
/// @param raw the listing session.
/// @param folder the folder path.
/// @return the entries without `.` and `..`, or why not.
async fn list_raw(raw: &RawSftpSession, folder: &str) -> Result<Vec<Entry>, RawFailure> {
    let handle = raw.opendir(folder).await.map_err(raw_failure)?.handle;
    let mut files = Vec::new();
    loop {
        match raw.readdir(handle.clone()).await {
            Ok(name) => files.extend(name.files),
            Err(Error::Status(status)) if status.status_code == StatusCode::Eof => break,
            Err(error) => {
                let _ = raw.close(handle).await;
                return Err(raw_failure(error));
            }
        }
    }
    // The listing is complete; a failed close changes nothing for the pane.
    let _ = raw.close(handle).await;
    let mut entries = Vec::new();
    for file in files {
        if file.filename == "." || file.filename == ".." {
            continue;
        }
        let mut entry = entry_of(&file.filename, &file.attrs);
        let names = parse_long_name(&file.longname);
        entry.owner = names.owner;
        entry.group = names.group;
        if entry.kind == EntryKind::Symlink {
            let path = join(folder, &file.filename);
            entry.link_target = raw
                .readlink(path.as_str())
                .await
                .ok()
                .and_then(|name| name.files.into_iter().next())
                .map(|target| target.filename);
            entry.link_to_folder = raw
                .stat(path.as_str())
                .await
                .is_ok_and(|target| target.attrs.is_dir());
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// Lists a folder: one `read_dir`, plus `read_link` and `metadata` for each symlink only. The
/// entries get uid and gid numbers but no names (`SftpSession` drops the long names).
///
/// @param sftp the session.
/// @param folder the folder path.
/// @return the entries without `.` and `..`, or the reason as a sentence.
pub async fn list(sftp: &SftpSession, folder: &str) -> Result<Vec<Entry>, String> {
    let read = sftp.read_dir(folder).await.map_err(|error| text(&error))?;
    let mut entries = Vec::new();
    for item in read {
        let name = item.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let mut entry = entry_of(&name, &item.metadata());
        if entry.kind == EntryKind::Symlink {
            let path = join(folder, &name);
            entry.link_target = sftp.read_link(path.as_str()).await.ok();
            entry.link_to_folder = sftp
                .metadata(path.as_str())
                .await
                .is_ok_and(|target| target.is_dir());
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// Makes a folder.
///
/// @param sftp the session.
/// @param path the new folder.
/// @return the reason as a sentence when it failed.
pub async fn create_folder(sftp: &SftpSession, path: &str) -> Result<(), String> {
    sftp.create_dir(path).await.map_err(|error| text(&error))
}

/// Renames an entry, never over an existing one.
///
/// @param sftp the session.
/// @param from the current path.
/// @param to the new path.
/// @return the reason as a sentence when it failed.
pub async fn rename(sftp: &SftpSession, from: &str, to: &str) -> Result<(), String> {
    match sftp.symlink_metadata(to).await {
        Ok(_) => return Err("A file or folder with that name already exists.".to_owned()),
        Err(Error::Status(status)) if status.status_code == StatusCode::NoSuchFile => {}
        Err(error) => return Err(text(&error)),
    }
    sftp.rename(from, to).await.map_err(|error| text(&error))
}

/// Deletes an entry for good: a folder with everything in it, a symlink as a link (never
/// followed).
///
/// @param sftp the session.
/// @param path the entry.
/// @return the reason as a sentence when it failed.
pub async fn delete(sftp: &SftpSession, path: &str) -> Result<(), String> {
    let attributes = sftp
        .symlink_metadata(path)
        .await
        .map_err(|error| text(&error))?;
    if !attributes.is_dir() || attributes.is_symlink() {
        return sftp.remove_file(path).await.map_err(|error| text(&error));
    }
    // Depth first without recursion in async code: folders are emptied, then removed in
    // reverse order of finding.
    let mut folders = vec![path.to_owned()];
    let mut index = 0;
    while let Some(folder) = folders.get(index).cloned() {
        index += 1;
        let read = sftp
            .read_dir(folder.as_str())
            .await
            .map_err(|error| text(&error))?;
        for item in read {
            let name = item.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let child = join(&folder, &name);
            let attributes = item.metadata();
            if attributes.is_dir() && !attributes.is_symlink() {
                folders.push(child);
            } else {
                sftp.remove_file(child.as_str())
                    .await
                    .map_err(|error| text(&error))?;
            }
        }
    }
    for folder in folders.iter().rev() {
        sftp.remove_dir(folder.as_str())
            .await
            .map_err(|error| text(&error))?;
    }
    Ok(())
}

/// The sentence for an SFTP error.
///
/// @param error the error.
/// @return the sentence.
fn text(error: &Error) -> String {
    errors::sftp_text(error)
}

/// Tells a status answer of the server, or a request that timed out (an error for that listing
/// only), from a broken listing channel.
///
/// @param error the error of a listing request.
/// @return the failure.
fn raw_failure(error: Error) -> RawFailure {
    RawFailure {
        reason: text(&error),
        channel: !matches!(error, Error::Status(_) | Error::Timeout),
    }
}

#[cfg(test)]
mod tests {
    use russh_sftp::client::error::Error;

    use super::raw_failure;

    #[test]
    fn only_a_broken_channel_counts_as_one() {
        let timed_out = raw_failure(Error::Timeout);
        assert!(!timed_out.channel);
        assert_eq!(timed_out.reason, crate::errors::TIMED_OUT);
        assert!(raw_failure(Error::UnexpectedBehavior("session closed".to_owned())).channel);
    }
}
