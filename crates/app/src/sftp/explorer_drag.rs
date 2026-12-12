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
//! and the item under the pointer (through UI Automation), without touching the disk. It then
//! cancels the OLE drop, so Explorer never copies anything. Core finds the folder on a thread of
//! its own (`penssh_core::drag_out::find_in_background`), and the window downloads into it with
//! the normal Download command. Anything that is not a folder on a disk opens the "Download to…"
//! picker; Escape or a drop on another PenSSH window does nothing. Coming back over the window
//! with the button still down ends the OLE drag and hands the drag back to the window.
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
    /// Dropped on a folder view: core finds the folder (`drag_out::find_in_background`), then
    /// the rows are downloaded there, or the picker asks when there is none.
    Find {
        view_folders: Vec<PathBuf>,
        /// The shown name of the item under the pointer, or None for the background.
        item: Option<String>,
    },
    /// Dropped where no folder can be found: ask with the folder picker.
    Picker,
    /// The pointer came back over the window with the button still down: the drag goes on
    /// inside the window, as the drag of screen 2.9.
    Back,
    /// Escape, or a drop on another PenSSH window: nothing.
    Nothing,
    /// Windows could not start the drag: nothing.
    Failed,
}

/// Decides what a drop at a place leads to. Touches nothing: the disk is looked at later, off
/// the UI thread.
///
/// @param hit what is under the pointer.
/// @return what the window does.
pub fn decide(hit: &ShellHit) -> DragOutcome {
    let item = match (&hit.place, &hit.item) {
        (DropPlace::Penssh, _) => return DragOutcome::Nothing,
        (DropPlace::Elsewhere, _) | (DropPlace::Shell, HitItem::Other) => {
            return DragOutcome::Picker;
        }
        (DropPlace::Shell, HitItem::Background) => None,
        (DropPlace::Shell, HitItem::Item(name)) => Some(name.clone()),
    };
    if hit.view_folders.is_empty() {
        return DragOutcome::Picker;
    }
    DragOutcome::Find {
        view_folders: hit.view_folders.clone(),
        item,
    }
}

/// The Win32 side of a drag out of the window, so tests can stand in for Explorer. Send, as the
/// window lives in a shared cell its native window draws (`sftp_viewport`).
pub trait Shell: Send {
    /// Runs the OLE drag of a file until the user drops or cancels it, and notes what is under
    /// the pointer. Blocks the UI thread, like a modal dialog; the window's pointer is released
    /// afterwards. The drop itself is always cancelled: nothing is copied anywhere.
    ///
    /// @param file the marker file to drag.
    /// @return how the drag ended.
    fn drag(&mut self, file: &Path) -> DragOutcome;
}

#[cfg(test)]
mod tests {
    use super::{DragOutcome, DropPlace, HitItem, ShellHit, decide, place_of};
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
    fn the_background_and_items_of_a_folder_view_are_looked_up_later() {
        let background = hit(DropPlace::Shell, &[r"D:\Photos"], HitItem::Background);
        assert_eq!(
            decide(&background),
            DragOutcome::Find {
                view_folders: vec![PathBuf::from(r"D:\Photos")],
                item: None
            }
        );
        let desktop = [r"C:\Users\me\Desktop", r"C:\Users\Public\Desktop"];
        let item = hit(
            DropPlace::Shell,
            &desktop,
            HitItem::Item("Holiday".to_owned()),
        );
        assert_eq!(
            decide(&item),
            DragOutcome::Find {
                view_folders: desktop.iter().map(PathBuf::from).collect(),
                item: Some("Holiday".to_owned())
            }
        );
    }

    #[test]
    fn a_view_without_a_folder_on_a_disk_opens_the_picker() {
        // This PC, a phone, a library, inside a zip.
        let virtual_view = hit(DropPlace::Shell, &[], HitItem::Background);
        assert_eq!(decide(&virtual_view), DragOutcome::Picker);
        let virtual_item = hit(DropPlace::Shell, &[], HitItem::Item("C:".to_owned()));
        assert_eq!(decide(&virtual_item), DragOutcome::Picker);
    }

    #[test]
    fn the_folder_tree_other_apps_and_penssh_never_look_for_a_folder() {
        let tree = hit(DropPlace::Shell, &[r"D:\Photos"], HitItem::Other);
        assert_eq!(decide(&tree), DragOutcome::Picker);
        let other_app = hit(DropPlace::Elsewhere, &[r"D:\Photos"], HitItem::Background);
        assert_eq!(decide(&other_app), DragOutcome::Picker);
        let penssh = hit(DropPlace::Penssh, &[r"D:\Photos"], HitItem::Background);
        assert_eq!(decide(&penssh), DragOutcome::Nothing);
    }
}
