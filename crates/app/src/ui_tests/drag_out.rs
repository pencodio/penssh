// Design screens: 2.9 (dragging rows out to Explorer).

//! UI tests of dragging rows out of the SFTP window to Explorer.

use super::sftp_panes::{LOCAL_SELECTED_ROW, REMOTE_FILE_ROW, drag_rows, queue_names};
use super::*;
use std::sync::Mutex;

// ---------------------------------------------------------------- dragging out to Explorer

/// A point right of the SFTP window (1100 points wide): the rows have left the window.
pub(super) const OUTSIDE_WINDOW: Pos2 = Pos2::new(1250.0, 389.0);

/// An empty temporary folder; removed on drop.
pub(super) struct EmptyFolder(pub(super) PathBuf);

impl EmptyFolder {
    /// Makes the folder.
    ///
    /// @return the folder.
    pub(super) fn new() -> EmptyFolder {
        let path = std::env::temp_dir().join(format!(
            "penssh-test-drag-out-{}",
            penssh_core::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&path).unwrap();
        EmptyFolder(path)
    }
}

impl Drop for EmptyFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What the stand-in for Explorer saw and does.
#[derive(Default)]
pub(super) struct FakeExplorer {
    /// How the next drags end, before `outcome`.
    next: std::collections::VecDeque<DragOutcome>,
    /// How the drag ends.
    outcome: Option<DragOutcome>,
    pub(super) drags: usize,
    /// The dragged file, and whether it was there during the drag.
    dragged: Option<(PathBuf, bool)>,
}

/// The stand-in for Explorer the window drags to.
pub(super) struct FakeShell(Arc<Mutex<FakeExplorer>>);

impl Shell for FakeShell {
    fn drag(&mut self, file: &Path) -> DragOutcome {
        let mut explorer = self.0.lock().unwrap();
        explorer.drags += 1;
        explorer.dragged = Some((file.to_path_buf(), file.is_file()));
        if let Some(next) = explorer.next.pop_front() {
            return next;
        }
        explorer.outcome.clone().unwrap_or(DragOutcome::Nothing)
    }
}

/// An SFTP window (screen 2.1) whose remote row composer.json is selected and that drags out
/// to a stand-in for Explorer, with its marker made in a temp folder of its own.
///
/// @param explorer the stand-in's state.
/// @param temp the window's temp folder.
/// @return the harness.
pub(super) fn drag_out_window(
    explorer: &Arc<Mutex<FakeExplorer>>,
    temp: &Path,
) -> Harness<'static, SftpWindow> {
    let mut harness = sftp_window();
    harness
        .state_mut()
        .set_shell(Box::new(FakeShell(Arc::clone(explorer))));
    harness.state_mut().allow_drag_out(temp.to_path_buf());
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness
}

/// A stand-in for Explorer whose drags end one way.
///
/// @param outcome how the drags end.
/// @return the stand-in's state.
pub(super) fn explorer_that(outcome: DragOutcome) -> Arc<Mutex<FakeExplorer>> {
    Arc::new(Mutex::new(FakeExplorer {
        outcome: Some(outcome),
        ..FakeExplorer::default()
    }))
}

/// The names in a folder.
///
/// @param folder the folder.
/// @return the names.
pub(super) fn names_in(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// A drop on the background of an Explorer window that shows a folder.
///
/// @param folder the folder.
/// @return the drag's outcome.
pub(super) fn dropped_in(folder: &Path) -> DragOutcome {
    DragOutcome::Find {
        view_folders: vec![folder.to_path_buf()],
        item: None,
    }
}

/// Runs the window until core has answered where a drop on Explorer goes.
///
/// @param harness the SFTP window.
pub(super) fn wait_for_drop_folder(harness: &mut Harness<'_, SftpWindow>) {
    let started = Instant::now();
    while harness.state().drop_lookup_pending() {
        assert!(started.elapsed() < Duration::from_secs(10), "no answer");
        std::thread::sleep(Duration::from_millis(5));
        harness.run_steps(1);
    }
    harness.run_steps(STEPS);
}

/// Presses on a row and moves the pointer to another point in ten steps, keeping the button
/// down: during a real drag out Windows takes the button-up, so egui never sees it.
///
/// @param harness the SFTP window.
/// @param from where the press is.
/// @param to where the pointer ends.
pub(super) fn drag_rows_held(harness: &mut Harness<'_, SftpWindow>, from: Pos2, to: Pos2) {
    harness.drag_at(from);
    harness.run_steps(1);
    move_held(harness, from, to);
}

/// Moves the pointer with the button down from one point to another in ten steps.
///
/// @param harness the SFTP window.
/// @param from where the pointer is.
/// @param to where it ends.
pub(super) fn move_held(harness: &mut Harness<'_, SftpWindow>, from: Pos2, to: Pos2) {
    for step in 1..=10_u8 {
        let part = f32::from(step) / 10.0;
        harness.hover_at(Pos2::new(
            from.x + (to.x - from.x) * part,
            from.y + (to.y - from.y) * part,
        ));
        harness.run_steps(1);
    }
    harness.run_steps(STEPS);
}

/// The last line of the Log tab.
///
/// @param window the SFTP window.
/// @return the text.
pub(super) fn last_log(window: &SftpWindow) -> Option<String> {
    window.snapshot().log.last().map(|line| line.text.clone())
}

#[test]
fn rows_dropped_on_an_explorer_folder_are_downloaded_there() {
    let temp = EmptyFolder::new();
    let target = EmptyFolder::new();
    let explorer = explorer_that(dropped_in(&target.0));
    let mut harness = drag_out_window(&explorer, &temp.0);
    harness.state_mut().bottom_tab = BottomTab::Log;
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    wait_for_drop_folder(&mut harness);

    assert_eq!(explorer.lock().unwrap().drags, 1);
    let (dragged, existed) = explorer.lock().unwrap().dragged.clone().unwrap();
    assert!(dragged.starts_with(&temp.0), "{dragged:?}");
    assert!(existed, "the marker is there while it is dragged");
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
    assert_eq!(
        last_log(harness.state()),
        Some(format!("Download composer.json to {}", target.0.display()))
    );
    // Nothing is left in the temp folder, and nothing was put in the target.
    assert!(names_in(&temp.0).is_empty(), "{:?}", names_in(&temp.0));
    assert!(names_in(&target.0).is_empty());
    assert!(!harness.state().drag_active());
}

#[test]
fn a_drop_on_a_folder_item_downloads_into_that_folder() {
    let temp = EmptyFolder::new();
    let view = EmptyFolder::new();
    std::fs::create_dir(view.0.join("Holiday")).unwrap();
    let explorer = explorer_that(DragOutcome::Find {
        view_folders: vec![view.0.clone()],
        item: Some("Holiday".to_owned()),
    });
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    wait_for_drop_folder(&mut harness);
    assert_eq!(harness.state().pickers_opened(), 0);
    assert_eq!(
        last_log(harness.state()),
        Some(format!(
            "Download composer.json to {}",
            view.0.join("Holiday").display()
        ))
    );
}

#[test]
fn a_drop_on_a_file_shown_like_a_folder_asks_with_the_folder_picker() {
    let temp = EmptyFolder::new();
    let view = EmptyFolder::new();
    // With extensions hidden, Explorer shows both as "photos".
    std::fs::write(view.0.join("photos.zip"), b"PK").unwrap();
    std::fs::create_dir(view.0.join("photos")).unwrap();
    let explorer = explorer_that(DragOutcome::Find {
        view_folders: vec![view.0.clone()],
        item: Some("photos".to_owned()),
    });
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    wait_for_drop_folder(&mut harness);
    assert_eq!(harness.state().pickers_opened(), 1);
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn a_drop_where_no_folder_is_found_asks_with_the_folder_picker() {
    let temp = EmptyFolder::new();
    let picked = EmptyFolder::new();
    let explorer = explorer_that(DragOutcome::Picker);
    let mut harness = drag_out_window(&explorer, &temp.0);
    harness
        .state_mut()
        .set_picked_folder(Some(picked.0.clone()));
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);

    assert_eq!(harness.state().pickers_opened(), 1);
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
    assert_eq!(
        last_log(harness.state()),
        Some(format!("Download composer.json to {}", picked.0.display()))
    );
    assert!(names_in(&temp.0).is_empty());
}

#[test]
fn cancelling_the_picker_after_a_drop_elsewhere_downloads_nothing() {
    let temp = EmptyFolder::new();
    let explorer = explorer_that(DragOutcome::Picker);
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    assert_eq!(harness.state().pickers_opened(), 1);
    assert!(harness.state().snapshot().queue.is_empty());
    assert!(names_in(&temp.0).is_empty());
}

#[test]
fn escape_a_drop_back_on_penssh_or_a_failed_drag_does_nothing() {
    for outcome in [DragOutcome::Nothing, DragOutcome::Failed] {
        let temp = EmptyFolder::new();
        let explorer = explorer_that(outcome.clone());
        let mut harness = drag_out_window(&explorer, &temp.0);
        drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);

        assert_eq!(explorer.lock().unwrap().drags, 1, "{outcome:?}");
        assert_eq!(harness.state().pickers_opened(), 0);
        assert!(harness.state().snapshot().queue.is_empty());
        assert!(names_in(&temp.0).is_empty());
        assert!(!harness.state().drag_active());
    }
}

#[test]
fn a_new_drag_out_works_right_after_the_last_one() {
    let temp = EmptyFolder::new();
    let first = EmptyFolder::new();
    let second = EmptyFolder::new();
    let explorer = explorer_that(DragOutcome::Picker);
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    explorer.lock().unwrap().outcome = Some(dropped_in(&first.0));
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    wait_for_drop_folder(&mut harness);
    explorer.lock().unwrap().outcome = Some(dropped_in(&second.0));
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    wait_for_drop_folder(&mut harness);
    assert_eq!(explorer.lock().unwrap().drags, 3);
    assert_eq!(queue_names(harness.state()).len(), 2);
    assert_eq!(
        last_log(harness.state()),
        Some(format!("Download composer.json to {}", second.0.display()))
    );
}

/// The local pane of the SFTP window, where remote rows are downloaded (screen 2.9).
pub(super) const LOCAL_PANE: Pos2 = Pos2::new(250.0, 360.0);

#[test]
fn coming_back_hands_the_drag_back_and_a_release_over_the_local_pane_downloads() {
    let temp = EmptyFolder::new();
    let explorer = explorer_that(DragOutcome::Back);
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows_held(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW);
    assert_eq!(explorer.lock().unwrap().drags, 1);
    // Still outside right after: no new drag out until the pointer was back in the window.
    assert!(harness.state().drag_active());
    assert_eq!(explorer.lock().unwrap().drags, 1);

    // Back over the local pane its drop target is live again: the release there downloads.
    move_held(&mut harness, OUTSIDE_WINDOW, LOCAL_PANE);
    assert!(harness.state().drag_active());
    harness.drop_at(LOCAL_PANE);
    harness.run_steps(STEPS);
    assert_eq!(explorer.lock().unwrap().drags, 1);
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
    assert!(!harness.state().drag_active());
    assert!(names_in(&temp.0).is_empty());
}

#[test]
fn out_back_in_and_out_again_then_a_drop_on_explorer_downloads_there() {
    let temp = EmptyFolder::new();
    let target = EmptyFolder::new();
    let explorer = explorer_that(dropped_in(&target.0));
    explorer.lock().unwrap().next.push_back(DragOutcome::Back);
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows_held(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW);
    move_held(&mut harness, OUTSIDE_WINDOW, LOCAL_PANE);
    assert_eq!(explorer.lock().unwrap().drags, 1);
    move_held(&mut harness, LOCAL_PANE, OUTSIDE_WINDOW);
    assert_eq!(explorer.lock().unwrap().drags, 2);
    wait_for_drop_folder(&mut harness);
    assert_eq!(
        last_log(harness.state()),
        Some(format!("Download composer.json to {}", target.0.display()))
    );
    assert!(names_in(&temp.0).is_empty());
}

#[test]
fn after_every_ending_a_new_drag_of_the_same_row_starts() {
    let temp = EmptyFolder::new();
    let target = EmptyFolder::new();
    for outcome in [
        DragOutcome::Nothing,
        DragOutcome::Failed,
        DragOutcome::Picker,
        dropped_in(&target.0),
    ] {
        let explorer = explorer_that(outcome.clone());
        let mut harness = drag_out_window(&explorer, &temp.0);
        // Windows takes the button-up: egui never sees the first drag end.
        drag_rows_held(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW);
        wait_for_drop_folder(&mut harness);
        assert_eq!(explorer.lock().unwrap().drags, 1, "{outcome:?}");
        assert!(!harness.state().drag_active(), "{outcome:?}");

        // The same row, dragged again: first inside the window, then out.
        drag_rows_held(&mut harness, REMOTE_FILE_ROW, LOCAL_PANE);
        assert!(harness.state().drag_active(), "{outcome:?}");
        move_held(&mut harness, LOCAL_PANE, OUTSIDE_WINDOW);
        assert_eq!(explorer.lock().unwrap().drags, 2, "{outcome:?}");
    }
    assert!(names_in(&temp.0).is_empty());
}

#[test]
fn no_drag_out_while_not_connected() {
    let temp = EmptyFolder::new();
    let target = EmptyFolder::new();
    let explorer = explorer_that(dropped_in(&target.0));
    let mut harness = drag_out_window(&explorer, &temp.0);
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.connection = ConnectionState::Failed {
            reason: "Connection refused.".to_owned(),
        };
    });
    harness.run_steps(STEPS);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    assert_eq!(explorer.lock().unwrap().drags, 0);
    assert!(names_in(&temp.0).is_empty());
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn local_rows_dragged_out_of_the_window_start_no_drag_to_explorer() {
    let temp = EmptyFolder::new();
    let target = EmptyFolder::new();
    let explorer = explorer_that(dropped_in(&target.0));
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows(
        &mut harness,
        LOCAL_SELECTED_ROW,
        Pos2::new(-150.0, 323.0),
        false,
    );
    assert_eq!(explorer.lock().unwrap().drags, 0);
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn a_drop_on_a_folder_without_a_drive_letter_shows_the_error_banner() {
    let temp = EmptyFolder::new();
    // Explorer can show a network share; the window downloads only to drive letters.
    let explorer = explorer_that(DragOutcome::Picker);
    let mut harness = drag_out_window(&explorer, &temp.0);
    harness
        .state_mut()
        .set_picked_folder(Some(PathBuf::from(r"\\server\share\photos")));
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    assert!(harness.state().snapshot().queue.is_empty());
    let error = harness.state().snapshot().error.clone();
    assert_eq!(
        error.map(|banner| (banner.title, banner.reason)),
        Some((
            "Could not download to that folder.".to_owned(),
            "Pick a folder on a drive with a letter.".to_owned()
        ))
    );
    assert!(names_in(&temp.0).is_empty());
}
