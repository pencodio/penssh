// Design screens: none of its own. The drag out of the window looks like the in-window drag of
// screen 2.9 until the pointer leaves the window; after that Windows draws the drag cursor. A
// found folder starts the normal download (screens 2.1b, 2.2) and a drop where no folder can be
// found opens the Windows folder picker of "Download to…" (screen 2.6).

//! Dragging remote rows out of the SFTP window onto Explorer (docs/spec.md, Milestone 7,
//! "Dragging to Explorer").
//!
//! The window starts a Win32 OLE drag of an empty marker file (`penssh_core::drag_out`), so
//! Explorer and the desktop show their drag cursor. When the mouse button comes up, PenSSH
//! looks itself at what is under the pointer: the window (Explorer, the desktop, PenSSH or
//! another app), the folder an Explorer window or the desktop shows (through `IShellWindows`),
//! and the item under the pointer (through UI Automation). It then cancels the OLE drop, so
//! Explorer never copies anything, and downloads into the folder it found with the normal
//! Download command. Anything that is not a folder on a disk opens the "Download to…" picker;
//! Escape or a drop back on PenSSH does nothing.
//!
//! The Win32 side is in `crate::win::drag_out`; this file holds the decision, which tests feed
//! with made-up results.

use std::path::{Path, PathBuf};

/// What kind of window the pointer is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropPlace {
    /// An Explorer folder window or the desktop.
    Shell,
    /// A window of this PenSSH: a drop does nothing.
    Penssh,
    /// Any other window (another app, the taskbar): a drop opens the folder picker.
    Elsewhere,
}

/// Tells what kind of window a top-level window is.
///
/// @param class the window class name of the top-level window under the pointer.
/// @param own_process true when the window belongs to this PenSSH.
/// @return the kind of place.
pub fn place_of(class: &str, own_process: bool) -> DropPlace {
    if own_process {
        return DropPlace::Penssh;
    }
    match class {
        // File Explorer windows (with and without the folder tree), and the desktop (its icons
        // live in Progman, or in a WorkerW once the wallpaper changed).
        "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW" => DropPlace::Shell,
        _ => DropPlace::Elsewhere,
    }
}

/// What UI Automation finds under the pointer in a folder view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HitItem {
    /// The view's background (a List element): the drop goes to the view's folder.
    Background,
    /// An item of the view (a ListItem element), by its shown name.
    Item(String),
    /// Anything else: the folder tree, the address bar, a column header, nothing known.
    Other,
}

/// Everything known about the place under the pointer when the button came up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellHit {
    pub place: DropPlace,
    /// The folders the view under the pointer shows: the Explorer window's current folder
    /// (only when the pointer is inside its folder view), or the user's and the public desktop.
    /// Empty when the view shows no folder on a disk (This PC, a phone, a library, a zip).
    pub view_folders: Vec<PathBuf>,
    pub item: HitItem,
}

/// How an OLE drag out of the window ended, and what the window does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragOutcome {
    /// Dropped on a local folder: download the rows there.
    Download(PathBuf),
    /// Dropped where no folder can be found: ask with the folder picker.
    Picker,
    /// Escape, or a drop back on PenSSH: nothing.
    Nothing,
    /// Windows could not start the drag: nothing.
    Failed,
}

/// Looks a drop folder up from the folders a view shows and the shown name of the item under
/// the pointer (None for the background).
pub type FindFolder<'a> = dyn Fn(&[PathBuf], Option<&str>) -> Option<PathBuf> + 'a;

/// Decides what a drop at a place leads to.
///
/// @param hit what is under the pointer.
/// @param find_folder finds the folder from the view's folders and the item's shown name (None
///   for the background), checking it can be written to; `penssh_core::drag_out::drop_folder`
///   in the app.
/// @return what the window does.
pub fn decide(hit: &ShellHit, find_folder: &FindFolder<'_>) -> DragOutcome {
    let found = match (&hit.place, &hit.item) {
        (DropPlace::Penssh, _) => return DragOutcome::Nothing,
        (DropPlace::Elsewhere, _) | (DropPlace::Shell, HitItem::Other) => None,
        (DropPlace::Shell, HitItem::Background) => find_folder(&hit.view_folders, None),
        (DropPlace::Shell, HitItem::Item(name)) => find_folder(&hit.view_folders, Some(name)),
    };
    match found {
        Some(folder) => DragOutcome::Download(folder),
        None => DragOutcome::Picker,
    }
}

/// The Win32 side of a drag out of the window, so tests can stand in for Explorer.
pub trait Shell {
    /// Runs the OLE drag of a file until the user drops or cancels it, and finds where it was
    /// dropped. Blocks the UI thread, like a modal dialog; the window's pointer is released
    /// afterwards. The drop itself is always cancelled: nothing is copied anywhere.
    ///
    /// @param file the marker file to drag.
    /// @return how the drag ended.
    fn drag(&mut self, file: &Path) -> DragOutcome;
}

#[cfg(test)]
mod tests {
    use super::{DragOutcome, DropPlace, HitItem, ShellHit, decide, place_of};
    use std::cell::RefCell;
    use std::path::PathBuf;

    #[test]
    fn explorer_windows_and_the_desktop_take_the_drop() {
        assert_eq!(place_of("CabinetWClass", false), DropPlace::Shell);
        assert_eq!(place_of("ExploreWClass", false), DropPlace::Shell);
        assert_eq!(place_of("Progman", false), DropPlace::Shell);
        assert_eq!(place_of("WorkerW", false), DropPlace::Shell);
        assert_eq!(place_of("Shell_TrayWnd", false), DropPlace::Elsewhere);
        assert_eq!(place_of("Chrome_WidgetWin_1", false), DropPlace::Elsewhere);
        assert_eq!(place_of("Notepad", false), DropPlace::Elsewhere);
        // A PenSSH window is never a target, whatever its class.
        assert_eq!(place_of("Window Class", true), DropPlace::Penssh);
        assert_eq!(place_of("CabinetWClass", true), DropPlace::Penssh);
    }

    fn hit(place: DropPlace, folders: &[&str], item: HitItem) -> ShellHit {
        ShellHit {
            place,
            view_folders: folders.iter().map(PathBuf::from).collect(),
            item,
        }
    }

    #[test]
    fn the_background_and_folder_items_are_looked_up_in_the_views_folders() {
        let asked = RefCell::new(Vec::new());
        let find = |folders: &[PathBuf], item: Option<&str>| {
            asked
                .borrow_mut()
                .push((folders.to_vec(), item.map(str::to_owned)));
            Some(PathBuf::from(r"D:\Photos"))
        };
        let background = hit(DropPlace::Shell, &[r"D:\Photos"], HitItem::Background);
        assert_eq!(
            decide(&background, &find),
            DragOutcome::Download(PathBuf::from(r"D:\Photos"))
        );
        let item = hit(
            DropPlace::Shell,
            &[r"C:\Users\me\Desktop", r"C:\Users\Public\Desktop"],
            HitItem::Item("Holiday".to_owned()),
        );
        decide(&item, &find);
        assert_eq!(
            asked.into_inner(),
            vec![
                (vec![PathBuf::from(r"D:\Photos")], None),
                (
                    vec![
                        PathBuf::from(r"C:\Users\me\Desktop"),
                        PathBuf::from(r"C:\Users\Public\Desktop")
                    ],
                    Some("Holiday".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn no_folder_found_opens_the_picker() {
        let none = |_: &[PathBuf], _: Option<&str>| None;
        // A file, zip, program or shortcut item, a virtual view (This PC, a phone), a
        // folder that cannot be written to: the look-up finds nothing.
        let item = hit(
            DropPlace::Shell,
            &[r"D:\Photos"],
            HitItem::Item("setup.exe".to_owned()),
        );
        assert_eq!(decide(&item, &none), DragOutcome::Picker);
        let virtual_view = hit(DropPlace::Shell, &[], HitItem::Background);
        assert_eq!(decide(&virtual_view, &none), DragOutcome::Picker);
    }

    #[test]
    fn the_folder_tree_other_apps_and_penssh_never_look_for_a_folder() {
        let never = |_: &[PathBuf], _: Option<&str>| -> Option<PathBuf> {
            panic!("no folder is looked up here")
        };
        let tree = hit(DropPlace::Shell, &[r"D:\Photos"], HitItem::Other);
        assert_eq!(decide(&tree, &never), DragOutcome::Picker);
        let other_app = hit(DropPlace::Elsewhere, &[], HitItem::Background);
        assert_eq!(decide(&other_app, &never), DragOutcome::Picker);
        let penssh = hit(DropPlace::Penssh, &[], HitItem::Background);
        assert_eq!(decide(&penssh, &never), DragOutcome::Nothing);
    }
}
