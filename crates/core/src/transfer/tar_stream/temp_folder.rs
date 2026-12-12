//! The server temp folder of tar batches: preparing it, telling old files from new ones, and the
//! clean-up that removes the leftovers of a batch.

use super::{
    AsyncWriteExt, FileAttributes, HashMap, HashSet, OpenFlags, PART_MAX_AGE, SentFile, SftpError,
    SftpSession, SystemTime, TEMP_FOLDER, TEMP_FOLDER_MODE, TEMP_MAX_AGE, UNIX_EPOCH, errors, join,
};

/// Makes the server temp folder `~/.penssh-tmp/` (mode 0700) when it is missing, and removes
/// its entries left by a crash, a killed PenSSH or a stopped upload: part files not modified for
/// [`PART_MAX_AGE`], everything else not modified for [`TEMP_MAX_AGE`]. Ages are measured with
/// the server's clock.
///
/// @param sftp the window's first session.
/// @return the folder's full path, or why it cannot be used.
pub async fn prepare_temp_folder(sftp: &SftpSession) -> Result<String, String> {
    let home = sftp
        .canonicalize(".")
        .await
        .map_err(|error| errors::sftp_text(&error))?;
    let folder = join(&home, TEMP_FOLDER);
    match sftp.create_dir(folder.as_str()).await {
        Ok(()) => {
            let attributes = FileAttributes {
                permissions: Some(TEMP_FOLDER_MODE),
                ..FileAttributes::empty()
            };
            sftp.set_metadata(folder.as_str(), attributes)
                .await
                .map_err(|error| errors::sftp_text(&error))?;
        }
        Err(error) => {
            let there = sftp
                .metadata(folder.as_str())
                .await
                .is_ok_and(|attributes| attributes.is_dir());
            if !there {
                return Err(errors::sftp_text(&error));
            }
        }
    }
    let now = server_now(sftp, &folder).await;
    if let Ok(entries) = sftp.read_dir(folder.as_str()).await {
        for item in entries {
            let name = item.file_name();
            if name == "." || name == ".." {
                continue;
            }
            let attributes = item.metadata();
            let modified = attributes.mtime.map(i64::from);
            if !is_old(&name, modified, now) {
                continue;
            }
            let path = join(&folder, &name);
            if attributes.is_dir() {
                let _ = sftp.remove_dir(path.as_str()).await;
            } else {
                let _ = sftp.remove_file(path.as_str()).await;
            }
        }
    }
    Ok(folder)
}

/// Tells whether an entry of the server temp folder is old enough to remove: a part file
/// (`*.penssh-part`) after [`PART_MAX_AGE`], anything else after [`TEMP_MAX_AGE`].
///
/// @param name the entry's name.
/// @param modified the entry's modified time (seconds since 1970).
/// @param now the server's time.
/// @return true when it was not modified for its age; an entry without a time stays.
pub fn is_old(name: &str, modified: Option<i64>, now: i64) -> bool {
    let age = if name.ends_with(super::super::pipelined::PART_ENDING) {
        PART_MAX_AGE
    } else {
        TEMP_MAX_AGE
    };
    modified.is_some_and(|time| now.saturating_sub(time) >= age)
}

/// The server's time: the modified time of an empty file made for that in the temp folder (and
/// removed), or this PC's time when that fails.
///
/// @param sftp the session.
/// @param folder the server temp folder.
/// @return seconds since 1970.
pub(super) async fn server_now(sftp: &SftpSession, folder: &str) -> i64 {
    let local = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        });
    let marker = join(folder, &format!("{}.now", crate::profiles::new_id(&[])));
    let Ok(mut created) = sftp
        .open_with_flags(
            marker.as_str(),
            OpenFlags::CREATE | OpenFlags::EXCLUDE | OpenFlags::WRITE,
        )
        .await
    else {
        return local;
    };
    let _ = created.shutdown().await;
    let time = sftp
        .metadata(marker.as_str())
        .await
        .ok()
        .and_then(|attributes| attributes.mtime)
        .map(i64::from);
    let _ = sftp.remove_file(marker.as_str()).await;
    time.unwrap_or(local)
}

/// What the clean-up does with a file of a failed batch found on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    /// tar wrote it whole: done.
    Whole,
    /// The file an overwrite batch had not replaced yet: it stays, and is sent again.
    Keep,
    /// Half written by tar: deleted.
    Delete,
}

/// Decides what the clean-up does with a file of a failed batch. A plain batch's file of the
/// source's size is whole. An overwrite batch's file is whole only with the source's size and
/// time (tar sets the time after writing it); one that still has the replaced file's size and
/// time was not reached by tar and stays.
///
/// @param file the batch's file.
/// @param size the size found on the server.
/// @param modified the modified time found on the server.
/// @return the verdict.
pub(super) fn verdict(file: &SentFile, size: u64, modified: Option<i64>) -> Verdict {
    let Some(original) = file.original else {
        return if size == file.size {
            Verdict::Whole
        } else {
            Verdict::Delete
        };
    };
    let is_original = original == (size, modified);
    let is_source = size == file.size && file.modified.is_some() && modified == file.modified;
    if is_source {
        Verdict::Whole
    } else if is_original {
        Verdict::Keep
    } else {
        Verdict::Delete
    }
}

/// After tar failed: lists each destination folder once and deletes the files whose size
/// differs from the source (half written by tar). Whole files stay, and so does a file an
/// overwrite batch had not replaced yet (its size and time are still those of Checking).
/// Only the files tar may have written are given (see [`written_names`]): a file tar never
/// named, or refused because it was already there, is never touched.
///
/// @param sftp a session on the window's connection.
/// @param files the batch's files tar may have written.
/// @return the paths of the whole files, or None when the server could not be reached.
pub async fn clean_up(sftp: &SftpSession, files: &[SentFile]) -> Option<HashSet<String>> {
    let mut by_folder: HashMap<&str, Vec<(&SentFile, &str)>> = HashMap::new();
    for file in files {
        if let Some((folder, name)) = file.path.rsplit_once('/') {
            let folder = if folder.is_empty() { "/" } else { folder };
            by_folder.entry(folder).or_default().push((file, name));
        }
    }
    let mut whole = HashSet::new();
    for (folder, wanted) in by_folder {
        let listed = match sftp.read_dir(folder).await {
            Ok(listed) => listed,
            // The server answered (no such folder, no permission): nothing to delete there.
            Err(SftpError::Status(_)) => continue,
            Err(_) => return None,
        };
        let present: HashMap<String, (bool, u64, Option<i64>)> = listed
            .map(|item| {
                let attributes = item.metadata();
                (
                    item.file_name(),
                    (
                        attributes.is_regular(),
                        attributes.size.unwrap_or(0),
                        attributes.mtime.map(i64::from),
                    ),
                )
            })
            .collect();
        for (file, name) in wanted {
            let Some((true, found, modified)) = present.get(name) else {
                continue;
            };
            match verdict(file, *found, *modified) {
                Verdict::Whole => {
                    whole.insert(file.path.clone());
                }
                Verdict::Keep => {}
                Verdict::Delete => match sftp.remove_file(file.path.as_str()).await {
                    Ok(()) | Err(SftpError::Status(_)) => {}
                    Err(_) => return None,
                },
            }
        }
    }
    Some(whole)
}
