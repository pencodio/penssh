//! The temp folder of opened files: one folder per running PenSSH, the lock that shows it runs, and
//! the clean-up of the folders of instances that ended.

use super::{Path, PathBuf};

/// The start of the name of a PenSSH process's own folder under the temp root.
pub(super) const INSTANCE_PREFIX: &str = "instance-";
/// The end of the name of an instance's lock file, next to its folder.
pub(super) const LOCK_SUFFIX: &str = ".lock";

/// The folder of this PenSSH process's opened copies: `<root>\instance-<16 random hex>`.
///
/// It is marked as in use by `<root>\instance-<hex>.lock`, a file this process keeps open
/// without sharing for as long as it holds the value. Windows closes the handle when the
/// process ends, crash included, so a lock that can be opened means its owner is gone; a
/// reused process id changes nothing. The lock file is made before the folder, so a folder
/// without its lock file is left over. Dropping the value (a normal exit) deletes the folder
/// and the lock file.
#[derive(Debug)]
pub struct InstanceFolder {
    pub(super) folder: PathBuf,
    pub(super) lock_path: PathBuf,
    pub(super) lock: Option<std::fs::File>,
}

impl InstanceFolder {
    /// Makes and locks a new instance folder under the temp root. Blocks (one file and one
    /// folder).
    ///
    /// @param root the temp root (`%LOCALAPPDATA%\penssh\temp`), made when missing.
    /// @return the folder, or why it could not be made.
    pub fn claim(root: &Path) -> std::io::Result<InstanceFolder> {
        std::fs::create_dir_all(root)?;
        let name = format!("{INSTANCE_PREFIX}{}", crate::profiles::new_id(&[]));
        let lock_path = root.join(format!("{name}{LOCK_SUFFIX}"));
        let lock = open_lock(&lock_path, true)?;
        let folder = root.join(&name);
        std::fs::create_dir(&folder)?;
        Ok(InstanceFolder {
            folder,
            lock_path,
            lock: Some(lock),
        })
    }

    /// The folder of this process's copies.
    ///
    /// @return the folder.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The folder's name, which the clean-up skips.
    ///
    /// @return the name.
    pub fn name(&self) -> String {
        self.folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

impl Drop for InstanceFolder {
    fn drop(&mut self) {
        // Only the instance that still holds its lock deletes. A copy its app still holds
        // stays until a later start finds the folder free.
        let Some(lock) = self.lock.take() else {
            return;
        };
        drop(lock);
        let _ = std::fs::remove_dir_all(&self.folder);
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

/// Opens an instance lock file without sharing: nobody else can open or delete it meanwhile.
///
/// @param path the lock file.
/// @param create true to make a new one (it must not exist yet).
/// @return the open file, or the error (a sharing violation while its owner runs).
pub(super) fn open_lock(path: &Path, create: bool) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(create)
        .share_mode(0)
        .open(path)
}

/// Tells whether the PenSSH process of an instance still runs: its lock file is there and
/// cannot be opened. Blocks.
///
/// @param root the temp root.
/// @param instance the instance folder's name.
/// @return true while it runs.
pub fn instance_runs(root: &Path, instance: &str) -> bool {
    let lock = root.join(format!("{instance}{LOCK_SUFFIX}"));
    lock.exists() && open_lock(&lock, false).is_err()
}

/// Cleans the temp root of opened files at start: deletes the folders of PenSSH processes that
/// no longer run (their lock opens, or their lock file is gone) and every entry that is not an
/// instance folder or lock (such as `<16 hex>` folders of the layout before instance folders).
/// A running instance's folder and lock, and `own`, are never touched. A copy still locked by
/// its app stays until a later start. Blocks.
///
/// @param root the temp root; it is kept.
/// @param own the name of this process's instance folder.
/// @return how many entries could not be deleted.
pub fn clean_temp_root(root: &Path, own: &str) -> usize {
    let Ok(reader) = std::fs::read_dir(root) else {
        return 0;
    };
    let own_lock = format!("{own}{LOCK_SUFFIX}");
    let mut left = 0;
    for item in reader.filter_map(Result::ok) {
        let name = item.file_name().to_string_lossy().into_owned();
        if name == own || name == own_lock {
            continue;
        }
        let path = item.path();
        let is_folder = item.file_type().is_ok_and(|kind| kind.is_dir());
        let instance_of_lock = name
            .strip_suffix(LOCK_SUFFIX)
            .filter(|instance| instance.starts_with(INSTANCE_PREFIX) && !is_folder);
        let removed = if let Some(instance) = instance_of_lock {
            remove_dead_instance(root, instance, &path)
        } else if name.starts_with(INSTANCE_PREFIX) && is_folder {
            if root.join(format!("{name}{LOCK_SUFFIX}")).exists() {
                // Its lock file decides.
                Ok(())
            } else {
                std::fs::remove_dir_all(&path)
            }
        } else if is_folder {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if removed.is_err() {
            left += 1;
        }
    }
    left
}

/// Deletes an instance's folder and lock file when its process no longer runs.
///
/// @param root the temp root.
/// @param instance the instance folder's name.
/// @param lock_path its lock file.
/// @return Ok when it is gone or still in use; the error when it could not be deleted.
pub(super) fn remove_dead_instance(
    root: &Path,
    instance: &str,
    lock_path: &Path,
) -> std::io::Result<()> {
    let Ok(lock) = open_lock(lock_path, false) else {
        // In use by its running process (or already gone).
        return Ok(());
    };
    let removed = match std::fs::remove_dir_all(root.join(instance)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    drop(lock);
    std::fs::remove_file(lock_path)?;
    removed
}
