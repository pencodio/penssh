//! Walking the source of a transfer (docs/spec.md, Milestone 7, "What can be transferred" and
//! "Checking"): every file and folder under what the user picked, with sizes and modified
//! times. Local trees are walked off the async loop (`spawn_blocking`), remote trees with one
//! `read_dir` per folder.
//!
//! A picked file, folder or link is followed. Inside a folder, links to files are sent as files;
//! links to folders, junctions and mount points are skipped with a Log line, so a mount point
//! never copies a whole drive.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use russh_sftp::client::SftpSession;

use crate::errors;
use crate::sftp::remote::join;

/// One file or folder of a walked tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkEntry {
    /// The path parts below the folder the user picked from; the first one is the picked name.
    pub relative: Vec<String>,
    pub kind: WalkKind,
}

/// What a walked entry is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalkKind {
    /// A folder; its content follows it.
    Folder { modified: Option<i64> },
    /// A file (or a link to a file) with its full source path.
    File {
        source: String,
        size: u64,
        modified: Option<i64>,
    },
    /// A file or folder that could not be read: it fails with the reason.
    Failed { source: String, reason: String },
}

/// A walked tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Walked {
    /// Folders come before their content.
    pub entries: Vec<WalkEntry>,
    /// Log lines for the links that were skipped.
    pub skipped: Vec<String>,
}

impl Walked {
    /// The number of files and their bytes.
    ///
    /// @return (files, bytes).
    pub fn totals(&self) -> (usize, u64) {
        self.entries
            .iter()
            .fold((0, 0), |(count, bytes), entry| match &entry.kind {
                WalkKind::File { size, .. } => (count + 1, bytes + size),
                WalkKind::Failed { .. } => (count + 1, bytes),
                WalkKind::Folder { .. } => (count, bytes),
            })
    }
}

/// The Log line of a skipped link.
///
/// @param path the link.
/// @return the line.
pub fn skipped_line(path: &str) -> String {
    format!("Skipped the link {path}: links to folders inside a folder are not followed.")
}

/// Seconds since 1970 of a file time (negative before 1970).
///
/// @param time the time.
/// @return the seconds, or None when they do not fit.
pub fn unix_seconds(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).ok(),
        Err(before) => i64::try_from(before.duration().as_secs())
            .ok()
            .map(|seconds| -seconds),
    }
}

/// The name of the last part of a local path ("D:\" gives "D").
///
/// @param path the path.
/// @return the name.
fn local_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path
            .to_string_lossy()
            .trim_end_matches(['\\', '/', ':'])
            .to_owned(),
    }
}

/// Walks a picked local file, folder or link. Blocks: run it in `spawn_blocking`.
///
/// @param path the picked path.
/// @return the tree.
pub fn walk_local(path: &Path) -> Walked {
    let mut walked = Walked::default();
    let top = vec![local_name(path)];
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            walked.entries.push(WalkEntry {
                relative: top,
                kind: WalkKind::Failed {
                    source: path.display().to_string(),
                    reason: errors::io_text(&error),
                },
            });
            return walked;
        }
    };
    if !metadata.is_dir() {
        walked.entries.push(WalkEntry {
            relative: top,
            kind: WalkKind::File {
                source: path.display().to_string(),
                size: metadata.len(),
                modified: metadata.modified().ok().and_then(unix_seconds),
            },
        });
        return walked;
    }
    walked.entries.push(WalkEntry {
        relative: top.clone(),
        kind: WalkKind::Folder {
            modified: metadata.modified().ok().and_then(unix_seconds),
        },
    });
    let mut folders = vec![(path.to_path_buf(), top)];
    while let Some((folder, relative)) = folders.pop() {
        let reader = match std::fs::read_dir(&folder) {
            Ok(reader) => reader,
            Err(error) => {
                walked.entries.push(WalkEntry {
                    relative,
                    kind: WalkKind::Failed {
                        source: folder.display().to_string(),
                        reason: errors::io_text(&error),
                    },
                });
                continue;
            }
        };
        let mut children: Vec<std::fs::DirEntry> = reader.filter_map(Result::ok).collect();
        children.sort_by_key(std::fs::DirEntry::file_name);
        for child in children {
            let child_path = child.path();
            let mut child_relative = relative.clone();
            child_relative.push(child.file_name().to_string_lossy().into_owned());
            // On Windows this comes from the listing itself and does not follow links;
            // junctions and mount points count as links.
            let own = match child.metadata() {
                Ok(own) => own,
                Err(error) => {
                    walked
                        .entries
                        .push(failed(child_relative, &child_path, &error));
                    continue;
                }
            };
            let target = if own.file_type().is_symlink() {
                match std::fs::metadata(&child_path) {
                    Ok(target) if target.is_dir() => {
                        walked
                            .skipped
                            .push(skipped_line(&child_path.display().to_string()));
                        continue;
                    }
                    Ok(target) => target,
                    Err(error) => {
                        walked
                            .entries
                            .push(failed(child_relative, &child_path, &error));
                        continue;
                    }
                }
            } else {
                own
            };
            let modified = target.modified().ok().and_then(unix_seconds);
            if target.is_dir() {
                walked.entries.push(WalkEntry {
                    relative: child_relative.clone(),
                    kind: WalkKind::Folder { modified },
                });
                folders.push((child_path, child_relative));
            } else {
                walked.entries.push(WalkEntry {
                    relative: child_relative,
                    kind: WalkKind::File {
                        source: child_path.display().to_string(),
                        size: target.len(),
                        modified,
                    },
                });
            }
        }
    }
    walked
}

/// A local entry that could not be read.
///
/// @param relative its path parts.
/// @param path its path.
/// @param error the error.
/// @return the entry.
fn failed(relative: Vec<String>, path: &Path, error: &std::io::Error) -> WalkEntry {
    WalkEntry {
        relative,
        kind: WalkKind::Failed {
            source: path.display().to_string(),
            reason: errors::io_text(error),
        },
    }
}

/// The last part of a remote path.
///
/// @param path the path.
/// @return the name ("/" for the root).
pub fn remote_name(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("/")
        .to_owned()
}

/// Walks a picked remote file, folder or link: one `read_dir` per folder, and a `metadata`
/// call only for links.
///
/// @param sftp the session.
/// @param path the picked path.
/// @return the tree.
pub async fn walk_remote(sftp: &SftpSession, path: &str) -> Walked {
    let mut walked = Walked::default();
    let top = vec![remote_name(path)];
    let metadata = match sftp.metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) => {
            walked.entries.push(WalkEntry {
                relative: top,
                kind: WalkKind::Failed {
                    source: path.to_owned(),
                    reason: errors::sftp_text(&error),
                },
            });
            return walked;
        }
    };
    if !metadata.is_dir() {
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
    let mut folders = std::collections::VecDeque::from([(path.to_owned(), top)]);
    while let Some((folder, relative)) = folders.pop_front() {
        let read = match sftp.read_dir(folder.as_str()).await {
            Ok(read) => read,
            Err(error) => {
                walked.entries.push(WalkEntry {
                    relative,
                    kind: WalkKind::Failed {
                        source: folder.clone(),
                        reason: errors::sftp_text(&error),
                    },
                });
                continue;
            }
        };
        let mut children: Vec<_> = read
            .filter(|item| item.file_name() != "." && item.file_name() != "..")
            .collect();
        children.sort_by_cached_key(russh_sftp::client::fs::DirEntry::file_name);
        for child in children {
            let name = child.file_name();
            let child_path = join(&folder, &name);
            let mut child_relative = relative.clone();
            child_relative.push(name);
            let mut attributes = child.metadata();
            if attributes.is_symlink() {
                match sftp.metadata(child_path.as_str()).await {
                    Ok(target) if target.is_dir() => {
                        walked.skipped.push(skipped_line(&child_path));
                        continue;
                    }
                    Ok(target) => attributes = target,
                    Err(error) => {
                        walked.entries.push(WalkEntry {
                            relative: child_relative,
                            kind: WalkKind::Failed {
                                source: child_path,
                                reason: errors::sftp_text(&error),
                            },
                        });
                        continue;
                    }
                }
            }
            let modified = attributes.mtime.map(i64::from);
            if attributes.is_dir() {
                walked.entries.push(WalkEntry {
                    relative: child_relative.clone(),
                    kind: WalkKind::Folder { modified },
                });
                folders.push_back((child_path, child_relative));
            } else {
                walked.entries.push(WalkEntry {
                    relative: child_relative,
                    kind: WalkKind::File {
                        source: child_path,
                        size: attributes.size.unwrap_or(0),
                        modified,
                    },
                });
            }
        }
    }
    walked
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::{WalkKind, remote_name, skipped_line, walk_local};

    /// A temporary folder removed when dropped.
    struct TempFolder(PathBuf);

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_folder() -> TempFolder {
        let path =
            std::env::temp_dir().join(format!("penssh-walk-test-{}", crate::profiles::new_id(&[])));
        std::fs::create_dir_all(&path).unwrap();
        TempFolder(path)
    }

    /// Makes a junction with `mklink /J`, which needs no extra rights.
    fn junction(link: &Path, target: &Path) {
        let status = Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(status.status.success(), "mklink /J failed: {status:?}");
    }

    fn names(walked: &super::Walked) -> Vec<(String, &'static str)> {
        walked
            .entries
            .iter()
            .map(|entry| {
                let kind = match entry.kind {
                    WalkKind::Folder { .. } => "folder",
                    WalkKind::File { .. } => "file",
                    WalkKind::Failed { .. } => "failed",
                };
                (entry.relative.join("/"), kind)
            })
            .collect()
    }

    #[test]
    fn the_local_walk_skips_junctions_inside_and_follows_file_links() {
        let temp = temp_folder();
        let root = temp.0.join("Holiday");
        std::fs::create_dir_all(root.join("day 1")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::write(root.join("a.jpg"), b"12345").unwrap();
        std::fs::write(root.join("day 1").join("b.jpg"), b"123").unwrap();
        let elsewhere = temp.0.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("big.bin"), b"1234567890").unwrap();
        junction(&root.join("drive"), &elsewhere);
        // A link to a file needs Developer Mode or admin rights (both on this machine and on
        // CI runners).
        std::os::windows::fs::symlink_file(elsewhere.join("big.bin"), root.join("link.bin"))
            .unwrap();

        let walked = walk_local(&root);
        assert_eq!(
            names(&walked),
            vec![
                ("Holiday".to_owned(), "folder"),
                ("Holiday/a.jpg".to_owned(), "file"),
                ("Holiday/day 1".to_owned(), "folder"),
                ("Holiday/empty".to_owned(), "folder"),
                ("Holiday/link.bin".to_owned(), "file"),
                ("Holiday/day 1/b.jpg".to_owned(), "file"),
            ]
        );
        assert_eq!(
            walked.skipped,
            vec![skipped_line(&root.join("drive").display().to_string())]
        );
        let link_size = walked.entries.iter().find_map(|entry| match &entry.kind {
            WalkKind::File { source, size, .. } if source.ends_with("link.bin") => Some(*size),
            _ => None,
        });
        assert_eq!(link_size, Some(10));
        assert_eq!(walked.totals(), (3, 18));

        // A picked junction is followed: its content goes under the link's name.
        let picked = walk_local(&root.join("drive"));
        assert_eq!(
            names(&picked),
            vec![
                ("drive".to_owned(), "folder"),
                ("drive/big.bin".to_owned(), "file")
            ]
        );
    }

    #[test]
    fn a_missing_source_fails_with_the_reason() {
        let temp = temp_folder();
        let walked = walk_local(&temp.0.join("gone.txt"));
        assert_eq!(walked.entries.len(), 1);
        match &walked.entries[0].kind {
            WalkKind::Failed { reason, .. } => assert_eq!(reason, "No such file or folder."),
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn long_local_paths_are_walked() {
        let temp = temp_folder();
        let mut deep = temp.0.join("long");
        while deep.as_os_str().len() < 300 {
            deep = deep.join("a-folder-name-of-forty-characters-long-x");
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("file.txt"), b"abc").unwrap();
        let walked = walk_local(&temp.0.join("long"));
        assert_eq!(walked.totals(), (1, 3));
    }

    #[test]
    fn remote_names_are_the_last_part() {
        assert_eq!(remote_name("/var/www/shop"), "shop");
        assert_eq!(remote_name("/var/www/shop/"), "shop");
        assert_eq!(remote_name("/"), "/");
    }
}
