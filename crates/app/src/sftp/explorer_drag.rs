// Design screens: none of its own. The drag out of the window looks like the in-window drag of
// screen 2.9 until the pointer leaves the window; after that Windows draws the drag cursor. A
// found folder starts the normal download (screens 2.1b, 2.2) and a drop where no folder can be
// found opens the Windows folder picker of "Download to…" (screen 2.6).

//! Dragging remote rows out of the SFTP window onto Explorer (docs/spec.md, Milestone 7,
//! "Dragging to Explorer"). Windows only tells a drag's source where the user dropped by doing
//! the drop, so the window drags an empty marker file (`penssh_core::drag_marker`) with a
//! Win32 OLE drag. When the user drops on an Explorer folder window or the desktop, Explorer
//! copies the marker into the folder under the pointer; the shell then reports the new file,
//! the window removes it and downloads the rows into that folder with the normal Download
//! command. Any other drop opens the "Download to…" folder picker; Escape or a drop back on
//! PenSSH does nothing.
//!
//! Only the marker ever reaches Explorer, never data of ours. The Win32 side (the OLE drag and
//! the shell's change notifications) is in `crate::win::drag_out`; this file holds what can be
//! tested without a real Explorer: where a drop landed, and following one drop until its
//! marker is found and removed.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use penssh_core::drag_marker::{self, Marker};
use penssh_core::sftp::Folder;

/// How long the window waits for Explorer's copy of the marker before it opens the folder
/// picker instead.
pub const FIND_FOR: Duration = Duration::from_secs(10);
/// How long the window keeps watching for a late copy of the marker (a slow drive, a "Replace
/// or skip" question) so it can still remove it.
pub const CLEAN_FOR: Duration = Duration::from_secs(120);
/// How often the window looks at the shell's reports while a drop is followed.
pub const LOOK_EVERY: Duration = Duration::from_millis(100);

/// What kind of window the pointer was over when the mouse button came up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropPlace {
    /// An Explorer folder window or the desktop: the drop goes through.
    Shell,
    /// A window of this PenSSH: the drag is cancelled and nothing happens.
    Penssh,
    /// Any other window (another app, the taskbar): the drag is cancelled and the folder picker
    /// opens.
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

/// How an OLE drag out of the window ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragOutcome {
    /// Dropped on Explorer or the desktop, which took the marker as a copy.
    Copied,
    /// Dropped on Explorer or the desktop, which refused it (This PC, a folder without room
    /// for files).
    Refused,
    /// Released over a window of PenSSH.
    OnPenssh,
    /// Released over another app.
    Elsewhere,
    /// Escape was pressed.
    Escaped,
    /// Windows could not start the drag.
    Failed,
}

/// What the window does after an OLE drag ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterDrag {
    /// Follow the drop until the marker's copy is found.
    Follow,
    /// Ask for the folder with the "Download to…" picker.
    Picker,
    /// Nothing.
    Nothing,
}

/// Tells what follows the end of an OLE drag.
///
/// @param outcome how the drag ended.
/// @return what the window does.
pub fn after_drag(outcome: DragOutcome) -> AfterDrag {
    match outcome {
        DragOutcome::Copied => AfterDrag::Follow,
        DragOutcome::Refused | DragOutcome::Elsewhere => AfterDrag::Picker,
        DragOutcome::OnPenssh | DragOutcome::Escaped | DragOutcome::Failed => AfterDrag::Nothing,
    }
}

/// The Win32 side of a drag out of the window, so tests can stand in for Explorer.
pub trait Shell {
    /// Starts listening to the shell's reports of new and changed files, before the drag.
    ///
    /// @return false when Windows does not report them (then no drag starts).
    fn watch(&mut self) -> bool;

    /// Runs the OLE drag of a file until the user drops or cancels it. Blocks the UI thread,
    /// like a modal dialog; the window's pointer is released afterwards.
    ///
    /// @param file the marker file to drag.
    /// @return how the drag ended.
    fn drag(&mut self, file: &Path) -> DragOutcome;

    /// Takes the files and folders the shell reported as made or changed since the last call.
    ///
    /// @return their paths.
    fn changed(&mut self) -> Vec<PathBuf>;

    /// Stops listening to the shell's reports.
    fn stop_watching(&mut self);
}

/// What following a drop asks the window to do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropStep {
    /// Nothing yet: look again soon.
    Waiting,
    /// The drop landed in this local folder: download the rows there.
    Download(PathBuf),
    /// The copy was found in something that is not a folder (a zip), or not found in time:
    /// ask with the folder picker.
    Picker,
    /// The drop is done with: the copy is gone, or the window stopped waiting for it.
    Finished,
}

/// One drop on Explorer or the desktop that the window follows until the marker's copy is
/// found and removed.
#[derive(Debug)]
pub struct PendingDrop {
    /// Removed with its temp folder when the drop is done with.
    marker: Marker,
    /// The remote folder of the rows.
    pub from: Folder,
    /// The rows, as selected when the drag started.
    pub names: Vec<String>,
    /// "3 files".
    pub what: String,
    started: Instant,
    /// The copy, once seen; removed as soon as it can be.
    copy: Option<PathBuf>,
    /// The download (or the picker) was asked for: later steps only clean up.
    answered: bool,
}

impl PendingDrop {
    /// Starts following a drop.
    ///
    /// @param marker the dragged marker.
    /// @param from the remote folder of the rows.
    /// @param names the rows.
    /// @param what the rows described: "3 files".
    /// @param started when the drop happened.
    /// @return the drop.
    pub fn new(
        marker: Marker,
        from: Folder,
        names: Vec<String>,
        what: String,
        started: Instant,
    ) -> PendingDrop {
        PendingDrop {
            marker,
            from,
            names,
            what,
            started,
            copy: None,
            answered: false,
        }
    }

    /// Looks at what the shell reported and moves the drop on: finds the marker's copy,
    /// removes it, and tells the window when to download or to ask with the picker.
    ///
    /// @param now the time now.
    /// @param changed the files and folders the shell reported since the last step.
    /// @return what the window does now.
    pub fn step(&mut self, now: Instant, changed: &[PathBuf]) -> DropStep {
        let waited = now.saturating_duration_since(self.started);
        if self.copy.is_none() {
            self.copy = changed.iter().find_map(|path| self.marker.copy_at(path));
        }
        let mut step = DropStep::Waiting;
        if let Some(copy) = self.copy.clone() {
            if !self.answered {
                self.answered = true;
                step = match copy.parent() {
                    Some(folder) if folder.is_dir() => DropStep::Download(folder.to_path_buf()),
                    _ => DropStep::Picker,
                };
            }
            if drag_marker::remove_copy(&copy) && step == DropStep::Waiting {
                return DropStep::Finished;
            }
        } else if !self.answered && waited >= FIND_FOR {
            self.answered = true;
            step = DropStep::Picker;
        }
        if step == DropStep::Waiting && waited >= CLEAN_FOR {
            return DropStep::Finished;
        }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AfterDrag, CLEAN_FOR, DragOutcome, DropPlace, DropStep, FIND_FOR, PendingDrop, after_drag,
        place_of,
    };
    use penssh_core::drag_marker::Marker;
    use penssh_core::sftp::Folder;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    /// A scratch folder, removed after the test.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-drag-{}",
                penssh_core::profiles::new_id(&[])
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

    fn entries(folder: &Path) -> usize {
        std::fs::read_dir(folder).unwrap().count()
    }

    fn pending(temp: &Path, start: Instant) -> PendingDrop {
        PendingDrop::new(
            Marker::create(temp).unwrap(),
            Folder::remote(vec!["var".to_owned(), "www".to_owned()]),
            vec!["a.jpg".to_owned()],
            "1 file".to_owned(),
            start,
        )
    }

    /// Copies the drop's marker into a folder, as Explorer does on a drop.
    fn explorer_copies(following: &PendingDrop, target: &Path) -> PathBuf {
        let copy = target.join(following.marker.name());
        std::fs::copy(following.marker.path(), &copy).unwrap();
        copy
    }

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

    #[test]
    fn only_a_copy_is_followed_other_drops_ask_or_do_nothing() {
        assert_eq!(after_drag(DragOutcome::Copied), AfterDrag::Follow);
        assert_eq!(after_drag(DragOutcome::Refused), AfterDrag::Picker);
        assert_eq!(after_drag(DragOutcome::Elsewhere), AfterDrag::Picker);
        assert_eq!(after_drag(DragOutcome::OnPenssh), AfterDrag::Nothing);
        assert_eq!(after_drag(DragOutcome::Escaped), AfterDrag::Nothing);
        assert_eq!(after_drag(DragOutcome::Failed), AfterDrag::Nothing);
    }

    #[test]
    fn the_copy_reported_by_the_shell_gives_the_folder_and_is_removed() {
        let temp = Scratch::new();
        let target = Scratch::new();
        std::fs::write(target.0.join("keep.txt"), b"x").unwrap();
        let start = Instant::now();
        let mut following = pending(&temp.0, start);
        assert_eq!(following.step(start, &[]), DropStep::Waiting);
        let copy = explorer_copies(&following, &target.0);
        // Other changes elsewhere are not the marker.
        let noise = vec![temp.0.clone(), target.0.join("keep.txt")];
        assert_eq!(following.step(start, &noise), DropStep::Waiting);
        let step = following.step(start + Duration::from_secs(1), std::slice::from_ref(&copy));
        assert_eq!(step, DropStep::Download(target.0.clone()));
        assert!(!copy.exists(), "the marker's copy is removed at once");
        assert_eq!(entries(&target.0), 1);
        assert_eq!(
            following.step(start + Duration::from_secs(1), &[]),
            DropStep::Finished
        );
    }

    #[test]
    fn a_changed_folder_that_holds_the_copy_also_gives_the_folder() {
        let temp = Scratch::new();
        let target = Scratch::new();
        let start = Instant::now();
        let mut following = pending(&temp.0, start);
        let copy = explorer_copies(&following, &target.0);
        // The shell may report only that the folder changed.
        let step = following.step(start, std::slice::from_ref(&target.0));
        assert_eq!(step, DropStep::Download(target.0.clone()));
        assert!(!copy.exists());
    }

    #[test]
    fn no_copy_in_time_opens_the_picker_once_then_stops_waiting() {
        let temp = Scratch::new();
        let start = Instant::now();
        let mut following = pending(&temp.0, start);
        let just_before = start + FIND_FOR - Duration::from_millis(1);
        assert_eq!(following.step(just_before, &[]), DropStep::Waiting);
        assert_eq!(following.step(start + FIND_FOR, &[]), DropStep::Picker);
        assert_eq!(following.step(start + FIND_FOR, &[]), DropStep::Waiting);
        assert_eq!(following.step(start + CLEAN_FOR, &[]), DropStep::Finished);
    }

    #[test]
    fn a_late_copy_after_the_picker_is_still_removed_without_a_second_download() {
        let temp = Scratch::new();
        let target = Scratch::new();
        let start = Instant::now();
        let mut following = pending(&temp.0, start);
        assert_eq!(following.step(start + FIND_FOR, &[]), DropStep::Picker);
        let copy = explorer_copies(&following, &target.0);
        let late = start + FIND_FOR + Duration::from_secs(5);
        assert_eq!(
            following.step(late, std::slice::from_ref(&copy)),
            DropStep::Finished
        );
        assert!(!copy.exists());
        assert_eq!(entries(&target.0), 0);
    }

    #[test]
    fn a_copy_held_open_is_removed_on_a_later_step() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = Scratch::new();
        let target = Scratch::new();
        let start = Instant::now();
        let mut following = pending(&temp.0, start);
        let copy = explorer_copies(&following, &target.0);
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&copy)
            .unwrap();
        assert_eq!(
            following.step(start, std::slice::from_ref(&copy)),
            DropStep::Download(target.0.clone())
        );
        assert!(copy.exists());
        assert_eq!(following.step(start, &[]), DropStep::Waiting);
        drop(held);
        assert_eq!(following.step(start, &[]), DropStep::Finished);
        assert!(!copy.exists());
    }

    #[test]
    fn a_copy_inside_something_that_is_not_a_folder_asks_with_the_picker() {
        let temp = Scratch::new();
        let start = Instant::now();
        let mut following = pending(&temp.0, start);
        // As a zip folder reports it: a path below a file.
        let zip = temp.0.join("photos.zip");
        std::fs::write(&zip, b"PK").unwrap();
        let inside = zip.join(following.marker.name());
        assert_eq!(following.step(start, &[inside]), DropStep::Waiting);
        assert_eq!(following.step(start + FIND_FOR, &[]), DropStep::Picker);
    }

    #[test]
    fn the_temp_marker_is_gone_once_the_drop_is_done_with() {
        let temp = Scratch::new();
        let start = Instant::now();
        let following = pending(&temp.0, start);
        assert_eq!(entries(&temp.0), 1);
        drop(following);
        assert_eq!(entries(&temp.0), 0);
    }
}
