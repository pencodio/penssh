//! Writing a file so a crash never leaves half of it.

use std::path::{Path, PathBuf};

/// Writes a file through a `.tmp` file next to it that is renamed over the old one, so a crash
/// never leaves half a file. Creates the folder when needed.
///
/// @param path the file.
/// @param text the whole new content.
/// @return the error of the first step that failed.
pub fn write_replacing(path: &Path, text: &str) -> std::io::Result<()> {
    write_replacing_prepared(path, text, &|_temporary| Ok(()))
}

/// Writes a file as [`write_replacing`] does, and lets the caller change the `.tmp` file before
/// it is renamed (to give it its own ACL, which the rename keeps).
///
/// @param path the file.
/// @param text the whole new content.
/// @param prepare called with the written `.tmp` file before the rename.
/// @return the error of the first step that failed.
pub fn write_replacing_prepared(
    path: &Path,
    text: &str,
    prepare: &dyn Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, text)?;
    let renamed = prepare(&temporary).and_then(|()| std::fs::rename(&temporary, path));
    if let Err(error) = renamed {
        // Best effort: the old file is still in place, only the temporary one is left over.
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// How many times [`write_replacing_shared`] tries the rename.
pub const RENAME_ATTEMPTS: u32 = 5;

/// How long [`write_replacing_shared`] waits between renames.
pub const RENAME_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// Writes a file that other processes read, and that another thread may write at the same time:
/// the `.tmp` file has a name of its own (`<file>.<random>.tmp`), the caller may change it before
/// the rename (its ACL), and the rename is tried again a few times while another process has the
/// file open (Windows refuses to replace it then).
///
/// @param path the file.
/// @param text the whole new content.
/// @param prepare called with the written `.tmp` file before the rename.
/// @return the error of the first step that failed, or of the last rename.
pub fn write_replacing_shared(
    path: &Path,
    text: &str,
    prepare: &dyn Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", crate::profiles::new_id(&[])));
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, text)?;
    let mut result = prepare(&temporary);
    if result.is_ok() {
        for attempt in 1..=RENAME_ATTEMPTS {
            result = std::fs::rename(&temporary, path);
            // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION: the file is open.
            let busy = result
                .as_ref()
                .is_err_and(|error| matches!(error.raw_os_error(), Some(5 | 32 | 33)));
            if !busy || attempt == RENAME_ATTEMPTS {
                break;
            }
            std::thread::sleep(RENAME_WAIT);
        }
    }
    if result.is_err() {
        // Best effort: the old file is still in place, only the temporary one is left over.
        let _ = std::fs::remove_file(&temporary);
    }
    result
}
