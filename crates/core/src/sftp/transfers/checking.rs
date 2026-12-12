//! Checking a queue row before it starts (docs/spec.md, Milestone 7, "Checking"): walking the
//! sources and listing the destination folders the tree merges into.

use std::collections::{HashMap, HashSet};

use russh_sftp::client::SftpSession;

use super::Checked;
use crate::entry::{Entry, EntryKind};
use crate::sftp::Folder;
use crate::transfer::Direction;
use crate::transfer::conflict::{self, DestEntry};
use crate::transfer::queue::RowRequest;
use crate::transfer::walk::{self, WalkEntry, WalkKind, Walked};

/// Checking: walks the row's sources and lists each destination folder that already exists
/// (one listing per folder).
///
/// @param sftp the window's first session.
/// @param request the row.
/// @return the planned files and folders, or why the destination could not be listed.
pub(super) async fn check(sftp: &SftpSession, request: RowRequest) -> Result<Checked, String> {
    let direction = request.direction;
    let walked = match direction {
        Direction::Upload => {
            let sources = request.sources.clone();
            tokio::task::spawn_blocking(move || {
                let mut all = Walked::default();
                for source in sources {
                    let one = walk::walk_local(std::path::Path::new(&source));
                    all.entries.extend(one.entries);
                    all.skipped.extend(one.skipped);
                }
                all
            })
            .await
            .map_err(|_| "The folder could not be read.".to_owned())?
        }
        Direction::Download => {
            let mut all = Walked::default();
            for source in &request.sources {
                let one = walk::walk_remote(sftp, source).await;
                all.entries.extend(one.entries);
                all.skipped.extend(one.skipped);
            }
            all
        }
    };
    let folder = walked
        .entries
        .first()
        .is_some_and(|entry| matches!(entry.kind, WalkKind::Folder { .. }));
    let listings = list_destination(sftp, &request, &walked.entries).await?;
    Ok(Checked {
        planned: conflict::plan(&walked.entries, &listings, direction),
        skipped: walked.skipped,
        folder,
    })
}

/// Lists the destination folder and every folder under it that the source tree merges into.
///
/// @param sftp the window's first session.
/// @param request the row.
/// @param entries the source tree.
/// @return the listings by relative path, or why the destination itself could not be listed.
async fn list_destination(
    sftp: &SftpSession,
    request: &RowRequest,
    entries: &[WalkEntry],
) -> Result<HashMap<Vec<String>, Vec<DestEntry>>, String> {
    let mut listings = HashMap::new();
    // The folder names of each listing, compared in any case for a download, so a source
    // folder finds its match without comparing it with every entry.
    let mut folders: HashMap<Vec<String>, HashSet<String>> = HashMap::new();
    let direction = request.direction;
    let root = list_one(sftp, direction, request.destination.clone()).await?;
    folders.insert(Vec::new(), folder_names(&root, direction));
    listings.insert(Vec::new(), root);
    for entry in entries {
        if !matches!(entry.kind, WalkKind::Folder { .. }) {
            continue;
        }
        let Some((name, parent)) = entry.relative.split_last() else {
            continue;
        };
        let merges = folders
            .get(parent)
            .is_some_and(|names| names.contains(&name_key(name, direction)));
        if !merges {
            continue;
        }
        let mut folder = request.destination.clone();
        folder.parts.extend(entry.relative.iter().cloned());
        if let Ok(list) = list_one(sftp, direction, folder).await {
            folders.insert(entry.relative.clone(), folder_names(&list, direction));
            listings.insert(entry.relative.clone(), list);
        }
    }
    Ok(listings)
}

/// The names of the folders in a destination listing, in their compared form.
///
/// @param list the listing.
/// @param direction a download compares names in any case (Windows).
/// @return the names.
fn folder_names(list: &[DestEntry], direction: Direction) -> HashSet<String> {
    list.iter()
        .filter(|entry| entry.folder)
        .map(|entry| name_key(&entry.name, direction))
        .collect()
}

/// The compared form of a destination name: as is for an upload, lower case for a download.
///
/// @param name the name.
/// @param direction the row's direction.
/// @return the key.
fn name_key(name: &str, direction: Direction) -> String {
    match direction {
        Direction::Upload => name.to_owned(),
        Direction::Download => name.to_lowercase(),
    }
}

/// Lists one destination folder.
///
/// @param sftp the window's first session.
/// @param direction an upload lists the server, a download this PC.
/// @param folder the folder.
/// @return its entries, or the reason.
async fn list_one(
    sftp: &SftpSession,
    direction: Direction,
    folder: Folder,
) -> Result<Vec<DestEntry>, String> {
    let entries: Vec<Entry> = match direction {
        Direction::Upload => crate::sftp::remote::list(sftp, &folder.text()).await?,
        Direction::Download => {
            tokio::task::spawn_blocking(move || crate::local::list(&folder.local_path()))
                .await
                .map_err(|_| "The folder could not be read.".to_owned())??
        }
    };
    Ok(entries.into_iter().map(dest_entry).collect())
}

/// A listed entry as a destination entry.
///
/// @param entry the entry.
/// @return the destination entry (size 0 for anything but a file).
pub(super) fn dest_entry(entry: Entry) -> DestEntry {
    DestEntry {
        folder: entry.opens_as_folder(),
        permissions: entry.permissions,
        size: if entry.kind == EntryKind::File {
            entry.size
        } else {
            0
        },
        modified: entry.modified,
        name: entry.name,
    }
}

#[cfg(test)]
mod tests {
    use super::folder_names;
    use crate::transfer::Direction;
    use crate::transfer::conflict::DestEntry;

    fn entry(name: &str, folder: bool) -> DestEntry {
        DestEntry {
            name: name.to_owned(),
            folder,
            size: 0,
            modified: None,
            permissions: None,
        }
    }

    #[test]
    fn folder_names_hold_only_folders_and_ignore_case_for_downloads() {
        let list = [entry("Photos", true), entry("notes.txt", false)];
        let download = folder_names(&list, Direction::Download);
        assert!(download.contains("photos"));
        assert!(!download.contains("notes.txt"));
        let upload = folder_names(&list, Direction::Upload);
        assert!(upload.contains("Photos"));
        assert!(!upload.contains("photos"));
    }
}
