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
