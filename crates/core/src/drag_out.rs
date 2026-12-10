//! The disk side of dragging remote rows out to Explorer (docs/spec.md, Milestone 7,
//! "Dragging to Explorer").
//!
//! The SFTP window drags one empty, hidden file (a [`Marker`]) so that Explorer shows its drag
//! cursor, but it never lets the drop happen: when the mouse button comes up it finds the
//! folder under the pointer itself ([`drop_folder`]), cancels the drag and downloads into that
//! folder with the normal Download command. Explorer never copies anything, so nothing can be
//! left behind in the target.
//!
//! The marker lives in its own folder under this PenSSH's temp folder
//! (`%LOCALAPPDATA%\penssh\temp\<instance>\drag-<16 hex>\penssh-drop-<16 hex>.tmp`), so it goes
//! with the instance folder even after a crash. Dropping a [`Marker`] removes that folder.
//! Every function blocks on the disk, but only for one small file or folder.

use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The start of a marker file's name.
const NAME_PREFIX: &str = "penssh-drop-";
/// The end of a marker file's name.
const NAME_SUFFIX: &str = ".tmp";
/// The start of the name of the folder that holds a marker.
const FOLDER_PREFIX: &str = "drag-";
/// The start of the name of the file that checks a folder can be written to.
const PROBE_PREFIX: &str = "penssh-probe-";
/// `FILE_ATTRIBUTE_HIDDEN`.
const ATTRIBUTE_HIDDEN: u32 = 0x2;
/// `FILE_FLAG_DELETE_ON_CLOSE`: Windows deletes the file when its handle closes, also when the
/// process ends.
const DELETE_ON_CLOSE: u32 = 0x0400_0000;

/// One drag's marker file, removed with its folder when dropped.
#[derive(Debug)]
pub struct Marker {
    folder: PathBuf,
    path: PathBuf,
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
        let path = folder.join(format!("{NAME_PREFIX}{id}{NAME_SUFFIX}"));
        let made = std::fs::File::create_new(&path)
            .map(drop)
            .and_then(|()| crate::local::set_hidden(&path, true).map_err(io::Error::other));
        if let Err(error) = made {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(error);
        }
        Ok(Marker { folder, path })
    }

    /// The marker file the drag carries.
    ///
    /// @return its path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Marker {
    fn drop(&mut self) {
        // A folder still held open by another program stays until the instance folder goes.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Finds the local folder a drop on Explorer or the desktop goes to, from what is under the
/// pointer: the folder the view shows (its background), or a folder item in it. An item that
/// is not a folder on a disk (a file, a zip, a shortcut, a program, a virtual item), a name
/// that is not a plain name, and a folder that cannot be written to (Program Files without
/// admin rights) give no folder, so the window asks with the folder picker instead.
///
/// Folders never hide an extension in Explorer, so a folder item's shown name is its real
/// name; an item shown without its extension is a file and does not match.
///
/// @param view_folders the folders the view shows (one for an Explorer window, the user's and
///   the public desktop for the desktop), in the order they are tried.
/// @param item the shown name of the item under the pointer, or None for the background.
/// @param can_write tells whether a folder can be written to ([`can_write_in`]).
/// @return the folder, or None.
pub fn drop_folder(
    view_folders: &[PathBuf],
    item: Option<&str>,
    can_write: fn(&Path) -> bool,
) -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = match item {
        None => view_folders.to_vec(),
        Some(name) if is_plain_name(name) => view_folders
            .iter()
            .map(|folder| folder.join(name))
            .collect(),
        Some(_) => return None,
    };
    candidates
        .into_iter()
        .find(|folder| folder.is_dir())
        .filter(|folder| can_write(folder))
}

/// Tells whether a folder can be written to, by making a hidden file in it that Windows deletes
/// as soon as it is closed (also when PenSSH ends at that moment).
///
/// @param folder the folder.
/// @return true when a file could be made there.
pub fn can_write_in(folder: &Path) -> bool {
    let probe = folder.join(format!(
        "{PROBE_PREFIX}{}{NAME_SUFFIX}",
        crate::profiles::new_id(&[])
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .attributes(ATTRIBUTE_HIDDEN)
        .custom_flags(DELETE_ON_CLOSE)
        .open(probe)
        .is_ok()
}

/// Tells whether a shown name is one plain file name: not empty, no separators, not `.` or
/// `..`, and none of the characters Windows forbids in names.
///
/// @param name the name.
/// @return true for a plain name.
fn is_plain_name(name: &str) -> bool {
    const FORBIDDEN: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    !name.is_empty() && name != "." && name != ".." && !name.contains(FORBIDDEN)
}

#[cfg(test)]
mod tests {
    use super::{Marker, can_write_in, drop_folder};
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    /// A scratch folder, removed after the test.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-drag-out-{}",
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
    fn names(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn writable(_folder: &Path) -> bool {
        true
    }

    fn read_only(_folder: &Path) -> bool {
        false
    }

    #[test]
    fn a_marker_is_an_empty_hidden_file_in_a_folder_of_its_own() {
        let root = Scratch::new();
        let marker = Marker::create(&root.0).unwrap();
        let metadata = std::fs::metadata(marker.path()).unwrap();
        assert_eq!(metadata.len(), 0);
        // FILE_ATTRIBUTE_HIDDEN.
        assert_ne!(metadata.file_attributes() & 2, 0);
        let folder = marker.path().parent().unwrap().to_path_buf();
        assert_ne!(folder, root.0);
        assert_eq!(names(&folder).len(), 1);
    }

    #[test]
    fn dropping_a_marker_leaves_nothing_in_the_temp_folder() {
        let root = Scratch::new();
        let marker = Marker::create(&root.0).unwrap();
        let other = Marker::create(&root.0).unwrap();
        assert_ne!(marker.path(), other.path());
        assert_eq!(names(&root.0).len(), 2);
        drop(marker);
        drop(other);
        assert!(names(&root.0).is_empty());
    }

    #[test]
    fn the_background_of_a_view_is_its_folder() {
        let view = Scratch::new();
        let found = drop_folder(std::slice::from_ref(&view.0), None, writable);
        assert_eq!(found, Some(view.0.clone()));
    }

    #[test]
    fn a_folder_item_is_the_folder_inside_the_view() {
        let view = Scratch::new();
        std::fs::create_dir(view.0.join("Holiday 2026")).unwrap();
        let found = drop_folder(
            std::slice::from_ref(&view.0),
            Some("Holiday 2026"),
            writable,
        );
        assert_eq!(found, Some(view.0.join("Holiday 2026")));
    }

    #[test]
    fn files_zips_shortcuts_programs_and_virtual_items_give_no_folder() {
        let view = Scratch::new();
        for file in [
            "notes.txt",
            "photos.zip",
            "Tool.lnk",
            "setup.exe",
            "run.bat",
        ] {
            std::fs::write(view.0.join(file), b"x").unwrap();
        }
        let views = std::slice::from_ref(&view.0);
        for shown in [
            "notes.txt",
            "photos.zip",
            "setup.exe",
            "run.bat",
            // Shown without their extensions.
            "photos",
            "Tool",
            "setup",
            // Items that are not on the disk (Recycle Bin, This PC).
            "Recycle Bin",
        ] {
            assert_eq!(drop_folder(views, Some(shown), writable), None, "{shown}");
        }
    }

    #[test]
    fn names_that_are_not_plain_never_leave_the_view() {
        let view = Scratch::new();
        std::fs::create_dir(view.0.join("inner")).unwrap();
        let views = std::slice::from_ref(&view.0);
        for shown in ["", ".", "..", r"..\inner", "inner/..", r"C:\Windows", "a:b"] {
            assert_eq!(drop_folder(views, Some(shown), writable), None, "{shown:?}");
        }
    }

    #[test]
    fn the_desktop_looks_in_the_users_and_the_public_desktop() {
        let own = Scratch::new();
        let public = Scratch::new();
        std::fs::create_dir(public.0.join("Shared")).unwrap();
        let views = [own.0.clone(), public.0.clone()];
        assert_eq!(
            drop_folder(&views, Some("Shared"), writable),
            Some(public.0.join("Shared"))
        );
        // The background is the user's own desktop.
        assert_eq!(drop_folder(&views, None, writable), Some(own.0.clone()));
    }

    #[test]
    fn a_folder_that_cannot_be_written_to_gives_no_folder() {
        let view = Scratch::new();
        std::fs::create_dir(view.0.join("Program Files")).unwrap();
        let views = std::slice::from_ref(&view.0);
        assert_eq!(drop_folder(views, None, read_only), None);
        assert_eq!(drop_folder(views, Some("Program Files"), read_only), None);
    }

    #[test]
    fn a_view_that_is_not_a_folder_on_a_disk_gives_no_folder() {
        let view = Scratch::new();
        let zip = view.0.join("photos.zip");
        std::fs::write(&zip, b"PK").unwrap();
        assert_eq!(drop_folder(&[zip], None, writable), None);
        assert_eq!(drop_folder(&[], None, writable), None);
        assert_eq!(drop_folder(&[view.0.join("gone")], None, writable), None);
    }

    #[test]
    fn the_write_check_leaves_nothing_behind() {
        let folder = Scratch::new();
        assert!(can_write_in(&folder.0));
        assert!(names(&folder.0).is_empty());
        assert!(!can_write_in(&folder.0.join("missing")));
    }
}
