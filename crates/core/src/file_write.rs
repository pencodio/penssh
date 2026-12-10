//! Writing a file so a crash never leaves half of it.

use std::path::{Path, PathBuf};

/// Writes a file through a `.tmp` file next to it that is renamed over the old one, so a crash
/// never leaves half a file. Creates the folder when needed.
///
/// @param path the file.
/// @param text the whole new content.
/// @return the error of the first step that failed.
pub fn write_replacing(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, text)?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        // Best effort: the old file is still in place, only the temporary one is left over.
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}
