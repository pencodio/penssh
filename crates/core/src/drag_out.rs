//! The disk side of dragging remote rows out to Explorer (docs/spec.md, Milestone 7,
//! "Dragging to Explorer").
//!
//! The SFTP window drags one empty, hidden file (a [`Marker`]) so that Explorer shows its drag
//! cursor, but it never lets the drop happen: when the mouse button comes up it notes what is
//! under the pointer (the folders the view shows and the shown name of the item, without
//! touching the disk), cancels the drag, and asks [`find_in_background`] for the folder. The
//! window then downloads into it with the normal Download command, or asks with the folder
//! picker. Explorer never copies anything, so nothing can be left behind in the target.
//!
//! The marker lives in its own folder under this PenSSH's temp folder
//! (`%LOCALAPPDATA%\penssh\temp\<instance>\drag-<16 hex>\penssh-drop-<16 hex>.tmp`), so it goes
//! with the instance folder even after a crash. Dropping a [`Marker`] removes that folder.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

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
}

impl Marker {
    /// Makes a new empty, hidden marker file in a folder of its own. Blocks on the disk for one
    /// folder and one file in PenSSH's own temp folder.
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

/// Finds the drop folder on a thread of its own, so a slow or dead drive (a mapped network
/// folder) never holds up the window. The window looks at the answer each frame.
///
/// @param view_folders the folders the view shows ([`drop_folder`]).
/// @param item the shown name of the item under the pointer, or None for the background.
/// @return where the answer comes: the folder, or None when there is none.
pub fn find_in_background(
    view_folders: Vec<PathBuf>,
    item: Option<String>,
) -> Receiver<Option<PathBuf>> {
    let (sender, receiver) = mpsc::channel();
    // Without a thread there is no answer: the receiver then reports a closed channel, and the
    // window asks with the folder picker.
    let _ = std::thread::Builder::new()
        .name("penssh-drop-folder".to_owned())
        .spawn(move || {
            let found = drop_folder(&view_folders, item.as_deref());
            // The window may be gone by now; then nobody needs the answer.
            let _ = sender.send(found);
        });
    receiver
}

/// Finds the local folder a drop on Explorer or the desktop goes to, from what was under the
/// pointer: the folder the view shows (its background), or a folder item in it. Blocks on the
/// disk: run it through [`find_in_background`].
///
/// Explorer may hide known extensions, so the shown name of a file can equal the name of a
/// folder next to it (`photos.zip` shown as "photos" beside the folder `photos`). When any
/// entry that is not a folder has the shown name, with or without its extension, the item
/// cannot be told apart and there is no folder. Items that are not a folder on a disk (a file,
/// a zip, a shortcut, a program, a virtual item such as the Recycle Bin), and names that are not
/// plain names, give no folder either, so the window asks with the folder picker.
///
/// @param view_folders the folders the view shows (one for an Explorer window, the user's and
///   the public desktop for the desktop), in the order they are tried.
/// @param item the shown name of the item under the pointer, or None for the background.
/// @return the folder, or None.
pub fn drop_folder(view_folders: &[PathBuf], item: Option<&str>) -> Option<PathBuf> {
    let Some(name) = item else {
        return view_folders.iter().find(|folder| folder.is_dir()).cloned();
    };
    if !is_plain_name(name) {
        return None;
    }
    if view_folders
        .iter()
        .any(|folder| has_file_shown_as(folder, name))
    {
        return None;
    }
    view_folders
        .iter()
        .map(|folder| folder.join(name))
        .find(|folder| folder.is_dir())
}

/// Tells whether a folder holds an entry that is not a folder and that Explorer may show with
/// a name: its full name, or its name without the extension.
///
/// @param folder the folder.
/// @param shown the shown name.
/// @return true when there is such an entry (or the folder cannot be read).
fn has_file_shown_as(folder: &Path, shown: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        // A folder that cannot be listed is no place to drop on.
        return folder.exists();
    };
    entries.flatten().any(|entry| {
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir()) || entry.path().is_dir();
        if is_folder {
            return false;
        }
        let path = entry.path();
        name_matches(path.file_name(), shown) || name_matches(path.file_stem(), shown)
    })
}

/// Compares a part of a file name with a shown name, ignoring case as Windows does.
///
/// @param part the file name or its stem, if any.
/// @param shown the shown name.
/// @return true when they are the same.
fn name_matches(part: Option<&std::ffi::OsStr>, shown: &str) -> bool {
    part.is_some_and(|text| text.to_string_lossy().eq_ignore_ascii_case(shown))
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
    use super::{Marker, drop_folder, find_in_background};
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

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
        let found = drop_folder(std::slice::from_ref(&view.0), None);
        assert_eq!(found, Some(view.0.clone()));
    }

    #[test]
    fn a_folder_item_is_the_folder_inside_the_view() {
        let view = Scratch::new();
        std::fs::create_dir(view.0.join("Holiday 2026")).unwrap();
        let found = drop_folder(std::slice::from_ref(&view.0), Some("Holiday 2026"));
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
            assert_eq!(drop_folder(views, Some(shown)), None, "{shown}");
        }
    }

    #[test]
    fn a_file_shown_like_a_folder_next_to_it_gives_no_folder() {
        let view = Scratch::new();
        // With extensions hidden, both show as "photos" and both as "Tool".
        std::fs::write(view.0.join("photos.zip"), b"PK").unwrap();
        std::fs::create_dir(view.0.join("photos")).unwrap();
        std::fs::write(view.0.join("Tool.lnk"), b"L").unwrap();
        std::fs::create_dir(view.0.join("tool")).unwrap();
        // A folder whose name only starts like a file's is still found.
        std::fs::create_dir(view.0.join("photos 2026")).unwrap();
        let views = std::slice::from_ref(&view.0);
        assert_eq!(drop_folder(views, Some("photos")), None);
        assert_eq!(drop_folder(views, Some("Tool")), None);
        assert_eq!(
            drop_folder(views, Some("photos 2026")),
            Some(view.0.join("photos 2026"))
        );
    }

    #[test]
    fn names_that_are_not_plain_never_leave_the_view() {
        let view = Scratch::new();
        std::fs::create_dir(view.0.join("inner")).unwrap();
        let views = std::slice::from_ref(&view.0);
        for shown in ["", ".", "..", r"..\inner", "inner/..", r"C:\Windows", "a:b"] {
            assert_eq!(drop_folder(views, Some(shown)), None, "{shown:?}");
        }
    }

    #[test]
    fn the_desktop_looks_in_the_users_and_the_public_desktop() {
        let own = Scratch::new();
        let public = Scratch::new();
        std::fs::create_dir(public.0.join("Shared")).unwrap();
        let views = [own.0.clone(), public.0.clone()];
        assert_eq!(
            drop_folder(&views, Some("Shared")),
            Some(public.0.join("Shared"))
        );
        // The background is the user's own desktop.
        assert_eq!(drop_folder(&views, None), Some(own.0.clone()));
    }

    #[test]
    fn a_view_that_is_not_a_folder_on_a_disk_gives_no_folder() {
        let view = Scratch::new();
        let zip = view.0.join("photos.zip");
        std::fs::write(&zip, b"PK").unwrap();
        assert_eq!(drop_folder(&[zip], None), None);
        assert_eq!(drop_folder(&[], None), None);
        assert_eq!(drop_folder(&[view.0.join("gone")], None), None);
    }

    #[test]
    fn the_folder_is_found_on_another_thread() {
        let view = Scratch::new();
        std::fs::create_dir(view.0.join("Holiday")).unwrap();
        let answer = find_in_background(vec![view.0.clone()], Some("Holiday".to_owned()));
        let found = answer.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(found, Some(view.0.join("Holiday")));
        let answer = find_in_background(vec![view.0.clone()], Some("missing".to_owned()));
        assert_eq!(answer.recv_timeout(Duration::from_secs(10)).unwrap(), None);
    }

    #[test]
    fn nothing_is_written_in_the_view_folder() {
        let view = Scratch::new();
        std::fs::create_dir(view.0.join("Holiday")).unwrap();
        drop_folder(std::slice::from_ref(&view.0), None);
        drop_folder(std::slice::from_ref(&view.0), Some("Holiday"));
        assert_eq!(names(&view.0), ["Holiday"]);
    }
}
