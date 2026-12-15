//! Folders and files on the server through SFTP (docs/spec.md, "Remote pane" and "File
//! operations"): listing, New folder, Rename and recursive Delete.
//!
//! The pane lists through the window's listing session (a `RawSftpSession` on an SFTP channel of
//! its own), which keeps each entry's long name, so the owner and group names can be shown
//! (Milestone 9, "Permissions and Owner columns"). When the server refused that channel the
//! first session lists, and the Owner column shows uid numbers.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use russh::client::Handle;

use russh_sftp::client::error::Error;
use russh_sftp::client::{RawSftpSession, SftpSession};
use russh_sftp::protocol::{FileAttributes, StatusCode};

use super::in_flight::{REMOTE_REQUESTS, all_in_order};
use super::permissions::{MODE_BITS, parse_long_name};
use crate::entry::{Entry, EntryKind};
use crate::errors;
use crate::ssh::connect::Client;

/// The most links a listing looks up at a time (two requests each).
const LINKS_IN_FLIGHT: usize = REMOTE_REQUESTS / 2;

/// What listings, walks and the folder steps of a transfer need from the server: the SFTP
/// session in the app, a fake tree in tests. Failures come as sentences
/// ([`errors::sftp_text`]).
pub trait RemoteFs: Sync {
    /// The attributes of a path, following a link (`stat`).
    ///
    /// @param path the path.
    /// @return the attributes, or the reason.
    fn stat(&self, path: &str) -> impl Future<Output = Result<FileAttributes, String>> + Send;

    /// Reads a folder (one `read_dir`: open, read until the end, close).
    ///
    /// @param path the folder.
    /// @return each entry's name and own attributes in the server's order (`.` and `..`
    ///   included when the server sends them), or the reason.
    fn read_folder(
        &self,
        path: &str,
    ) -> impl Future<Output = Result<Vec<(String, FileAttributes)>, String>> + Send;

    /// Reads where a link points (`readlink`).
    ///
    /// @param path the link.
    /// @return the target as stored in the link, or the reason.
    fn read_link(&self, path: &str) -> impl Future<Output = Result<String, String>> + Send;

    /// Makes a folder (`mkdir`).
    ///
    /// @param path the new folder.
    /// @return the reason when it failed.
    fn make_folder(&self, path: &str) -> impl Future<Output = Result<(), String>> + Send;

    /// Sets attributes of a path (`setstat`).
    ///
    /// @param path the path.
    /// @param attributes the attributes to set.
    /// @return the reason when it failed.
    fn set_attributes(
        &self,
        path: &str,
        attributes: FileAttributes,
    ) -> impl Future<Output = Result<(), String>> + Send;

    /// The attributes of a path itself, a link not followed (`lstat`).
    ///
    /// @param path the path.
    /// @return the attributes, or the reason.
    fn lstat(&self, path: &str) -> impl Future<Output = Result<FileAttributes, String>> + Send;

    /// Removes a file, a link (never followed) or another entry that is not a folder
    /// (`remove`).
    ///
    /// @param path the entry.
    /// @return the reason when it failed ([`errors::NOT_FOUND`] when it is not there).
    fn remove_file(&self, path: &str) -> impl Future<Output = Result<(), String>> + Send;

    /// Removes an empty folder (`rmdir`).
    ///
    /// @param path the folder.
    /// @return the reason when it failed ([`errors::NOT_FOUND`] when it is not there).
    fn remove_folder(&self, path: &str) -> impl Future<Output = Result<(), String>> + Send;

    /// The real path of a path, every link in it followed (`realpath`).
    ///
    /// @param path the path.
    /// @return the absolute real path, or the reason.
    fn real_path(&self, path: &str) -> impl Future<Output = Result<String, String>> + Send;
}

impl RemoteFs for SftpSession {
    async fn stat(&self, path: &str) -> Result<FileAttributes, String> {
        self.metadata(path).await.map_err(|error| text(&error))
    }

    async fn read_folder(&self, path: &str) -> Result<Vec<(String, FileAttributes)>, String> {
        let read = self.read_dir(path).await.map_err(|error| text(&error))?;
        Ok(read
            .map(|item| (item.file_name(), item.metadata()))
            .collect())
    }

    async fn read_link(&self, path: &str) -> Result<String, String> {
        SftpSession::read_link(self, path)
            .await
            .map_err(|error| text(&error))
    }

    async fn make_folder(&self, path: &str) -> Result<(), String> {
        self.create_dir(path).await.map_err(|error| text(&error))
    }

    async fn set_attributes(&self, path: &str, attributes: FileAttributes) -> Result<(), String> {
        self.set_metadata(path, attributes)
            .await
            .map_err(|error| text(&error))
    }

    async fn lstat(&self, path: &str) -> Result<FileAttributes, String> {
        self.symlink_metadata(path)
            .await
            .map_err(|error| text(&error))
    }

    async fn remove_file(&self, path: &str) -> Result<(), String> {
        SftpSession::remove_file(self, path)
            .await
            .map_err(|error| text(&error))
    }

    async fn remove_folder(&self, path: &str) -> Result<(), String> {
        self.remove_dir(path).await.map_err(|error| text(&error))
    }

    async fn real_path(&self, path: &str) -> Result<String, String> {
        self.canonicalize(path).await.map_err(|error| text(&error))
    }
}

/// A shared session works as the session itself.
impl<Inner: RemoteFs + Send> RemoteFs for Arc<Inner> {
    fn stat(&self, path: &str) -> impl Future<Output = Result<FileAttributes, String>> + Send {
        self.as_ref().stat(path)
    }

    fn read_folder(
        &self,
        path: &str,
    ) -> impl Future<Output = Result<Vec<(String, FileAttributes)>, String>> + Send {
        self.as_ref().read_folder(path)
    }

    fn read_link(&self, path: &str) -> impl Future<Output = Result<String, String>> + Send {
        self.as_ref().read_link(path)
    }

    fn make_folder(&self, path: &str) -> impl Future<Output = Result<(), String>> + Send {
        self.as_ref().make_folder(path)
    }

    fn set_attributes(
        &self,
        path: &str,
        attributes: FileAttributes,
    ) -> impl Future<Output = Result<(), String>> + Send {
        self.as_ref().set_attributes(path, attributes)
    }

    fn lstat(&self, path: &str) -> impl Future<Output = Result<FileAttributes, String>> + Send {
        self.as_ref().lstat(path)
    }

    fn remove_file(&self, path: &str) -> impl Future<Output = Result<(), String>> + Send {
        self.as_ref().remove_file(path)
    }

    fn remove_folder(&self, path: &str) -> impl Future<Output = Result<(), String>> + Send {
        self.as_ref().remove_folder(path)
    }

    fn real_path(&self, path: &str) -> impl Future<Output = Result<String, String>> + Send {
        self.as_ref().real_path(path)
    }
}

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
            return list(self.first.as_ref(), folder).await;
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
            _ => list(self.first.as_ref(), folder).await,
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
        entries.push(entry);
    }
    let links = link_paths(&entries, folder);
    let looked = all_in_order(paths_of(&links), LINKS_IN_FLIGHT, |path: String| {
        look_up_raw_link(raw, path)
    })
    .await;
    fill_links(&mut entries, &links, looked);
    Ok(entries)
}

/// Where a link leads, through the listing session: `readlink` and `stat` sent together.
///
/// @param raw the listing session.
/// @param path the link.
/// @return (its target, when it could be read; whether it leads to a folder).
async fn look_up_raw_link(raw: &RawSftpSession, path: String) -> (Option<String>, bool) {
    let (target, attributes) = tokio::join!(raw.readlink(path.as_str()), raw.stat(path.as_str()));
    (
        target
            .ok()
            .and_then(|name| name.files.into_iter().next())
            .map(|target| target.filename),
        attributes.is_ok_and(|target| target.attrs.is_dir()),
    )
}

/// The links of a listing.
///
/// @param entries the listing.
/// @param folder the listed folder.
/// @return (index in the listing, full path) of each link.
fn link_paths(entries: &[Entry], folder: &str) -> Vec<(usize, String)> {
    entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.kind == EntryKind::Symlink)
        .map(|(index, entry)| (index, join(folder, &entry.name)))
        .collect()
}

/// The paths of a listing's links.
///
/// @param links (index in the listing, path) of each link.
/// @return the paths, in the same order.
fn paths_of(links: &[(usize, String)]) -> Vec<String> {
    links.iter().map(|(_, path)| path.clone()).collect()
}

/// Gives the links of a listing what their lookups found.
///
/// @param entries the listing.
/// @param links (index in the listing, path) of each link.
/// @param looked (target, leads to a folder) of each link, in the same order.
fn fill_links(
    entries: &mut [Entry],
    links: &[(usize, String)],
    looked: Vec<(Option<String>, bool)>,
) {
    for ((index, _), (target, to_folder)) in links.iter().zip(looked) {
        if let Some(entry) = entries.get_mut(*index) {
            entry.link_target = target;
            entry.link_to_folder = to_folder;
        }
    }
}

/// Lists a folder: one `read_dir`, plus `read_link` and `metadata` for each symlink only, the
/// links looked up together. The entries get uid and gid numbers but no names (`SftpSession`
/// drops the long names).
///
/// @param sftp the session.
/// @param folder the folder path.
/// @return the entries without `.` and `..`, or the reason as a sentence.
pub async fn list<S: RemoteFs>(sftp: &S, folder: &str) -> Result<Vec<Entry>, String> {
    let items = sftp.read_folder(folder).await?;
    Ok(with_links(sftp, folder, items, true).await)
}

/// Lists a folder for a transfer, which needs only to know whether a link leads to a folder:
/// as [`list`], but without `read_link` (the entries have no link target). The folder is read
/// as with [`read_folder_to_end`], so a transfer that stops leaves no folder handle open.
///
/// @param sftp the session.
/// @param folder the folder path.
/// @return the entries without `.` and `..`, or the reason as a sentence.
pub async fn list_kinds<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    folder: &str,
) -> Result<Vec<Entry>, String> {
    let items = read_folder_to_end(sftp, folder).await?;
    Ok(with_links(sftp.as_ref(), folder, items, false).await)
}

/// The sentence when a folder read ended without an answer.
const READ_STOPPED: &str = "The folder could not be read.";

/// Reads a folder in a task of its own: when the caller stops waiting (a stopped Checking or
/// batch), the read still runs to its end, so the folder handle it opened is closed.
///
/// @param sftp the session.
/// @param folder the folder path.
/// @return the names and own attributes as [`RemoteFs::read_folder`] gives them, or the
///   reason.
pub async fn read_folder_to_end<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    folder: &str,
) -> Result<Vec<(String, FileAttributes)>, String> {
    let sftp = Arc::clone(sftp);
    let folder = folder.to_owned();
    tokio::spawn(async move { sftp.as_ref().read_folder(&folder).await })
        .await
        .unwrap_or_else(|_| Err(READ_STOPPED.to_owned()))
}

/// Makes the entries of a read folder and looks up up to [`LINKS_IN_FLIGHT`] links at a time.
///
/// @param sftp the session.
/// @param folder the folder path.
/// @param items the names and attributes the server sent.
/// @param targets read each link's target too.
/// @return the entries without `.` and `..`.
async fn with_links<S: RemoteFs>(
    sftp: &S,
    folder: &str,
    items: Vec<(String, FileAttributes)>,
    targets: bool,
) -> Vec<Entry> {
    let mut entries: Vec<Entry> = items
        .into_iter()
        .filter(|(name, _)| name != "." && name != "..")
        .map(|(name, attributes)| entry_of(&name, &attributes))
        .collect();
    let links = link_paths(&entries, folder);
    let looked = all_in_order(paths_of(&links), LINKS_IN_FLIGHT, |path: String| {
        look_up_link(sftp, path, targets)
    })
    .await;
    fill_links(&mut entries, &links, looked);
    entries
}

/// Where a link leads: `read_link` (when asked) and `metadata` sent together.
///
/// @param sftp the session.
/// @param path the link.
/// @param target read the link's target too.
/// @return (its target, when read; whether it leads to a folder).
async fn look_up_link<S: RemoteFs>(sftp: &S, path: String, target: bool) -> (Option<String>, bool) {
    let leads_to_folder = async { sftp.stat(&path).await.is_ok_and(|found| found.is_dir()) };
    if target {
        let (target, to_folder) = tokio::join!(sftp.read_link(&path), leads_to_folder);
        (target.ok(), to_folder)
    } else {
        (None, leads_to_folder.await)
    }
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
    rename_entry(sftp, from, to)
        .await
        .map_err(|error| error.reason)
}

/// Why a rename failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameError {
    /// The reason as a sentence.
    pub reason: String,
    /// The server answered with its generic failure (most often: another file system), which
    /// a paste of a cut hands to `mv` (docs/spec.md, Milestone 13, "Server copy and move").
    pub generic: bool,
}

impl RenameError {
    /// The error of a failed SFTP request.
    ///
    /// @param error the error.
    /// @return its sentence, and whether it is the generic failure.
    pub fn of(error: &Error) -> RenameError {
        RenameError {
            reason: text(error),
            generic: matches!(error, Error::Status(status) if status.status_code == StatusCode::Failure),
        }
    }
}

/// Renames an entry, never over an existing one, and tells the generic failure apart.
///
/// @param sftp the session.
/// @param from the current path.
/// @param to the new path.
/// @return why it failed, if it did.
pub async fn rename_entry(sftp: &SftpSession, from: &str, to: &str) -> Result<(), RenameError> {
    match sftp.symlink_metadata(to).await {
        Ok(_) => {
            return Err(RenameError {
                reason: "A file or folder with that name already exists.".to_owned(),
                generic: false,
            });
        }
        Err(Error::Status(status)) if status.status_code == StatusCode::NoSuchFile => {}
        Err(error) => return Err(RenameError::of(&error)),
    }
    sftp.rename(from, to)
        .await
        .map_err(|error| RenameError::of(&error))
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

    use super::{list, list_kinds, raw_failure};
    use crate::entry::EntryKind;
    use crate::sftp::fake_fs::{FakeFs, MISSING};
    use crate::sftp::in_flight::REMOTE_REQUESTS;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    /// A folder with a file, a folder, and links to a folder, to a file and to nothing.
    fn tree() -> FakeFs {
        FakeFs::default()
            .folder("/srv", 1)
            .file("/srv/a.txt", 3)
            .folder("/srv/b", 2)
            .link("/srv/to-b", "/srv/b")
            .link("/srv/to-a", "/srv/a.txt")
            .link("/srv/broken", "/srv/gone")
    }

    #[test]
    fn a_listing_looks_up_its_links_and_keeps_the_server_order() {
        let tree = tree();
        let entries = runtime().block_on(list(&tree, "/srv")).unwrap();
        let shown: Vec<(&str, EntryKind, Option<&str>, bool)> = entries
            .iter()
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.kind,
                    entry.link_target.as_deref(),
                    entry.link_to_folder,
                )
            })
            .collect();
        // The fake sends names in reverse order; the listing keeps it.
        assert_eq!(
            shown,
            [
                ("to-b", EntryKind::Symlink, Some("/srv/b"), true),
                ("to-a", EntryKind::Symlink, Some("/srv/a.txt"), false),
                ("broken", EntryKind::Symlink, Some("/srv/gone"), false),
                ("b", EntryKind::Folder, None, false),
                ("a.txt", EntryKind::File, None, false),
            ]
        );
        assert_eq!(
            runtime().block_on(list(&tree, "/gone")),
            Err(MISSING.to_owned())
        );
    }

    #[test]
    fn a_listing_for_a_transfer_does_not_read_link_targets() {
        let tree = std::sync::Arc::new(tree());
        let entries = runtime().block_on(list_kinds(&tree, "/srv")).unwrap();
        let to_b = entries.iter().find(|entry| entry.name == "to-b").unwrap();
        assert!(to_b.link_to_folder);
        assert_eq!(to_b.link_target, None);
        assert!(
            tree.requests()
                .iter()
                .all(|request| !request.starts_with("readlink")),
            "{:?}",
            tree.requests()
        );
    }

    #[test]
    fn many_links_are_looked_up_together() {
        let mut tree = FakeFs::default().folder("/l", 1).file("/l/t.txt", 1);
        for index in 0..30 {
            tree = tree.link(&format!("/l/link{index:02}"), "/l/t.txt");
        }
        let entries = runtime().block_on(list(&tree, "/l")).unwrap();
        assert_eq!(entries.len(), 31);
        assert!(
            entries
                .iter()
                .filter(|entry| entry.kind == EntryKind::Symlink)
                .all(|entry| entry.link_target.as_deref() == Some("/l/t.txt"))
        );
        let most = tree.most_in_flight();
        assert!(most > 1 && most <= REMOTE_REQUESTS, "{most}");
    }

    #[test]
    fn only_a_broken_channel_counts_as_one() {
        let timed_out = raw_failure(Error::Timeout);
        assert!(!timed_out.channel);
        assert_eq!(timed_out.reason, crate::errors::TIMED_OUT);
        assert!(raw_failure(Error::UnexpectedBehavior("session closed".to_owned())).channel);
    }
}
