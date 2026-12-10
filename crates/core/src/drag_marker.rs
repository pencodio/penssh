//! The marker file of a drag to Explorer (docs/spec.md, Milestone 7, "Dragging to Explorer").
//!
//! Windows only tells the drag's source where the rows were dropped by doing the drop. So the
//! SFTP window drags one empty, hidden marker file instead of the remote rows: Explorer copies
//! it into the folder the user dropped on, the window learns that folder from where the copy
//! turns up, removes the copy and downloads the rows there with the normal Download command.
//!
//! The marker lives in its own folder under this PenSSH's temp folder
//! (`%LOCALAPPDATA%\penssh\temp\<instance>\drag-<16 hex>\penssh-drop-<16 hex>.tmp`), so it goes
//! with the instance folder even after a crash. Dropping a [`Marker`] removes that folder.
//! Every function blocks on the disk, but only for one small file or folder.

use std::io;
use std::path::{Path, PathBuf};

/// The start of a marker file's name.
const NAME_PREFIX: &str = "penssh-drop-";
/// The end of a marker file's name.
const NAME_SUFFIX: &str = ".tmp";
/// The start of the name of the folder that holds a marker.
const FOLDER_PREFIX: &str = "drag-";

/// One drag's marker file, removed with its folder when dropped.
#[derive(Debug)]
pub struct Marker {
    folder: PathBuf,
    path: PathBuf,
    name: String,
}

impl Marker {
    /// Makes a new empty, hidden marker file in a folder of its own.
    ///
    /// @param root the folder to make it in (this PenSSH's temp folder); it must exist.
    /// @return the marker, or why it could not be made.
    pub fn create(root: &Path) -> io::Result<Marker> {
        let id = crate::profiles::new_id(&[]);
        let folder = root.join(format!("{FOLDER_PREFIX}{id}"));
        std::fs::create_dir(&folder)?;
        let name = format!("{NAME_PREFIX}{id}{NAME_SUFFIX}");
        let path = folder.join(&name);
        let made = std::fs::File::create_new(&path)
            .map(drop)
            .and_then(|()| crate::local::set_hidden(&path, true).map_err(io::Error::other));
        if let Err(error) = made {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(error);
        }
        Ok(Marker { folder, path, name })
    }

    /// The marker file the drag carries.
    ///
    /// @return its path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The marker's file name, which its copy keeps.
    ///
    /// @return the name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Looks for the marker's copy from a changed path the shell reported: either the copy
    /// itself, or a folder that holds it. The original in the temp folder never counts.
    ///
    /// @param changed a file or folder that was made or changed.
    /// @return the copy's path, or None when the path has nothing to do with the marker.
    pub fn copy_at(&self, changed: &Path) -> Option<PathBuf> {
        let named_like_marker = changed
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&self.name));
        let candidate = if named_like_marker {
            changed.to_path_buf()
        } else {
            changed.join(&self.name)
        };
        let is_original = candidate
            .parent()
            .is_some_and(|parent| same_path(parent, &self.folder));
        if is_original || !candidate.is_file() {
            return None;
        }
        Some(candidate)
    }
}

impl Drop for Marker {
    fn drop(&mut self) {
        // A folder still held open by Explorer stays until the instance folder goes.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Removes the copy of a marker that a drop left in a folder.
///
/// @param copy the copy, as [`Marker::copy_at`] found it.
/// @return true when it is gone (also when it was gone already), false while it cannot be
///   removed yet (Explorer may still hold it open).
pub fn remove_copy(copy: &Path) -> bool {
    match std::fs::remove_file(copy) {
        Ok(()) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// Tells whether two paths name the same folder, ignoring case and a trailing separator, as
/// Windows does.
///
/// @param one a path.
/// @param other another path.
/// @return true when they are the same.
fn same_path(one: &Path, other: &Path) -> bool {
    comparable(one) == comparable(other)
}

/// Writes a path the way [`same_path`] compares it: backslashes, no trailing one, lower case.
///
/// @param path the path.
/// @return the text to compare.
fn comparable(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{Marker, remove_copy};
    use std::os::windows::fs::MetadataExt;
    use std::path::PathBuf;

    /// A scratch folder, removed after the test.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-marker-{}",
                crate::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&path).unwrap();
            Scratch(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The names of the entries of a folder.
    fn names(folder: &std::path::Path) -> Vec<String> {
        std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_marker_is_an_empty_hidden_file_in_a_folder_of_its_own() {
        let root = Scratch::new();
        let marker = Marker::create(&root.0).unwrap();
        let metadata = std::fs::metadata(marker.path()).unwrap();
        assert_eq!(metadata.len(), 0);
        // FILE_ATTRIBUTE_HIDDEN.
        assert_ne!(metadata.file_attributes() & 2, 0);
        assert!(
            marker.name().starts_with("penssh-drop-"),
            "{}",
            marker.name()
        );
        let folder = marker.path().parent().unwrap().to_path_buf();
        assert_ne!(folder, root.0);
        assert_eq!(names(&folder), vec![marker.name().to_owned()]);
    }

    #[test]
    fn dropping_a_marker_leaves_nothing_in_the_temp_folder() {
        let root = Scratch::new();
        let marker = Marker::create(&root.0).unwrap();
        assert_eq!(names(&root.0).len(), 1);
        drop(marker);
        assert!(names(&root.0).is_empty());
    }

    #[test]
    fn two_markers_have_different_names() {
        let root = Scratch::new();
        let one = Marker::create(&root.0).unwrap();
        let other = Marker::create(&root.0).unwrap();
        assert_ne!(one.name(), other.name());
    }

    #[test]
    fn the_copy_is_found_from_its_own_path_or_from_its_folder() {
        let root = Scratch::new();
        let target = Scratch::new();
        let marker = Marker::create(&root.0).unwrap();
        // Nothing copied yet.
        assert_eq!(marker.copy_at(&target.0), None);
        let copy = target.0.join(marker.name());
        std::fs::copy(marker.path(), &copy).unwrap();
        assert_eq!(marker.copy_at(&copy), Some(copy.clone()));
        assert_eq!(marker.copy_at(&target.0), Some(copy));
        // The name is compared as Windows does, without case.
        let upper = target.0.join(marker.name().to_uppercase());
        assert_eq!(marker.copy_at(&upper), Some(upper));
        // Other files in the folder are not the marker.
        let other = target.0.join("photo.jpg");
        std::fs::write(&other, b"x").unwrap();
        assert_eq!(marker.copy_at(&other), None);
    }

    #[test]
    fn the_original_marker_is_never_taken_for_its_copy() {
        let root = Scratch::new();
        let marker = Marker::create(&root.0).unwrap();
        let original = marker.path().to_path_buf();
        assert_eq!(marker.copy_at(&original), None);
        assert_eq!(marker.copy_at(original.parent().unwrap()), None);
    }

    #[test]
    fn removing_the_copy_leaves_the_target_folder_as_it_was() {
        let root = Scratch::new();
        let target = Scratch::new();
        std::fs::write(target.0.join("keep.txt"), b"x").unwrap();
        let marker = Marker::create(&root.0).unwrap();
        let copy = target.0.join(marker.name());
        std::fs::copy(marker.path(), &copy).unwrap();
        assert!(remove_copy(&copy));
        assert_eq!(names(&target.0), vec!["keep.txt".to_owned()]);
        // Gone already counts as removed.
        assert!(remove_copy(&copy));
    }

    #[test]
    fn a_copy_held_open_is_removed_once_it_is_closed() {
        use std::os::windows::fs::OpenOptionsExt;
        let target = Scratch::new();
        let copy = target.0.join("penssh-drop-0000000000000000.tmp");
        std::fs::write(&copy, b"").unwrap();
        // Open without sharing delete, as a copy that is still being written.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&copy)
            .unwrap();
        assert!(!remove_copy(&copy));
        assert!(copy.exists());
        drop(held);
        assert!(remove_copy(&copy));
        assert!(!copy.exists());
    }
}
