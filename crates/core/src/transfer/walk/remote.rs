//! Walking a picked remote file, folder or link (see the parent module). Folders are read up to
//! [`REMOTE_REQUESTS`] at a time on the one session, and the links found are looked up along
//! with them; the entries still come out in the order a walk of one folder after another gives:
//! each folder before its content, the folders in the order they were found, the names of a
//! folder sorted. Each folder is read in a task of its own (`read_folder_to_end`), so a stopped
//! Checking leaves no folder handle open on the session.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use russh_sftp::protocol::FileAttributes;

use super::{WalkEntry, WalkKind, Walked, remote_name, skipped_line};
use crate::sftp::in_flight::{InFlight, REMOTE_REQUESTS};
use crate::sftp::remote::{RemoteFs, join, read_folder_to_end};

/// A folder of the walk and what reading it gave.
struct FolderNode {
    path: String,
    relative: Vec<String>,
    /// Its content, sorted by name, or why it could not be read; None until answered.
    read: Option<Result<Vec<ChildNode>, String>>,
}

/// One entry of a read folder.
struct ChildNode {
    path: String,
    relative: Vec<String>,
    /// Its own attributes, as the listing gave them.
    own: FileAttributes,
    /// What a link leads to; None until answered (and for anything that is not a link).
    target: Option<Result<FileAttributes, String>>,
    /// The folder's place in the walk's folders, for a folder.
    folder: Option<usize>,
}

/// A request the walk sends.
enum Request {
    /// Read the folder at this place of the walk's folders.
    Folder { folder: usize, path: String },
    /// Look up where the link at this place of a folder's content leads.
    Link {
        folder: usize,
        child: usize,
        path: String,
    },
}

/// The server's answer to a [`Request`].
enum Answer {
    Folder {
        folder: usize,
        read: Result<Vec<(String, FileAttributes)>, String>,
    },
    Link {
        folder: usize,
        child: usize,
        target: Result<FileAttributes, String>,
    },
}

/// Sends one request of the walk.
///
/// @param sftp the session.
/// @param request the request.
/// @return the answer.
async fn ask<S: RemoteFs + Send + 'static>(sftp: &Arc<S>, request: Request) -> Answer {
    match request {
        Request::Folder { folder, path } => Answer::Folder {
            folder,
            read: read_folder_to_end(sftp, &path).await,
        },
        Request::Link {
            folder,
            child,
            path,
        } => Answer::Link {
            folder,
            child,
            target: sftp.stat(&path).await,
        },
    }
}

/// Walks a picked remote file, folder or link: one folder read per folder, and a lookup of
/// where it leads only for each link.
///
/// @param sftp the session.
/// @param path the picked path.
/// @return the tree.
pub async fn walk_remote<S: RemoteFs + Send + 'static>(sftp: &Arc<S>, path: &str) -> Walked {
    walk_remote_counted(sftp, path, &AtomicUsize::new(0)).await
}

/// Walks a picked remote file, folder or link like [`walk_remote`], and adds each file it
/// finds to a counter while it walks (the queue's "Counting… 1 240").
///
/// @param sftp the session.
/// @param path the picked path.
/// @param found the counter.
/// @return the tree.
pub async fn walk_remote_counted<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    path: &str,
    found: &AtomicUsize,
) -> Walked {
    let mut walked = Walked::default();
    let top = vec![remote_name(path)];
    let metadata = match sftp.stat(path).await {
        Ok(metadata) => metadata,
        Err(reason) => {
            walked.entries.push(WalkEntry {
                relative: top,
                kind: WalkKind::Failed {
                    source: path.to_owned(),
                    reason,
                },
            });
            return walked;
        }
    };
    if !metadata.is_dir() {
        found.fetch_add(1, Ordering::Relaxed);
        walked.entries.push(WalkEntry {
            relative: top,
            kind: WalkKind::File {
                source: path.to_owned(),
                size: metadata.size.unwrap_or(0),
                modified: metadata.mtime.map(i64::from),
            },
        });
        return walked;
    }
    walked.entries.push(WalkEntry {
        relative: top.clone(),
        kind: WalkKind::Folder {
            modified: metadata.mtime.map(i64::from),
        },
    });
    let folders = read_tree(sftp, path, top, found).await;
    put_in_order(&mut walked, folders);
    walked
}

/// Reads every folder under a folder, and where each link leads.
///
/// @param sftp the session.
/// @param path the top folder.
/// @param top its path parts.
/// @param found counts the files found (a link once its target is known to be no folder).
/// @return the folders, the top one first.
async fn read_tree<S: RemoteFs + Send + 'static>(
    sftp: &Arc<S>,
    path: &str,
    top: Vec<String>,
    found: &AtomicUsize,
) -> Vec<FolderNode> {
    let mut folders = vec![FolderNode {
        path: path.to_owned(),
        relative: top,
        read: None,
    }];
    let mut in_flight = InFlight::new(REMOTE_REQUESTS, |request| ask(sftp, request));
    in_flight.push(Request::Folder {
        folder: 0,
        path: path.to_owned(),
    });
    while let Some(answer) = in_flight.next().await {
        match answer {
            Answer::Folder { folder, read } => {
                let Some(node) = folders.get(folder) else {
                    continue;
                };
                let mut read = read.map(|items| children(items, &node.path, &node.relative));
                if let Ok(children) = &mut read {
                    for (index, child) in children.iter_mut().enumerate() {
                        if child.own.is_symlink() {
                            in_flight.push(Request::Link {
                                folder,
                                child: index,
                                path: child.path.clone(),
                            });
                        } else if child.own.is_dir() {
                            let place = folders.len();
                            child.folder = Some(place);
                            folders.push(FolderNode {
                                path: child.path.clone(),
                                relative: child.relative.clone(),
                                read: None,
                            });
                            in_flight.push(Request::Folder {
                                folder: place,
                                path: child.path.clone(),
                            });
                        } else {
                            found.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                if let Some(node) = folders.get_mut(folder) {
                    node.read = Some(read);
                }
            }
            Answer::Link {
                folder,
                child,
                target,
            } => {
                let link = folders
                    .get_mut(folder)
                    .and_then(|node| node.read.as_mut())
                    .and_then(|read| read.as_mut().ok())
                    .and_then(|children| children.get_mut(child));
                if let Some(link) = link {
                    if target.as_ref().is_ok_and(|target| !target.is_dir()) {
                        found.fetch_add(1, Ordering::Relaxed);
                    }
                    link.target = Some(target);
                }
            }
        }
    }
    folders
}

/// The content of a read folder, sorted by name, without `.` and `..`.
///
/// @param items the names and attributes the server sent.
/// @param folder the folder's path.
/// @param relative the folder's path parts.
/// @return the content.
fn children(
    items: Vec<(String, FileAttributes)>,
    folder: &str,
    relative: &[String],
) -> Vec<ChildNode> {
    let mut items: Vec<(String, FileAttributes)> = items
        .into_iter()
        .filter(|(name, _)| name != "." && name != "..")
        .collect();
    items.sort_by(|first, second| first.0.cmp(&second.0));
    items
        .into_iter()
        .map(|(name, own)| {
            let path = join(folder, &name);
            let mut child_relative = relative.to_vec();
            child_relative.push(name);
            ChildNode {
                path,
                relative: child_relative,
                own,
                target: None,
                folder: None,
            }
        })
        .collect()
}

/// Adds the read folders to the walk in the order of a walk of one folder after another.
///
/// @param walked the walk, with the top folder in it.
/// @param folders the read folders, the top one first.
fn put_in_order(walked: &mut Walked, folders: Vec<FolderNode>) {
    let mut folders: Vec<Option<FolderNode>> = folders.into_iter().map(Some).collect();
    let mut queue = VecDeque::from([0]);
    while let Some(place) = queue.pop_front() {
        let Some(node) = folders.get_mut(place).and_then(Option::take) else {
            continue;
        };
        let children = match node.read {
            Some(Ok(children)) => children,
            Some(Err(reason)) => {
                walked.entries.push(WalkEntry {
                    relative: node.relative,
                    kind: WalkKind::Failed {
                        source: node.path,
                        reason,
                    },
                });
                continue;
            }
            None => continue,
        };
        for child in children {
            let attributes = if child.own.is_symlink() {
                match child.target {
                    Some(Ok(target)) if target.is_dir() => {
                        walked.skipped.push(skipped_line(&child.path));
                        continue;
                    }
                    Some(Ok(target)) => target,
                    Some(Err(reason)) => {
                        walked.entries.push(WalkEntry {
                            relative: child.relative,
                            kind: WalkKind::Failed {
                                source: child.path,
                                reason,
                            },
                        });
                        continue;
                    }
                    None => continue,
                }
            } else {
                child.own
            };
            let modified = attributes.mtime.map(i64::from);
            if attributes.is_dir() {
                walked.entries.push(WalkEntry {
                    relative: child.relative,
                    kind: WalkKind::Folder { modified },
                });
                if let Some(folder) = child.folder {
                    queue.push_back(folder);
                }
            } else {
                walked.entries.push(WalkEntry {
                    relative: child.relative,
                    kind: WalkKind::File {
                        source: child.path,
                        size: attributes.size.unwrap_or(0),
                        modified,
                    },
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::walk_remote;
    use crate::sftp::fake_fs::{FakeFs, MISSING, REFUSED};
    use crate::sftp::in_flight::REMOTE_REQUESTS;
    use crate::transfer::walk::{WalkEntry, WalkKind, Walked, skipped_line};

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    fn relative(path: &str) -> Vec<String> {
        path.split('/').map(str::to_owned).collect()
    }

    fn folder(path: &str, modified: i64) -> WalkEntry {
        WalkEntry {
            relative: relative(path),
            kind: WalkKind::Folder {
                modified: Some(modified),
            },
        }
    }

    fn file(path: &str, source: &str, size: u64) -> WalkEntry {
        WalkEntry {
            relative: relative(path),
            kind: WalkKind::File {
                source: source.to_owned(),
                size,
                modified: Some(1_000),
            },
        }
    }

    fn failed(path: &str, source: &str, reason: &str) -> WalkEntry {
        WalkEntry {
            relative: relative(path),
            kind: WalkKind::Failed {
                source: source.to_owned(),
                reason: reason.to_owned(),
            },
        }
    }

    #[test]
    fn a_remote_walk_keeps_the_order_of_one_folder_after_another() {
        let tree = FakeFs::default()
            .folder("/srv", 1)
            .folder("/srv/top", 2)
            .file("/srv/top/a.txt", 5)
            .folder("/srv/top/b", 3)
            .folder("/srv/top/b/deep", 4)
            .file("/srv/top/b/deep/z.txt", 7)
            .link("/srv/top/broken", "/srv/gone")
            .folder("/srv/top/c", 5)
            .failing("/srv/top/c")
            .folder("/srv/top/d", 6)
            .file("/srv/top/d/x.txt", 9)
            .link("/srv/top/link-dir", "/srv/top/b")
            .link("/srv/top/link-file", "/srv/top/a.txt");
        let tree = Arc::new(tree);
        let walked = runtime().block_on(walk_remote(&tree, "/srv/top"));
        assert_eq!(
            walked,
            Walked {
                entries: vec![
                    folder("top", 2),
                    file("top/a.txt", "/srv/top/a.txt", 5),
                    folder("top/b", 3),
                    failed("top/broken", "/srv/top/broken", MISSING),
                    folder("top/c", 5),
                    folder("top/d", 6),
                    file("top/link-file", "/srv/top/link-file", 5),
                    folder("top/b/deep", 4),
                    failed("top/c", "/srv/top/c", REFUSED),
                    file("top/d/x.txt", "/srv/top/d/x.txt", 9),
                    file("top/b/deep/z.txt", "/srv/top/b/deep/z.txt", 7),
                ],
                skipped: vec![skipped_line("/srv/top/link-dir")],
            }
        );
    }

    #[test]
    fn a_wide_remote_tree_is_read_several_folders_at_a_time_in_order() {
        let mut tree = FakeFs::default().folder("/w", 1);
        let mut expected = vec![folder("w", 1)];
        let mut second = Vec::new();
        let mut third = Vec::new();
        for first in 0..30 {
            tree = tree.folder(&format!("/w/f{first:02}"), 2);
            expected.push(folder(&format!("w/f{first:02}"), 2));
            for inner in 0..3 {
                let path = format!("w/f{first:02}/s{inner}");
                tree = tree
                    .folder(&format!("/{path}"), 3)
                    .file(&format!("/{path}/n.txt"), 1);
                second.push(folder(&path, 3));
                third.push(file(&format!("{path}/n.txt"), &format!("/{path}/n.txt"), 1));
            }
        }
        expected.extend(second);
        expected.extend(third);
        let tree = Arc::new(tree);
        let walked = runtime().block_on(walk_remote(&tree, "/w"));
        assert_eq!(walked.entries, expected);
        let most = tree.most_in_flight();
        assert!(
            most > 1 && most <= REMOTE_REQUESTS,
            "folders are read together, never more than the limit: {most}"
        );
        let reads = tree
            .requests()
            .iter()
            .filter(|request| request.starts_with("read "))
            .count();
        assert_eq!(reads, 1 + 30 + 90, "each folder is read once");
    }

    #[test]
    fn a_stopped_walk_leaves_no_folder_handle_open() {
        let mut tree = FakeFs::default().folder("/w", 1);
        for first in 0..40 {
            tree = tree.folder(&format!("/w/f{first:02}"), 2);
            for inner in 0..3 {
                tree = tree.folder(&format!("/w/f{first:02}/s{inner}"), 3);
            }
        }
        let tree = Arc::new(tree);
        runtime().block_on(async {
            // Stopped while several folders are being read.
            tokio::select! {
                _ = walk_remote(&tree, "/w") => panic!("the walk ended before the stop"),
                () = async {
                    while tree.open_handles() < 5 {
                        tokio::task::yield_now().await;
                    }
                } => {}
            }
            for _ in 0..50 {
                tokio::task::yield_now().await;
            }
            assert_eq!(tree.open_handles(), 0, "each read ran to its end");
        });
    }

    #[test]
    fn a_picked_file_or_missing_path_is_one_entry() {
        let tree = Arc::new(FakeFs::default().folder("/srv", 1).file("/srv/a.txt", 3));
        let walked = runtime().block_on(walk_remote(&tree, "/srv/a.txt"));
        assert_eq!(walked.entries, vec![file("a.txt", "/srv/a.txt", 3)]);
        let walked = runtime().block_on(walk_remote(&tree, "/srv/gone"));
        assert_eq!(walked.entries, vec![failed("gone", "/srv/gone", MISSING)]);
        assert_eq!(tree.requests(), ["stat /srv/a.txt", "stat /srv/gone"]);
    }
}
