//! Checking a queue row before it starts (docs/spec.md, Milestone 7, "Checking"): walking the
//! sources and listing the destination folders the tree merges into.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use super::Checked;
use crate::entry::{Entry, EntryKind};
use crate::sftp::Folder;
use crate::sftp::in_flight::{InFlight, REMOTE_REQUESTS};
use crate::sftp::remote::RemoteFs;
use crate::transfer::Direction;
use crate::transfer::conflict::{self, DestEntry};
use crate::transfer::queue::RowRequest;
use crate::transfer::walk::{self, WalkEntry, WalkKind, Walked};

/// Checking: walks the row's sources and lists each destination folder that already exists
/// (one listing per folder, several at a time).
///
/// @param sftp the window's first session.
/// @param request the row.
/// @param found counts the files found while the sources are walked.
/// @return the planned files and folders, or why the destination could not be listed.
pub(super) async fn check<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    request: RowRequest,
    found: Arc<AtomicUsize>,
) -> Result<Checked, String> {
    let direction = request.direction;
    let walked = match direction {
        Direction::Upload => {
            let sources = request.sources.clone();
            tokio::task::spawn_blocking(move || {
                let mut all = Walked::default();
                for source in sources {
                    let one = walk::walk_local_counted(std::path::Path::new(&source), &found);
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
                let one = walk::walk_remote_counted(sftp, source, &found).await;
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

/// Lists the destination folder and every folder under it that the source tree merges into,
/// up to [`REMOTE_REQUESTS`] folders at a time: a folder is listed once its parent's listing
/// shows it.
///
/// @param sftp the window's first session.
/// @param request the row.
/// @param entries the source tree.
/// @return the listings by relative path, or why the destination itself could not be listed.
async fn list_destination<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    request: &RowRequest,
    entries: &[WalkEntry],
) -> Result<HashMap<Vec<String>, Vec<DestEntry>>, String> {
    let direction = request.direction;
    let root = list_one(sftp, direction, request.destination.clone()).await?;
    // The source folders by the folder they are in, each once.
    let mut inside: HashMap<&[String], Vec<&[String]>> = HashMap::new();
    let mut seen: HashSet<&[String]> = HashSet::new();
    for entry in entries {
        if !matches!(entry.kind, WalkKind::Folder { .. }) {
            continue;
        }
        if let Some((_, parent)) = entry.relative.split_last()
            && seen.insert(entry.relative.as_slice())
        {
            inside
                .entry(parent)
                .or_default()
                .push(entry.relative.as_slice());
        }
    }
    let mut listings = HashMap::new();
    let mut in_flight = InFlight::new(REMOTE_REQUESTS, |(relative, folder)| {
        list_merged(sftp, direction, relative, folder)
    });
    let mut listed = vec![(Vec::new(), root)];
    loop {
        for (relative, list) in listed.drain(..) {
            // The folder names of this listing, compared in any case for a download, so a
            // source folder finds its match without comparing it with every entry.
            let names = folder_names(&list, direction);
            let children = inside.get(relative.as_slice()).into_iter().flatten();
            for child in children {
                let merges = child
                    .last()
                    .is_some_and(|name| names.contains(&name_key(name, direction)));
                if merges {
                    let mut folder = request.destination.clone();
                    folder.parts.extend(child.iter().cloned());
                    in_flight.push((child.to_vec(), folder));
                }
            }
            listings.insert(relative, list);
        }
        match in_flight.next().await {
            Some((relative, Ok(list))) => listed.push((relative, list)),
            // A folder that cannot be listed is left out, and so is what is under it.
            Some((_, Err(_))) => {}
            None => break,
        }
    }
    Ok(listings)
}

/// Lists one destination folder the source tree merges into.
///
/// @param sftp the window's first session.
/// @param direction an upload lists the server, a download this PC.
/// @param relative its path below the destination.
/// @param folder the folder.
/// @return (its relative path, its entries or the reason).
async fn list_merged<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    direction: Direction,
    relative: Vec<String>,
    folder: Folder,
) -> (Vec<String>, Result<Vec<DestEntry>, String>) {
    (relative, list_one(sftp, direction, folder).await)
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
async fn list_one<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    direction: Direction,
    folder: Folder,
) -> Result<Vec<DestEntry>, String> {
    let entries: Vec<Entry> = match direction {
        Direction::Upload => crate::sftp::remote::list_kinds(sftp, &folder.text()).await?,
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
    use super::{folder_names, list_destination};
    use crate::sftp::Folder;
    use crate::sftp::fake_fs::FakeFs;
    use crate::transfer::Direction;
    use crate::transfer::conflict::DestEntry;
    use crate::transfer::queue::{RowLabel, RowRequest};
    use crate::transfer::walk::{WalkEntry, WalkKind};

    /// A walked folder.
    fn walked_folder(path: &str) -> WalkEntry {
        WalkEntry {
            relative: path.split('/').map(str::to_owned).collect(),
            kind: WalkKind::Folder { modified: None },
        }
    }

    #[test]
    fn the_destination_folders_the_tree_merges_into_are_listed_once_each() {
        let tree = std::sync::Arc::new(
            FakeFs::default()
                .folder("/dst", 1)
                .file("/dst/notes.txt", 1)
                .folder("/dst/Photos", 1)
                .folder("/dst/Photos/2024", 1)
                .folder("/dst/Photos/2024/x", 1)
                .folder("/dst/Photos/2025", 1)
                .folder("/dst/Locked", 1)
                .failing("/dst/Locked")
                .folder("/dst/Locked/in", 1),
        );
        let request = RowRequest {
            direction: Direction::Upload,
            sources: vec![r"D:\Photos".to_owned()],
            destination: Folder::remote(vec!["dst".to_owned()]),
            label: RowLabel::One {
                name: "Photos".to_owned(),
                folder: true,
            },
            remove_sources: false,
        };
        let entries = [
            walked_folder("Photos"),
            walked_folder("Photos/2024"),
            walked_folder("Photos/2024/x"),
            walked_folder("Photos/new"),
            walked_folder("Photos/new/deeper"),
            walked_folder("Locked"),
            walked_folder("Locked/in"),
            walked_folder("notes.txt"),
        ];
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let listings = runtime
            .block_on(list_destination(&tree, &request, &entries))
            .unwrap();
        let mut listed: Vec<String> = listings.keys().map(|relative| relative.join("/")).collect();
        listed.sort();
        assert_eq!(listed, ["", "Photos", "Photos/2024", "Photos/2024/x"]);
        let photos = &listings[&vec!["Photos".to_owned()]];
        let mut names: Vec<&str> = photos.iter().map(|entry| entry.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["2024", "2025"]);
        let mut reads: Vec<String> = tree
            .requests()
            .into_iter()
            .filter(|request| request.starts_with("read "))
            .collect();
        reads.sort();
        assert_eq!(
            reads,
            [
                "read /dst",
                "read /dst/Locked",
                "read /dst/Photos",
                "read /dst/Photos/2024",
                "read /dst/Photos/2024/x",
            ],
            "a folder that cannot be listed is left out with what is under it"
        );
        // The destination itself cannot be listed: Checking fails with the reason.
        let tree = std::sync::Arc::new(FakeFs::default().folder("/dst", 1).failing("/dst"));
        let failed = runtime.block_on(list_destination(&tree, &request, &entries));
        assert_eq!(failed, Err(crate::sftp::fake_fs::REFUSED.to_owned()));
    }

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
