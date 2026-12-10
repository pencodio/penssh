//! Folders and files on the server through SFTP (docs/spec.md, "Remote pane" and "File
//! operations"): listing, New folder, Rename and recursive Delete.

use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error;
use russh_sftp::protocol::StatusCode;

use crate::entry::{Entry, EntryKind};
use crate::errors;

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

/// Lists a folder: one `read_dir`, plus `read_link` and `metadata` for each symlink only.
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
        let attributes = item.metadata();
        let modified = attributes.mtime.map(i64::from);
        let mut entry = if attributes.is_symlink() {
            Entry::new(&name, EntryKind::Symlink, 0, modified)
        } else if attributes.is_dir() {
            Entry::new(&name, EntryKind::Folder, 0, modified)
        } else {
            Entry::new(
                &name,
                EntryKind::File,
                attributes.size.unwrap_or(0),
                modified,
            )
        };
        entry.permissions = attributes.permissions.map(|bits| bits & 0o7777);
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
