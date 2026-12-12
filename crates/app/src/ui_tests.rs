//! Tests that drive the windows the way a user does, with egui_kittest: clicks, keys and drags.

use eframe::egui::{
    DroppedFile, DroppedFileHandle, Event, HoveredFile, Key, Modifiers, PointerButton, Pos2, Rect,
    Vec2, ViewportCommand, ViewportId,
};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use penssh_core::agent::{AgentCommand, TerminalOutcome, TerminalRequest};
use penssh_core::fixtures;
use penssh_core::openssh::{LaunchResult, OpenSshTools};
use penssh_core::other_programs::OtherPrograms;
use penssh_core::other_programs::access::{AccessCommand, AccessView, AllowScope};
use penssh_core::places::BookmarkList;
use penssh_core::sftp::permissions::BitBox;
use penssh_core::sftp::{ConnectionState, Folder, ListKind, Listing};
use penssh_core::terminal::SshFound;
use penssh_core::transfer::Direction;
use penssh_core::transfer::conflict::{ClashAnswer, FileExistsQuestion};
use penssh_core::transfer::queue::{RowButton, RowState};

use crate::main_window::about::{self, OpenTarget};
use crate::main_window::quit::{self, BusyWindow, QuitAnswer};
use crate::main_window::{MainAction, MainDialog, MainWindow, StatusBar};
use crate::sftp::explorer_drag::{DragOutcome, Shell};
use crate::sftp::permissions_dialog::PermissionsDialog;
use crate::sftp::queue_view;
use crate::sftp::transfer_dialogs::{
    self, CloseAnswer, CloseBusyInfo, EditChangedInfo, EditChoice, FileExistsAnswer, FileFacts,
};
use crate::sftp::window::{SftpDialog, SftpWindow};

/// Frames to run after an input; the spinner and menus keep asking for more, so the harness
/// never settles by itself.
const STEPS: usize = 4;

/// An SFTP window with the fixtures, as on screen 2.1.
///
/// @return the harness.
fn sftp_window() -> Harness<'static, SftpWindow> {
    Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut SftpWindow| {
                window.show(ui);
            },
            SftpWindow::with_fixtures("web-01"),
        )
}

/// The main window with the fixtures, as on screen 1.1.
///
/// @return the harness.
fn main_window() -> Harness<'static, MainWindow> {
    Harness::builder()
        .with_size([900.0, 600.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut MainWindow| {
                window.show(ui);
            },
            MainWindow::with_fixtures(),
        )
}

/// Clicks a mouse button at a point.
///
/// @param harness the window.
/// @param pos the point.
/// @param button the button.
fn click_at<State>(harness: &mut Harness<'_, State>, pos: Pos2, button: PointerButton) {
    harness.event(Event::PointerMoved(pos));
    harness.run_steps(1);
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    harness.run_steps(STEPS);
}

/// The names of the selected rows of a pane.
///
/// @param window the SFTP window.
/// @param local true for the local pane.
/// @return the names.
fn selected(window: &SftpWindow, local: bool) -> Vec<String> {
    window
        .pane_state(local)
        .rows
        .iter()
        .filter(|row| row.selected)
        .map(|row| row.name.clone())
        .collect()
}

/// Clicks the Delete button of the local pane (the first of the two pane buttons).
///
/// @param harness the SFTP window.
fn click_local_delete(harness: &mut Harness<'_, SftpWindow>) {
    if let Some(button) = harness.get_all_by_label("Delete").next() {
        button.click();
    }
}

#[test]
fn delete_from_the_local_pane_removes_the_selection_after_confirming() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = harness.state().pane_state(true).rows.len();
    click_local_delete(&mut harness);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Delete));

    // The two pane buttons and the dialog button share the label; the dialog's is drawn last.
    let buttons = harness.get_all_by_label("Delete").count();
    assert_eq!(buttons, 3);
    if let Some(button) = harness.get_all_by_label("Delete").last() {
        button.click();
    }
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().pane_state(true).rows.len(), before - 3);
}

#[test]
fn escape_closes_the_delete_dialog_without_deleting() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = harness.state().pane_state(true).rows.len();
    click_local_delete(&mut harness);
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().pane_state(true).rows.len(), before);
}

#[test]
fn arrow_keys_move_the_selection() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.key_press(Key::ArrowDown);
    harness.run_steps(STEPS);
    harness.key_press(Key::ArrowDown);
    harness.run_steps(STEPS);
    assert_eq!(
        selected(harness.state(), true),
        vec!["Screenshots".to_owned()]
    );
    harness.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    harness.run_steps(STEPS);
    assert_eq!(selected(harness.state(), true).len(), 2);
}

#[test]
fn f2_renames_the_row_under_the_cursor() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.key_press(Key::Home);
    harness.run_steps(STEPS);
    harness.key_press(Key::F2);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Name));
    // The whole folder name starts selected, so typing replaces it.
    harness.event(Event::Text("Trips".to_owned()));
    harness.run_steps(STEPS);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    let names: Vec<&str> = harness
        .state()
        .pane_state(true)
        .rows
        .iter()
        .map(|row| row.name.as_str())
        .collect();
    assert!(names.contains(&"Trips"));
    assert!(!names.contains(&"Holiday"));
}

#[test]
fn right_click_opens_a_menu_that_escape_closes() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // The fourth local row (a selected photo) on screen 2.1.
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Secondary,
    );
    assert!(harness.state().menu_open());
    assert_eq!(selected(harness.state(), true).len(), 3);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(!harness.state().menu_open());
}

#[test]
fn a_click_selects_one_row_and_ctrl_click_adds_one() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(0)),
        PointerButton::Primary,
    );
    assert_eq!(selected(harness.state(), true), vec!["Holiday".to_owned()]);
    // Ctrl held down while clicking the second row.
    harness.event(Event::ModifiersChanged(Modifiers::COMMAND));
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(1)),
        PointerButton::Primary,
    );
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    assert_eq!(selected(harness.state(), true).len(), 2);
}

/// Tells whether a button or menu line is off.
///
/// @param harness the SFTP window.
/// @param label the text of the button or line.
/// @return true when it is greyed out.
fn is_off(harness: &Harness<'_, SftpWindow>, label: &str) -> bool {
    harness.get_by_label(label).accesskit_node().is_disabled()
}

/// The ids of the Queue tab's rows.
///
/// @param window the SFTP window.
/// @return the ids in queue order.
fn queue_ids(window: &SftpWindow) -> Vec<u64> {
    window.snapshot().queue.iter().map(|row| row.id).collect()
}

/// The names of the Queue tab's rows.
///
/// @param window the SFTP window.
/// @return the names in queue order.
fn queue_names(window: &SftpWindow) -> Vec<String> {
    window
        .snapshot()
        .queue
        .iter()
        .map(|row| row.name.clone())
        .collect()
}

/// Presses on a row, moves the pointer to another point in ten steps and optionally presses
/// Escape, then releases the button there.
///
/// @param harness the SFTP window.
/// @param from where the press is.
/// @param to where the button is released.
/// @param escape true to press Escape just before the release.
fn drag_rows(harness: &mut Harness<'_, SftpWindow>, from: Pos2, to: Pos2, escape: bool) {
    harness.drag_at(from);
    harness.run_steps(1);
    for step in 1..=10_u8 {
        let part = f32::from(step) / 10.0;
        harness.hover_at(Pos2::new(
            from.x + (to.x - from.x) * part,
            from.y + (to.y - from.y) * part,
        ));
        harness.run_steps(1);
    }
    if escape {
        harness.key_press(Key::Escape);
        harness.run_steps(1);
    }
    harness.drop_at(to);
    harness.run_steps(STEPS);
}

/// The screen position of the local row of a selected photo (screen 2.1).
const LOCAL_SELECTED_ROW: Pos2 = Pos2::new(150.0, row_y(4));
/// The screen position of the remote row of composer.json (screen 2.1).
const REMOTE_FILE_ROW: Pos2 = Pos2::new(700.0, row_y(5));

#[test]
fn upload_is_on_with_a_local_selection_and_download_waits_for_a_server_selection() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    assert!(!is_off(&harness, "Upload"));
    assert!(is_off(&harness, "Download"));
    harness.get_by_label("Download").hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("Select files on the server first.")
            .is_some(),
        "the off Download shows why"
    );

    // Selecting a file on the server turns Download on.
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    assert!(!is_off(&harness, "Download"));
}

#[test]
fn upload_sends_the_local_selection_and_shows_the_queue_tab() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.state_mut().bottom_tab = 1;
    harness.get_by_label("Upload").click();
    harness.run_steps(STEPS);
    assert_eq!(
        queue_names(harness.state()),
        [
            "IMG_20261124_181530.jpg",
            "IMG_20261124_181611.jpg",
            "IMG_20261124_181744.jpg"
        ]
    );
    assert_eq!(harness.state().bottom_tab(), 0);
    let last = harness
        .state()
        .snapshot()
        .log
        .last()
        .map(|line| line.text.clone());
    assert_eq!(last.as_deref(), Some("Upload 3 files to /var/www/shop"));
}

#[test]
fn download_sends_the_server_selection_to_the_local_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness.state_mut().bottom_tab = 1;
    harness.get_by_label("Download").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
    assert_eq!(harness.state().bottom_tab(), 0);
    let last = harness
        .state()
        .snapshot()
        .log
        .last()
        .map(|line| line.text.clone());
    assert_eq!(
        last.as_deref(),
        Some("Download composer.json to D:\\Photos\\2026")
    );
}

#[test]
fn the_transfer_buttons_say_not_connected_while_disconnected() {
    let mut harness = sftp_screen("2.5");
    assert!(is_off(&harness, "Upload"));
    assert!(is_off(&harness, "Download"));
    harness.get_by_label("Upload").hover();
    harness.run_steps(STEPS * 4);
    assert!(harness.query_by_label("Not connected.").is_some());
    let before = queue_ids(harness.state());
    harness.get_by_label("Upload").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), before);
}

#[test]
fn the_local_row_menu_uploads_to_the_remote_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, LOCAL_SELECTED_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Upload to /var/www/shop"));
    // Local rows have no "Download to…".
    assert!(harness.query_by_label("Download to…").is_none());
    harness.get_by_label("Upload to /var/www/shop").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_names(harness.state()).len(), 3);
    assert_eq!(harness.state().bottom_tab(), 0);
    assert!(!harness.state().menu_open());
}

#[test]
fn the_remote_row_menu_has_both_download_lines() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Download to D:\\Photos\\2026"));
    assert!(!is_off(&harness, "Download to…"));
    assert!(harness.query_by_label("Upload to /var/www/shop").is_none());
    harness.get_by_label("Download to D:\\Photos\\2026").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
}

#[test]
fn dragging_local_rows_onto_the_remote_pane_starts_an_upload() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    harness.state_mut().bottom_tab = 1;
    drag_rows(
        &mut harness,
        LOCAL_SELECTED_ROW,
        Pos2::new(800.0, row_y(4)),
        false,
    );
    assert_eq!(queue_names(harness.state()).len(), 3);
    assert_eq!(harness.state().bottom_tab(), 0);
}

#[test]
fn dragging_server_rows_onto_the_local_pane_starts_a_download() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    drag_rows(
        &mut harness,
        REMOTE_FILE_ROW,
        Pos2::new(200.0, row_y(5)),
        false,
    );
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
}

#[test]
fn dropping_on_the_pane_the_rows_came_from_starts_nothing() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    drag_rows(
        &mut harness,
        LOCAL_SELECTED_ROW,
        Pos2::new(300.0, 420.0),
        false,
    );
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn escape_cancels_a_drag_and_nothing_is_dropped() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    drag_rows(
        &mut harness,
        LOCAL_SELECTED_ROW,
        Pos2::new(800.0, row_y(4)),
        true,
    );
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn a_drag_while_disconnected_starts_nothing() {
    let mut harness = sftp_screen("2.5");
    let before = queue_ids(harness.state());
    drag_rows(
        &mut harness,
        Pos2::new(150.0, 380.0),
        Pos2::new(800.0, 380.0),
        false,
    );
    assert_eq!(queue_ids(harness.state()), before);
}

// ---------------------------------------------------------------- dragging out to Explorer

/// A point right of the SFTP window (1100 points wide): the rows have left the window.
const OUTSIDE_WINDOW: Pos2 = Pos2::new(1250.0, 389.0);

/// An empty temporary folder; removed on drop.
struct EmptyFolder(PathBuf);

impl EmptyFolder {
    /// Makes the folder.
    ///
    /// @return the folder.
    fn new() -> EmptyFolder {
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
struct FakeExplorer {
    /// How the next drags end, before `outcome`.
    next: std::collections::VecDeque<DragOutcome>,
    /// How the drag ends.
    outcome: Option<DragOutcome>,
    drags: usize,
    /// The dragged file, and whether it was there during the drag.
    dragged: Option<(PathBuf, bool)>,
}

/// The stand-in for Explorer the window drags to.
struct FakeShell(Rc<RefCell<FakeExplorer>>);

impl Shell for FakeShell {
    fn drag(&mut self, file: &Path) -> DragOutcome {
        let mut explorer = self.0.borrow_mut();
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
fn drag_out_window(
    explorer: &Rc<RefCell<FakeExplorer>>,
    temp: &Path,
) -> Harness<'static, SftpWindow> {
    let mut harness = sftp_window();
    harness
        .state_mut()
        .set_shell(Box::new(FakeShell(Rc::clone(explorer))));
    harness.state_mut().allow_drag_out(temp.to_path_buf());
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness
}

/// A stand-in for Explorer whose drags end one way.
///
/// @param outcome how the drags end.
/// @return the stand-in's state.
fn explorer_that(outcome: DragOutcome) -> Rc<RefCell<FakeExplorer>> {
    Rc::new(RefCell::new(FakeExplorer {
        outcome: Some(outcome),
        ..FakeExplorer::default()
    }))
}

/// The names in a folder.
///
/// @param folder the folder.
/// @return the names.
fn names_in(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// A drop on the background of an Explorer window that shows a folder.
///
/// @param folder the folder.
/// @return the drag's outcome.
fn dropped_in(folder: &Path) -> DragOutcome {
    DragOutcome::Find {
        view_folders: vec![folder.to_path_buf()],
        item: None,
    }
}

/// Runs the window until core has answered where a drop on Explorer goes.
///
/// @param harness the SFTP window.
fn wait_for_drop_folder(harness: &mut Harness<'_, SftpWindow>) {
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
fn drag_rows_held(harness: &mut Harness<'_, SftpWindow>, from: Pos2, to: Pos2) {
    harness.drag_at(from);
    harness.run_steps(1);
    move_held(harness, from, to);
}

/// Moves the pointer with the button down from one point to another in ten steps.
///
/// @param harness the SFTP window.
/// @param from where the pointer is.
/// @param to where it ends.
fn move_held(harness: &mut Harness<'_, SftpWindow>, from: Pos2, to: Pos2) {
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
fn last_log(window: &SftpWindow) -> Option<String> {
    window.snapshot().log.last().map(|line| line.text.clone())
}

#[test]
fn rows_dropped_on_an_explorer_folder_are_downloaded_there() {
    let temp = EmptyFolder::new();
    let target = EmptyFolder::new();
    let explorer = explorer_that(dropped_in(&target.0));
    let mut harness = drag_out_window(&explorer, &temp.0);
    harness.state_mut().bottom_tab = 1;
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    wait_for_drop_folder(&mut harness);

    assert_eq!(explorer.borrow().drags, 1);
    let (dragged, existed) = explorer.borrow().dragged.clone().unwrap();
    assert!(dragged.starts_with(&temp.0), "{dragged:?}");
    assert!(existed, "the marker is there while it is dragged");
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
    assert_eq!(harness.state().bottom_tab(), 0);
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

        assert_eq!(explorer.borrow().drags, 1, "{outcome:?}");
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
    explorer.borrow_mut().outcome = Some(dropped_in(&first.0));
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    wait_for_drop_folder(&mut harness);
    explorer.borrow_mut().outcome = Some(dropped_in(&second.0));
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    drag_rows(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW, false);
    wait_for_drop_folder(&mut harness);
    assert_eq!(explorer.borrow().drags, 3);
    assert_eq!(queue_names(harness.state()).len(), 2);
    assert_eq!(
        last_log(harness.state()),
        Some(format!("Download composer.json to {}", second.0.display()))
    );
}

/// The local pane of the SFTP window, where remote rows are downloaded (screen 2.9).
const LOCAL_PANE: Pos2 = Pos2::new(250.0, 360.0);

#[test]
fn coming_back_hands_the_drag_back_and_a_release_over_the_local_pane_downloads() {
    let temp = EmptyFolder::new();
    let explorer = explorer_that(DragOutcome::Back);
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows_held(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW);
    assert_eq!(explorer.borrow().drags, 1);
    // Still outside right after: no new drag out until the pointer was back in the window.
    assert!(harness.state().drag_active());
    assert_eq!(explorer.borrow().drags, 1);

    // Back over the local pane its drop target is live again: the release there downloads.
    move_held(&mut harness, OUTSIDE_WINDOW, LOCAL_PANE);
    assert!(harness.state().drag_active());
    harness.drop_at(LOCAL_PANE);
    harness.run_steps(STEPS);
    assert_eq!(explorer.borrow().drags, 1);
    assert_eq!(queue_names(harness.state()), ["composer.json"]);
    assert!(!harness.state().drag_active());
    assert!(names_in(&temp.0).is_empty());
}

#[test]
fn out_back_in_and_out_again_then_a_drop_on_explorer_downloads_there() {
    let temp = EmptyFolder::new();
    let target = EmptyFolder::new();
    let explorer = explorer_that(dropped_in(&target.0));
    explorer.borrow_mut().next.push_back(DragOutcome::Back);
    let mut harness = drag_out_window(&explorer, &temp.0);
    drag_rows_held(&mut harness, REMOTE_FILE_ROW, OUTSIDE_WINDOW);
    move_held(&mut harness, OUTSIDE_WINDOW, LOCAL_PANE);
    assert_eq!(explorer.borrow().drags, 1);
    move_held(&mut harness, LOCAL_PANE, OUTSIDE_WINDOW);
    assert_eq!(explorer.borrow().drags, 2);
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
        assert_eq!(explorer.borrow().drags, 1, "{outcome:?}");
        assert!(!harness.state().drag_active(), "{outcome:?}");

        // The same row, dragged again: first inside the window, then out.
        drag_rows_held(&mut harness, REMOTE_FILE_ROW, LOCAL_PANE);
        assert!(harness.state().drag_active(), "{outcome:?}");
        move_held(&mut harness, LOCAL_PANE, OUTSIDE_WINDOW);
        assert_eq!(explorer.borrow().drags, 2, "{outcome:?}");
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
    assert_eq!(explorer.borrow().drags, 0);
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
    assert_eq!(explorer.borrow().drags, 0);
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

// ---------------------------------------------------------------- files from Explorer

/// A file dropped from Explorer, as winit hands it over: only its path is used.
#[derive(Debug)]
struct ExplorerFile(PathBuf);

impl DroppedFile for ExplorerFile {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        Err("PenSSH never reads a dropped file through egui.".to_owned())
    }
}

/// A temporary folder with two files and one folder to drag in from Explorer; removed on drop.
struct ExplorerFolder(PathBuf);

impl ExplorerFolder {
    /// Makes the folder with a.txt, b.txt and Holiday\.
    ///
    /// @return the folder.
    fn new() -> ExplorerFolder {
        let path = std::env::temp_dir().join(format!(
            "penssh-test-explorer-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(path.join("Holiday")).unwrap();
        std::fs::write(path.join("a.txt"), b"a").unwrap();
        std::fs::write(path.join("b.txt"), b"b").unwrap();
        ExplorerFolder(path)
    }

    /// The paths of some entries.
    ///
    /// @param names the entry names.
    /// @return their paths.
    fn paths(&self, names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|name| self.0.join(name)).collect()
    }
}

impl Drop for ExplorerFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where the test window's client area starts on the screen, in physical pixels.
const WINDOW_AT_PX: (i32, i32) = (200, 100);

/// Tells the harness where its window is on the screen, at a scale, as egui-winit does.
///
/// @param harness the SFTP window.
/// @param percent the window's scale in percent (150 for 1.5 pixels per point).
fn place_window(harness: &mut Harness<'_, SftpWindow>, percent: i32) {
    let pixels_per_point = percent as f32 / 100.0;
    let min = Pos2::new(WINDOW_AT_PX.0 as f32, WINDOW_AT_PX.1 as f32) / pixels_per_point;
    if let Some(viewport) = harness.input_mut().viewports.get_mut(&ViewportId::ROOT) {
        viewport.inner_rect = Some(Rect::from_min_size(min, Vec2::new(1100.0, 640.0)));
    }
}

/// Puts the screen pointer over a point of the window, as `GetCursorPos` would read it.
///
/// @param harness the SFTP window.
/// @param point the point in window points.
/// @param percent the window's scale in percent.
fn point_at(harness: &mut Harness<'_, SftpWindow>, point: (i32, i32), percent: i32) {
    let x = WINDOW_AT_PX.0 + point.0 * percent / 100;
    let y = WINDOW_AT_PX.1 + point.1 * percent / 100;
    harness.state_mut().set_screen_pointer(Some((x, y)));
}

/// Makes files from Explorer hover the window.
///
/// @param harness the SFTP window.
/// @param paths the files and folders, or none when they leave the window.
fn hover_files(harness: &mut Harness<'_, SftpWindow>, paths: &[PathBuf]) {
    harness.input_mut().hovered_files = paths
        .iter()
        .map(|path| HoveredFile {
            path: Some(path.clone()),
            ..HoveredFile::default()
        })
        .collect();
    harness.run_steps(STEPS);
}

/// Drops files from Explorer on the window; the hover ends as winit ends it.
///
/// @param harness the SFTP window.
/// @param paths the files and folders.
fn drop_files(harness: &mut Harness<'_, SftpWindow>, paths: &[PathBuf]) {
    harness.input_mut().hovered_files.clear();
    harness.input_mut().dropped_files = paths
        .iter()
        .map(|path| {
            let file: DroppedFileHandle = Arc::new(ExplorerFile(path.clone()));
            file
        })
        .collect();
    harness.run_steps(STEPS);
}

/// A point over the remote pane and one over the local pane (screen 2.1).
const OVER_REMOTE: (i32, i32) = (800, 324);
const OVER_LOCAL: (i32, i32) = (300, 324);

#[test]
fn files_from_explorer_over_the_remote_pane_show_the_drop_target_with_their_count() {
    let folder = ExplorerFolder::new();
    let mut harness = sftp_window();
    place_window(&mut harness, 100);
    harness.run_steps(STEPS);
    point_at(&mut harness, OVER_REMOTE, 100);
    hover_files(&mut harness, &folder.paths(&["a.txt", "b.txt"]));
    assert_eq!(
        harness.state().explorer_hint(),
        Some("Drop to upload 2 files to /var/www/shop")
    );
    hover_files(&mut harness, &folder.paths(&["a.txt", "b.txt", "Holiday"]));
    assert_eq!(
        harness.state().explorer_hint(),
        Some("Drop to upload 3 items to /var/www/shop")
    );
    hover_files(&mut harness, &folder.paths(&["Holiday"]));
    assert_eq!(
        harness.state().explorer_hint(),
        Some("Drop to upload 1 folder to /var/www/shop")
    );

    // Moving over the local pane: no target there.
    point_at(&mut harness, OVER_LOCAL, 100);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().explorer_hint(), None);

    // Back over the remote pane, then leaving the window (or Escape in Explorer) ends the hover.
    point_at(&mut harness, OVER_REMOTE, 100);
    harness.run_steps(STEPS);
    assert!(harness.state().explorer_hint().is_some());
    hover_files(&mut harness, &[]);
    assert_eq!(harness.state().explorer_hint(), None);
    assert!(harness.state().snapshot().queue.is_empty());
}

#[test]
fn files_from_explorer_are_found_over_the_remote_pane_at_150_percent() {
    let folder = ExplorerFolder::new();
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_pixels_per_point(1.5)
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut SftpWindow| {
                window.show(ui);
            },
            SftpWindow::with_fixtures("web-01"),
        );
    place_window(&mut harness, 150);
    harness.run_steps(STEPS);
    point_at(&mut harness, OVER_REMOTE, 150);
    hover_files(&mut harness, &folder.paths(&["a.txt"]));
    assert_eq!(
        harness.state().explorer_hint(),
        Some("Drop to upload 1 file to /var/www/shop")
    );
    // The physical point of OVER_REMOTE at 100 % lies over the local pane at 150 %.
    point_at(&mut harness, OVER_REMOTE, 100);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().explorer_hint(), None);
}

#[test]
fn files_and_folders_dropped_on_the_remote_pane_are_uploaded_to_its_folder() {
    let folder = ExplorerFolder::new();
    let mut harness = sftp_window();
    place_window(&mut harness, 100);
    harness.run_steps(STEPS);
    harness.state_mut().bottom_tab = 1;
    point_at(&mut harness, OVER_REMOTE, 100);
    let paths = folder.paths(&["a.txt", "Holiday"]);
    hover_files(&mut harness, &paths);
    drop_files(&mut harness, &paths);
    assert_eq!(queue_names(harness.state()), ["a.txt", "Holiday"]);
    assert_eq!(harness.state().bottom_tab(), 0);
    assert_eq!(harness.state().explorer_hint(), None);
    assert!(harness.state().snapshot().error.is_none());
}

#[test]
fn files_dropped_on_the_local_pane_are_ignored() {
    let folder = ExplorerFolder::new();
    let mut harness = sftp_window();
    place_window(&mut harness, 100);
    harness.run_steps(STEPS);
    point_at(&mut harness, OVER_LOCAL, 100);
    let paths = folder.paths(&["a.txt", "b.txt"]);
    hover_files(&mut harness, &paths);
    assert_eq!(harness.state().explorer_hint(), None);
    drop_files(&mut harness, &paths);
    assert!(harness.state().snapshot().queue.is_empty());
    assert!(harness.state().snapshot().error.is_none());
}

#[test]
fn files_dropped_while_not_connected_show_the_error_banner() {
    let folder = ExplorerFolder::new();
    let mut harness = sftp_screen("2.5");
    place_window(&mut harness, 100);
    harness.run_steps(STEPS);
    let before = queue_ids(harness.state());
    point_at(&mut harness, OVER_REMOTE, 100);
    let paths = folder.paths(&["a.txt", "b.txt"]);
    hover_files(&mut harness, &paths);
    assert_eq!(
        harness.state().explorer_hint(),
        None,
        "no drop target while not connected"
    );
    drop_files(&mut harness, &paths);
    assert_eq!(queue_ids(harness.state()), before);
    let error = harness.state().snapshot().error.clone();
    assert_eq!(
        error.map(|banner| (banner.title, banner.reason)),
        Some((
            "Could not upload 2 files.".to_owned(),
            "Not connected.".to_owned()
        ))
    );
}

#[test]
fn retry_after_a_failed_first_connection() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.1d");
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Retry").is_some());
    harness.get_by_label("Retry").click();
    harness.run_steps(STEPS);
    assert!(harness.state().snapshot().connection.is_connected());
}

#[test]
fn remote_actions_are_off_while_disconnected() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.5");
    // A remote entry, still listed (dimmed) on screen 2.5.
    click_at(
        &mut harness,
        Pos2::new(700.0, 304.0),
        PointerButton::Secondary,
    );
    assert!(harness.state().menu_open());
    let rename = harness.get_by_label("Rename");
    assert!(rename.accesskit_node().is_disabled());
    // The transfer lines are off while disconnected.
    assert!(is_off(&harness, "Download to D:\\Photos\\2026"));
    assert!(is_off(&harness, "Download to…"));
    let copy = harness.get_by_label("Copy path");
    assert!(!copy.accesskit_node().is_disabled());
}

#[test]
fn the_operation_error_banner_closes() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.1e");
    harness.run_steps(STEPS);
    assert!(harness.state().snapshot().error.is_some());
    let logged = harness
        .state()
        .snapshot()
        .log
        .iter()
        .any(|line| line.text == "Could not delete logs. Permission denied.");
    assert!(logged, "the Log tab gets the same line");
    harness.get_by_label("Dismiss").click();
    harness.run_steps(STEPS);
    assert!(harness.state().snapshot().error.is_none());
}

#[test]
fn the_host_key_and_password_dialogs_answer_the_prompt() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.3");
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::HostKeyNew));
    harness.get_by_label("Trust and connect").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().prompt.is_none());

    let mut harness = sftp_window();
    harness.state_mut().show_screen(&ctx, "2.4");
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Password));
    harness.get_by_label("Connect").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().password_is_empty());
}

#[test]
fn ctrl_f_puts_the_keyboard_in_the_host_search() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    harness.run_steps(STEPS);
    harness.event(Event::Text("st".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().search, "st");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
}

#[test]
fn the_help_menu_opens_about() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.get_by_label("Help").click();
    harness.run_steps(STEPS);
    harness.get_by_label("About PenSSH").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::About));
    harness.get_by_label("Close").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
}

#[test]
fn the_about_links_open_the_notices_file_or_the_project_page() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.4");
    harness.run_steps(STEPS);
    // The fixture window only records what the links open.
    let folder = std::env::temp_dir().join(format!("penssh-test-about-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("THIRD-PARTY-NOTICES.html"), b"<html></html>").unwrap();
    harness.state_mut().about.exe_dir = Some(folder.clone());

    harness.get_by_label("Third-party licences").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().about.recorded,
        [OpenTarget::File(folder.join("THIRD-PARTY-NOTICES.html"))]
    );
    assert_eq!(harness.state().about.note, None);

    harness
        .get_by_label("github.com/trananhmanh89/penssh")
        .click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().about.recorded[1],
        OpenTarget::Url("https://github.com/trananhmanh89/penssh".to_owned())
    );
    assert_eq!(harness.state().about.recorded.len(), 2);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_missing_notices_file_shows_the_note_until_the_dialog_closes() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.4");
    let empty =
        std::env::temp_dir().join(format!("penssh-test-about-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    harness.state_mut().about.exe_dir = Some(empty.clone());
    harness.run_steps(STEPS);
    assert_eq!(harness.state().about.note, None);

    harness.get_by_label("Third-party licences").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().about.note.as_deref(),
        Some(about::MISSING_NOTE)
    );
    // The note is drawn, not only stored.
    harness.get_by_label(about::MISSING_NOTE);
    assert!(harness.state().about.recorded.is_empty());

    harness.get_by_label("Close").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
    assert_eq!(harness.state().about.note, None);
    harness.state_mut().open_dialog(MainDialog::About);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().about.note, None);
    std::fs::remove_dir_all(&empty).unwrap();
}

#[test]
fn every_design_screen_draws() {
    for screen in [
        "2.1", "2.1b", "2.1c", "2.1d", "2.1e", "2.1f", "2.1g", "2.1h", "2.2", "2.2b", "2.3",
        "2.3b", "2.4", "2.5", "2.5b", "2.6", "2.6b", "2.6c", "2.6d", "2.7", "2.8", "2.9", "2.10",
        "2.11", "2.12", "2.12b", "2.12c",
    ] {
        let mut harness = sftp_window();
        let ctx = harness.ctx.clone();
        assert!(
            harness.state_mut().show_screen(&ctx, screen),
            "screen {screen}"
        );
        harness.run_steps(STEPS);
    }
}

#[test]
fn every_main_screen_draws() {
    for screen in [
        "1.1", "1.1b", "1.1c", "1.1d", "1.1e", "1.1f", "1.1g", "1.1h", "1.2", "1.2b", "1.2c",
        "1.2d", "1.2e", "1.2f", "1.4", "1.4b", "1.5", "1.6", "1.6b", "1.7", "1.7b",
    ] {
        let mut harness = main_window();
        assert!(harness.state_mut().show_screen(screen), "screen {screen}");
        harness.run_steps(STEPS);
    }
}

#[test]
fn save_with_errors_keeps_the_new_profile_dialog_open() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2b");
    harness.run_steps(STEPS);
    let errors = harness.state().profile.errors.clone();
    assert_eq!(
        errors.host.as_deref(),
        Some("Enter a host name or address.")
    );
    assert_eq!(
        errors.port.as_deref(),
        Some("The port is a number from 1 to 65535.")
    );
    // No key was chosen: the Key box is marked, as on screen 1.2b.
    assert_eq!(
        errors.key_file.as_deref(),
        Some("Import the key file this server accepts.")
    );
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
    assert_eq!(harness.state().store.profiles().len(), 5);
    assert!(harness.query_by_label("Delete profile").is_none());

    // The fixture list has a web-02 already: names are unique.
    assert_eq!(harness.state().profile.errors.name, None);
    "web-02".clone_into(&mut harness.state_mut().profile.fields.name);
    "web-02.example.com".clone_into(&mut harness.state_mut().profile.fields.host);
    "22".clone_into(&mut harness.state_mut().profile.fields.port);
    "~/.ssh/servers_ed25519".clone_into(&mut harness.state_mut().profile.fields.key_file);
    harness.get_by_label("Save").click();
    run_until(&mut harness, |window| window.profile.errors.name.is_some());
    assert_eq!(
        harness.state().profile.errors.name.as_deref(),
        Some("Another profile is called web-02.")
    );
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
    "web-03".clone_into(&mut harness.state_mut().profile.fields.name);
    "web-02.example.com".clone_into(&mut harness.state_mut().profile.fields.host);
    "22".clone_into(&mut harness.state_mut().profile.fields.port);
    "~/.ssh/servers_ed25519".clone_into(&mut harness.state_mut().profile.fields.key_file);
    harness.get_by_label("Save").click();
    run_until(&mut harness, |window| window.dialog.is_none());
    assert_eq!(harness.state().dialog, None);
    let profiles = harness.state().store.profiles();
    assert_eq!(profiles.len(), 6);
    assert_eq!(profiles[5].name, "web-03");
    assert_eq!(profiles[5].key_file, "~/.ssh/servers_ed25519");
    assert_eq!(
        harness.state().selected.as_deref(),
        Some(profiles[5].id.as_str())
    );
}

#[test]
fn forget_deletes_the_saved_password() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2d");
    harness.run_steps(STEPS);
    assert!(harness.state().profile.password_saved);
    harness.get_by_label("Forget").click();
    harness.run_steps(STEPS);
    assert!(!harness.state().profile.password_saved);
    assert!(harness.query_by_label("Forget").is_none());
}

#[test]
fn delete_profile_asks_first() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2c");
    harness.run_steps(STEPS);
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
    harness.get_by_label("Delete profile").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::DeleteProfile));
    harness.get_by_label("Delete").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
    let names: Vec<&str> = harness
        .state()
        .store
        .profiles()
        .iter()
        .map(|profile| profile.name.as_str())
        .collect();
    assert_eq!(names, ["shop-staging", "db-backup", "storage", "web-02"]);
}

#[test]
fn import_and_terminal_buttons() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.get_all_by_label("Import").next().unwrap().click();
    harness.run_steps(STEPS);
    let imported = harness.state().store.profiles().last().unwrap().clone();
    assert_eq!(imported.name, "bastion");
    assert_eq!(imported.key_file, "~/.ssh/ops_rsa");

    harness.get_all_by_label("Terminal").next().unwrap().click();
    harness.run_steps(STEPS);
    // The agent runs, so the key is made ready first and nothing starts yet.
    assert!(harness.state().launched.is_empty());
    let id = terminal_request(&harness, "web-01");
    let public_file = PathBuf::from(r"C:\Users\dev\AppData\Local\penssh\public\q3Vt-R0h_N6l.pub");
    harness.state().agent.end_fixed_request(
        id,
        TerminalOutcome::Ready {
            identity_file: public_file.clone(),
        },
    );
    run_until(&mut harness, |window| !window.launched.is_empty());
    let launched = &harness.state().launched;
    assert_eq!(launched.len(), 1);
    assert_eq!(launched[0].program, "wt.exe");
    let args = &launched[0].args;
    assert_eq!(args[..4], ["new-tab", "--title", "web-01", "ssh"]);
    assert!(args.contains(&"IdentitiesOnly=yes".to_owned()));
    // ssh.exe gets the public file, so it signs with that key in the agent.
    assert!(args.contains(&public_file.display().to_string()));
    assert!(!args.iter().any(|arg| arg.ends_with("servers_ed25519")));
    // The fixture agent runs, so ssh is pointed at the terminals' own pipe, never at the pipe
    // for other programs (docs/spec.md, Milestone 11, "Two agent pipes").
    assert!(
        args.contains(&r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev-3f9a0c71d2e4b856".to_owned())
    );
    assert!(!args.contains(&r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev".to_owned()));
    assert_eq!(
        args.last().map(String::as_str),
        Some("deploy@web-01.example.com")
    );
}

/// The one terminal request sent to the fixture agent.
///
/// @param harness the main window.
/// @param profile the profile name it must be for.
/// @return the request id.
fn terminal_request(harness: &Harness<'static, MainWindow>, profile: &str) -> u64 {
    let requests: Vec<&TerminalRequest> = harness
        .state()
        .agent
        .sent()
        .iter()
        .filter_map(|command| match command {
            AgentCommand::UnlockForTerminal(request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(requests.len(), 1, "{:?}", harness.state().agent.sent());
    assert_eq!(requests[0].profile, profile);
    assert!(
        requests[0]
            .key_file
            .ends_with(Path::new(".ssh").join("servers_ed25519")),
        "{:?}",
        requests[0].key_file
    );
    requests[0].id
}

#[test]
fn the_terminal_passphrase_dialog_unlocks_and_opens_the_terminal() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.6");
    harness.run_steps(STEPS);
    harness.get_by_label("Unlock and open terminal").click();
    harness.run_steps(STEPS);
    match harness.state().agent.sent() {
        [
            AgentCommand::SubmitPassphrase {
                key,
                passphrase,
                remember,
            },
        ] => {
            assert_eq!(key, "~/.ssh/servers_ed25519");
            assert_eq!(passphrase.expose(), "fixture-text");
            assert!(!remember);
        }
        other => panic!("unexpected commands {other:?}"),
    }
    assert!(harness.state().passphrase_is_empty());

    // Cancel (and Escape) end the request in the agent, which then starts no terminal.
    let mut harness = main_window();
    harness.state_mut().show_screen("1.6b");
    harness.run_steps(STEPS);
    assert!(harness.state().agent.snapshot().prompt.unwrap().wrong);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().agent.sent(),
        [AgentCommand::CancelPrompt]
    ));
    assert!(harness.state().launched.is_empty());
}

#[test]
fn a_cancelled_or_failed_terminal_request_starts_nothing() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.get_all_by_label("Terminal").next().unwrap().click();
    harness.run_steps(STEPS);
    let id = terminal_request(&harness, "web-01");
    harness
        .state()
        .agent
        .end_fixed_request(id, TerminalOutcome::Cancelled);
    harness.run_steps(STEPS);
    assert!(harness.state().launched.is_empty());
    assert_eq!(harness.state().banner, None);

    harness.get_all_by_label("Terminal").next().unwrap().click();
    harness.run_steps(STEPS);
    let ids: Vec<u64> = harness
        .state()
        .agent
        .sent()
        .iter()
        .filter_map(|command| match command {
            AgentCommand::UnlockForTerminal(request) => Some(request.id),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    harness
        .state()
        .agent
        .end_fixed_request(ids[1], TerminalOutcome::Failed("File not found".to_owned()));
    harness.run_steps(STEPS);
    assert!(harness.state().launched.is_empty());
    let banner = harness.state().banner.clone().unwrap();
    assert_eq!(banner.title, "Could not open a terminal for web-01.");
    assert_eq!(
        banner.detail,
        "~/.ssh/servers_ed25519: File not found. Choose another key in Edit profile."
    );
}

#[test]
fn a_profile_without_a_key_file_opens_edit_profile() {
    let mut harness = main_window();
    let mut no_key = harness.state().store.profiles()[0].clone();
    no_key.key_file.clear();
    harness.state_mut().store.save_profile(no_key).unwrap();
    harness.run_steps(STEPS);
    harness.get_all_by_label("Terminal").next().unwrap().click();
    harness.run_steps(STEPS);
    assert!(harness.state().launched.is_empty());
    assert!(harness.state().agent.sent().is_empty());
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
    assert_eq!(harness.state().profile.editing.as_deref(), Some("web-01"));
    assert_eq!(
        harness.state().profile.errors.key_file.as_deref(),
        Some("Import the key file this server accepts.")
    );

    // SFTP on the same profile does the same.
    harness.state_mut().dialog = None;
    harness.run_steps(STEPS);
    harness.get_all_by_label("SFTP").next().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));

    // With the agent down too: no terminal with an empty `-i`.
    let mut harness = main_window();
    harness.state_mut().show_screen("1.7b");
    let mut no_key = harness.state().store.profiles()[0].clone();
    no_key.key_file.clear();
    harness.state_mut().store.save_profile(no_key).unwrap();
    harness.run_steps(STEPS);
    harness.get_all_by_label("Terminal").next().unwrap().click();
    harness.run_steps(STEPS);
    std::thread::sleep(Duration::from_millis(100));
    harness.run_steps(STEPS);
    assert!(harness.state().launched.is_empty());
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
}

#[test]
fn a_terminal_passphrase_dialog_restores_and_focuses_the_main_window() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.state().agent.edit_fixed(|snapshot| {
        snapshot.prompt = Some(fixtures::terminal_unlock_prompt(false));
    });
    harness.run_steps(1);
    let first = harness.output().viewport_output[&ViewportId::ROOT]
        .commands
        .clone();
    assert!(
        first.contains(&ViewportCommand::Minimized(false)),
        "{first:?}"
    );
    assert!(!first.contains(&ViewportCommand::Focus), "{first:?}");
    harness.run_steps(1);
    let second = harness.output().viewport_output[&ViewportId::ROOT]
        .commands
        .clone();
    assert!(second.contains(&ViewportCommand::Focus), "{second:?}");

    // A passphrase dialog that no terminal waits for leaves the window as it is.
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.state().agent.edit_fixed(|snapshot| {
        snapshot.prompt = Some(fixtures::unlock_prompt(false));
    });
    harness.run_steps(1);
    let commands = &harness.output().viewport_output[&ViewportId::ROOT].commands;
    assert!(
        !commands.contains(&ViewportCommand::Minimized(false)),
        "{commands:?}"
    );
}

#[test]
fn the_error_banner_closes() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.1c");
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(870.0, 113.0),
        PointerButton::Primary,
    );
    assert_eq!(harness.state().banner, None);
}

#[test]
fn terminals_skip_the_agent_when_it_does_not_run() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.7b");
    harness.run_steps(STEPS);
    harness.get_all_by_label("Terminal").next().unwrap().click();
    run_until(&mut harness, |window| !window.launched.is_empty());
    let args = &harness.state().launched[0].args;
    assert!(!args.iter().any(|arg| arg.starts_with("IdentityAgent=")));
}

/// An SFTP window on one of its design screens.
///
/// @param screen the screen number.
/// @return the harness, after a few frames.
fn sftp_screen(screen: &str) -> Harness<'static, SftpWindow> {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().show_screen(&ctx, screen));
    harness.run_steps(STEPS);
    harness
}

// ---------------------------------------------------------------- the Queue tab

#[test]
fn cancel_removes_the_row_it_belongs_to_and_logs_it() {
    let mut harness = sftp_screen("2.1b");
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 4, 5]);
    // The first Cancel belongs to the first running row (the second row).
    harness.get_all_by_label("Cancel").next().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [1, 3, 4, 5]);
    let logged = harness
        .state()
        .snapshot()
        .log
        .iter()
        .any(|line| line.text == "Cancelled IMG_20261124_181611.jpg");
    assert!(logged);
}

#[test]
fn retry_failed_puts_every_failed_row_back_to_waiting() {
    let mut harness = sftp_screen("2.1b");
    assert!(
        harness
            .state()
            .snapshot()
            .queue
            .iter()
            .any(|row| row.state == RowState::Failed)
    );
    harness.get_by_label("Retry failed").click();
    harness.run_steps(STEPS);
    let queue = &harness.state().snapshot().queue;
    assert!(queue.iter().all(|row| row.state != RowState::Failed));
    let retried = queue.iter().find(|row| row.id == 4).expect("row 4 stays");
    assert_eq!(retried.state, RowState::Waiting);
    assert_eq!(retried.status, "Waiting");
    assert!(retried.note.is_empty());
}

#[test]
fn the_row_retry_button_retries_only_its_row() {
    let mut harness = sftp_screen("2.1b");
    // Make a second row fail, so Retry on the first leaves it alone.
    harness.state_mut().change_snapshot(|snapshot| {
        let mut rows = (*snapshot.queue).clone();
        if let Some(row) = rows.iter_mut().find(|row| row.id == 5) {
            row.state = RowState::Failed;
            row.buttons = vec![RowButton::Retry];
            "Permission denied".clone_into(&mut row.note);
        }
        snapshot.queue = Arc::new(rows);
    });
    harness.run_steps(STEPS);
    harness.get_all_by_label("Retry").next().unwrap().click();
    harness.run_steps(STEPS);
    let queue = &harness.state().snapshot().queue;
    let first = queue.iter().find(|row| row.id == 4).expect("row 4 stays");
    let second = queue.iter().find(|row| row.id == 5).expect("row 5 stays");
    assert_eq!(first.state, RowState::Waiting);
    assert_eq!(second.state, RowState::Failed);
}

#[test]
fn clear_finished_removes_only_done_rows() {
    let mut harness = sftp_screen("2.1b");
    harness.get_by_label("Clear finished").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [2, 3, 4, 5]);
}

#[test]
fn clear_finished_and_retry_failed_are_off_without_rows_to_act_on() {
    let mut harness = sftp_screen("2.1b");
    harness.get_by_label("Clear finished").click();
    harness.get_by_label("Retry failed").click();
    harness.run_steps(STEPS);
    assert!(is_off(&harness, "Clear finished"));
    assert!(is_off(&harness, "Retry failed"));
}

#[test]
fn stop_ends_the_row_of_an_opened_file() {
    let mut harness = sftp_screen("2.1f");
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 4, 5]);
    harness.get_by_label("Stop").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [2, 3, 4, 5]);
}

#[test]
fn the_queue_tab_counts_the_rows_and_draws_only_the_visible_ones() {
    let mut harness = sftp_screen("2.1b");
    harness.state_mut().change_snapshot(|snapshot| {
        let (mut rows, summary) = fixtures::queue_2_1b(false);
        let template = rows[4].clone();
        for id in 6..=10_000_u64 {
            let mut row = template.clone();
            row.id = id;
            rows.push(row);
        }
        snapshot.queue = Arc::new(rows);
        snapshot.queue_summary = Some(summary);
    });
    harness.run_steps(STEPS);
    let cancels = harness.get_all_by_label("Cancel").count();
    assert!(
        (1..20).contains(&cancels),
        "{cancels} Cancel buttons are drawn for 10 000 rows"
    );
}

#[test]
fn paused_rows_are_counted_for_the_disconnected_banners() {
    let (rows, _) = fixtures::queue_2_1b(true);
    assert_eq!(queue_view::paused_count(&rows), 2);
    let (rows, _) = fixtures::queue_2_1b(false);
    assert_eq!(queue_view::paused_count(&rows), 0);
}

// ---------------------------------------------------------------- the file-exists dialog (2.2)

/// A file-exists question with a number of other clashes.
///
/// @param direction upload or download.
/// @param others the other clashes of the row.
/// @return the question.
fn question(direction: Direction, others: usize) -> FileExistsQuestion {
    let mut question = fixtures::file_exists_question(direction);
    question.others = others;
    question
}

/// The file-exists dialog on its own: the question, the chosen option with the "same for the
/// others" box, and the answer.
type FileExistsState = Asking<FileExistsQuestion, (ClashAnswer, bool), FileExistsAnswer>;

/// The file-exists dialog drawn on its own, as the window draws it.
///
/// @param question what it asks about.
/// @return the harness.
fn file_exists_harness(question: FileExistsQuestion) -> Harness<'static, FileExistsState> {
    let state = Asking {
        choice: (question.suggested, question.others > 0),
        info: question,
        answer: None,
    };
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut FileExistsState| {
                let id = crate::ui::pen::id("test-file-exists");
                let (choice, same) = &mut state.choice;
                let answer = transfer_dialogs::file_exists_dialog(
                    ui.ctx(),
                    id,
                    &state.info,
                    false,
                    choice,
                    same,
                );
                if answer.is_some() {
                    state.answer = answer;
                }
            },
            state,
        );
    harness.run_steps(STEPS);
    harness
}

#[test]
fn the_upload_dialog_starts_on_overwrite_if_newer_and_enter_continues() {
    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    assert_eq!(
        harness.state().choice,
        (ClashAnswer::OverwriteIfNewer, true)
    );
    assert_eq!(harness.state().answer, None);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::Continue));
    assert_eq!(
        harness.state().choice,
        (ClashAnswer::OverwriteIfNewer, true)
    );
}

#[test]
fn escape_and_cancel_upload_cancel_the_row_but_continue_does_not() {
    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::CancelRow));

    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness.get_by_label("Cancel upload").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::CancelRow));

    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::Continue));
}

#[test]
fn the_options_and_the_box_change_what_continue_gives() {
    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness.get_by_label("Skip").click();
    harness.run_steps(STEPS);
    harness
        .get_by_label("Do the same for the other 6 files that already exist")
        .click();
    harness.run_steps(STEPS);
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().choice, (ClashAnswer::Skip, false));
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::Continue));

    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness
        .get_by_label("Keep both (upload as IMG_20261124_181744 (1).jpg)")
        .click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().choice.0, ClashAnswer::KeepBoth);
}

#[test]
fn the_download_dialog_says_download() {
    let mut harness = file_exists_harness(question(Direction::Download, 2));
    assert!(harness.query_by_label("Cancel upload").is_none());
    assert!(
        harness
            .query_by_label("Keep both (download as IMG_20261124_181744 (1).jpg)")
            .is_some()
    );
    harness.get_by_label("Cancel download").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::CancelRow));

    let mut harness = file_exists_harness(question(Direction::Download, 2));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::Continue));
}

#[test]
fn the_box_is_hidden_without_other_clashes_and_singular_for_one() {
    let harness = file_exists_harness(question(Direction::Upload, 0));
    assert!(harness.query_by_label_contains("Do the same").is_none());

    let harness = file_exists_harness(question(Direction::Upload, 1));
    assert!(
        harness
            .query_by_label("Do the same for the other file that already exists")
            .is_some()
    );

    let harness = file_exists_harness(question(Direction::Upload, 6));
    assert!(
        harness
            .query_by_label("Do the same for the other 6 files that already exist")
            .is_some()
    );
}

#[test]
fn the_window_opens_the_dialog_for_the_open_question_with_its_defaults() {
    let harness = sftp_screen("2.2");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
    assert_eq!(
        harness.state().conflict_answer(),
        (ClashAnswer::OverwriteIfNewer, true)
    );
}

#[test]
fn continue_and_enter_answer_the_question_and_keep_the_row() {
    let mut harness = sftp_screen("2.2");
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().file_exists.is_none());
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 4, 5]);

    let mut harness = sftp_screen("2.2");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().file_exists.is_none());
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 4, 5]);
}

#[test]
fn escape_and_cancel_upload_cancel_the_row_in_the_queue() {
    let mut harness = sftp_screen("2.2");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    // The question belongs to row 4.
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 5]);

    let mut harness = sftp_screen("2.2");
    harness.get_by_label("Cancel upload").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 5]);
}

#[test]
fn a_download_question_shows_the_download_dialog_in_the_window() {
    let mut harness = sftp_screen("2.1b");
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Download));
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
    assert!(harness.query_by_label("Cancel download").is_some());
    harness.get_by_label("Cancel download").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 5]);
}

#[test]
fn an_answered_question_that_core_still_shows_does_not_open_the_dialog_again() {
    let mut harness = sftp_screen("2.2");
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    // Core has not caught up yet: the same question is still in the snapshot.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Upload));
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    // The next question has another serial and opens it.
    harness.state_mut().change_snapshot(|snapshot| {
        let mut next = fixtures::file_exists_question(Direction::Upload);
        next.serial = 2;
        snapshot.file_exists = Some(next);
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
}

// ---------------------------------------------------------------- 2.2b, 2.10 and 1.5

/// The state of a dialog drawn on its own: what it asks about, the option picked and the answer
/// it gave.
struct Asking<Info, Choice, Answer> {
    info: Info,
    choice: Choice,
    answer: Option<Answer>,
}

/// Fixture values of screen 2.2b.
///
/// @param deleted true when the file is gone from the server.
/// @return the info.
fn changed_info(deleted: bool) -> EditChangedInfo {
    EditChangedInfo {
        name: "config.php".to_owned(),
        folder: "/var/www/shop".to_owned(),
        server: (!deleted).then(|| FileFacts {
            size: "3.6 KB".to_owned(),
            modified: "2026-12-09 12:46".to_owned(),
        }),
        copy: FileFacts {
            size: "3.4 KB".to_owned(),
            modified: "2026-12-09 12:47".to_owned(),
        },
        renamed: "config (1).php".to_owned(),
    }
}

/// The "changed on the server" dialog on its own.
///
/// @param info what it asks about.
/// @return the harness.
fn edit_changed_harness(
    info: EditChangedInfo,
) -> Harness<'static, Asking<EditChangedInfo, EditChoice, EditChoice>> {
    let state = Asking {
        info,
        choice: EditChoice::default(),
        answer: None,
    };
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut Asking<EditChangedInfo, EditChoice, EditChoice>| {
                let id = crate::ui::pen::id("test-edit-changed");
                let answer = transfer_dialogs::edit_changed_dialog(
                    ui.ctx(),
                    id,
                    &state.info,
                    &mut state.choice,
                );
                if answer.is_some() {
                    state.answer = answer;
                }
            },
            state,
        );
    harness.run_steps(STEPS);
    harness
}

#[test]
fn the_changed_on_the_server_dialog_defaults_to_keep_both_on_enter() {
    let mut harness = edit_changed_harness(changed_info(false));
    assert_eq!(harness.state().answer, None);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(EditChoice::KeepBoth));
}

#[test]
fn escape_in_the_changed_on_the_server_dialog_is_dont_upload() {
    let mut harness = edit_changed_harness(changed_info(false));
    // Whatever was picked, Escape leaves the save out.
    harness.state_mut().choice = EditChoice::Overwrite;
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(EditChoice::DontUpload));
}

#[test]
fn continue_in_the_changed_on_the_server_dialog_gives_the_chosen_option() {
    // The file is gone from the server: the dialog still asks, and Overwrite creates it again.
    let mut harness = edit_changed_harness(changed_info(true));
    harness.state_mut().choice = EditChoice::Overwrite;
    harness.run_steps(STEPS);
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(EditChoice::Overwrite));
}

/// The close dialog on its own.
///
/// @param info the work left.
/// @return the harness.
fn close_busy_harness(
    info: CloseBusyInfo,
) -> Harness<'static, Asking<CloseBusyInfo, (), CloseAnswer>> {
    let state = Asking {
        info,
        choice: (),
        answer: None,
    };
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut Asking<CloseBusyInfo, (), CloseAnswer>| {
                let id = crate::ui::pen::id("test-close-busy");
                let answer = transfer_dialogs::close_busy_dialog(ui.ctx(), id, &state.info);
                if answer.is_some() {
                    state.answer = answer;
                }
            },
            state,
        );
    harness.run_steps(STEPS);
    harness
}

/// Fixture values of screen 2.10.
///
/// @return the info.
fn busy_info() -> CloseBusyInfo {
    CloseBusyInfo {
        title: "web-01".to_owned(),
        running: 2,
        waiting: 1,
        editing: vec!["config.php".to_owned()],
    }
}

#[test]
fn the_close_dialog_makes_cancel_the_default_for_enter_and_escape() {
    let mut harness = close_busy_harness(busy_info());
    assert_eq!(harness.state().answer, None);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(CloseAnswer::Cancel));

    let mut harness = close_busy_harness(busy_info());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(CloseAnswer::Cancel));
}

#[test]
fn the_close_dialog_buttons_give_their_answers() {
    let mut harness = close_busy_harness(busy_info());
    harness.get_by_label("Close window").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(CloseAnswer::Close));

    let mut harness = close_busy_harness(busy_info());
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(CloseAnswer::Cancel));
}

#[test]
fn the_close_dialog_draws_with_only_waiting_transfers_and_no_open_files() {
    let info = CloseBusyInfo {
        title: "storage".to_owned(),
        running: 0,
        waiting: 1,
        editing: Vec::new(),
    };
    let harness = close_busy_harness(info);
    assert!(harness.query_by_label("Close window").is_some());
}

/// The quit dialog on its own.
///
/// @return the harness.
fn quit_harness() -> Harness<'static, Asking<Vec<BusyWindow>, (), QuitAnswer>> {
    let windows = vec![
        BusyWindow {
            title: "web-01".to_owned(),
            transfers: 3,
            editing: 1,
        },
        BusyWindow {
            title: "storage".to_owned(),
            transfers: 1,
            editing: 0,
        },
    ];
    let state = Asking {
        info: windows,
        choice: (),
        answer: None,
    };
    let mut harness = Harness::builder()
        .with_size([900.0, 600.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut Asking<Vec<BusyWindow>, (), QuitAnswer>| {
                let id = crate::ui::pen::id("test-quit-busy");
                let answer = quit::quit_busy_dialog(ui.ctx(), id, &state.info);
                if answer.is_some() {
                    state.answer = answer;
                }
            },
            state,
        );
    harness.run_steps(STEPS);
    harness
}

#[test]
fn the_quit_dialog_makes_cancel_the_default_for_enter_and_escape() {
    let mut harness = quit_harness();
    assert_eq!(harness.state().answer, None);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(QuitAnswer::Cancel));

    let mut harness = quit_harness();
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(QuitAnswer::Cancel));
}

#[test]
fn the_quit_dialog_buttons_give_their_answers() {
    let mut harness = quit_harness();
    harness.get_by_label("Quit").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(QuitAnswer::Quit));

    let mut harness = quit_harness();
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(QuitAnswer::Cancel));
}

#[test]
fn the_main_window_shows_the_quit_dialog_and_closes_it() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.5");
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::QuitBusy));
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);

    harness.state_mut().show_screen("1.5");
    harness.run_steps(STEPS);
    harness.get_by_label("Quit").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
}

#[test]
fn the_sftp_window_closes_its_changed_and_close_dialogs_on_escape() {
    let mut harness = sftp_screen("2.2b");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::EditChanged));
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);

    let mut harness = sftp_screen("2.10");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::CloseBusy));
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
}

// ---------------------------------------------------------------- 2.10 and 1.5 wired

#[test]
fn closing_the_window_with_work_left_opens_the_dialog_instead_of_closing() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    // Nothing left: the window closes at once.
    assert!(harness.state_mut().allow_close(&ctx));
    assert_eq!(harness.state().dialog(), None);

    harness.state_mut().show_screen(&ctx, "2.1b");
    harness.run_steps(STEPS);
    assert!(!harness.state_mut().allow_close(&ctx));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::CloseBusy));
    assert!(!harness.state().close_confirmed());
}

#[test]
fn the_close_dialog_in_the_window_makes_cancel_the_default() {
    let mut harness = sftp_screen("2.10");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::CloseBusy));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(!harness.state().close_confirmed());

    let mut harness = sftp_screen("2.10");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(!harness.state().close_confirmed());

    let mut harness = sftp_screen("2.10");
    harness.get_all_by_label("Cancel").last().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(!harness.state().close_confirmed());
}

#[test]
fn close_window_lets_the_next_close_request_through() {
    let mut harness = sftp_screen("2.10");
    harness.get_by_label("Close window").click();
    harness.run_steps(STEPS);
    assert!(harness.state().close_confirmed());
    assert_eq!(harness.state().dialog(), None);
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().allow_close(&ctx));
}

#[test]
fn a_dialog_that_opens_during_a_drag_ends_the_drag_without_a_drop() {
    let mut harness = sftp_screen("2.1b");
    let before = queue_ids(harness.state());
    harness.drag_at(Pos2::new(150.0, row_y(4)));
    harness.run_steps(1);
    for step in 1..=10_u8 {
        harness.hover_at(Pos2::new(150.0 + f32::from(step) * 65.0, 323.0));
        harness.run_steps(1);
    }
    assert!(harness.state().drag_active());
    // A file-exists question arrives while the rows are still held over the remote pane.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Upload));
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
    assert!(!harness.state().drag_active());
    harness.drop_at(Pos2::new(800.0, row_y(4)));
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), before);
}

#[test]
fn the_window_reports_its_work_for_the_quit_dialog() {
    let mut harness = sftp_window();
    assert!(harness.state().busy_window().is_none());
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.1f");
    harness.run_steps(STEPS);
    let busy = harness.state().busy_window().expect("work is left");
    assert_eq!(busy.title, "web-01");
    // Two running, one checking; the opened file is not a transfer.
    assert_eq!(busy.transfers, 3);
    assert_eq!(busy.editing, 1);
}

/// The main window and the last action it asked the app for.
struct MainRun {
    window: MainWindow,
    action: Option<MainAction>,
}

/// The main window with the fixtures, keeping what it asks the app to do.
///
/// @return the harness.
fn main_run() -> Harness<'static, MainRun> {
    Harness::builder()
        .with_size([900.0, 600.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut MainRun| {
                if let Some(action) = state.window.show(ui) {
                    state.action = Some(action);
                }
            },
            MainRun {
                window: MainWindow::with_fixtures(),
                action: None,
            },
        )
}

/// What the app tells the Quit dialog about busy windows.
///
/// @return two windows with work left.
fn busy_windows() -> Vec<BusyWindow> {
    vec![
        BusyWindow {
            title: "web-01".to_owned(),
            transfers: 2,
            editing: 1,
        },
        BusyWindow {
            title: "storage".to_owned(),
            transfers: 1,
            editing: 0,
        },
    ]
}

#[test]
fn the_quit_dialog_asked_by_the_app_makes_cancel_the_default() {
    let mut harness = main_run();
    harness.state_mut().window.ask_quit(busy_windows());
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, Some(MainDialog::QuitBusy));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, None);
    assert_eq!(harness.state().action, None);

    harness.state_mut().window.ask_quit(busy_windows());
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, None);
    assert_eq!(harness.state().action, None);
}

#[test]
fn quit_in_the_dialog_quits_for_good_and_file_quit_only_asks() {
    let mut harness = main_run();
    harness.state_mut().window.ask_quit(busy_windows());
    harness.run_steps(STEPS);
    harness.get_by_label("Quit").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().action, Some(MainAction::QuitNow));

    // File > Quit asks the app, which decides whether to show the dialog.
    let mut harness = main_run();
    harness.run_steps(STEPS);
    click_at(&mut harness, Pos2::new(24.0, 14.0), PointerButton::Primary);
    harness.get_by_label("Quit").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().action, Some(MainAction::Quit));
}

// ---------------------------------------------------------------- opened files (2.1f, 2.2b)

#[test]
fn enter_on_a_remote_file_opens_it_for_editing_and_stop_ends_it() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    assert_eq!(
        selected(harness.state(), false),
        vec!["composer.json".to_owned()]
    );
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    let snapshot = harness.state().snapshot().clone();
    let row = snapshot.queue.last().unwrap();
    assert_eq!(row.name, "composer.json");
    assert_eq!(row.state, RowState::Editing);
    assert_eq!(row.buttons, vec![RowButton::Stop]);
    assert_eq!(
        harness.state().bottom_tab(),
        0,
        "the Queue tab shows the row"
    );
    assert!(
        snapshot
            .log
            .iter()
            .any(|line| line.text == "Opened /var/www/shop/composer.json for editing")
    );
    harness.get_by_label("Stop").click();
    harness.run_steps(STEPS);
    let snapshot = harness.state().snapshot();
    assert!(
        snapshot
            .queue
            .iter()
            .all(|row| row.state != RowState::Editing)
    );
    assert!(snapshot.busy.editing.is_empty());
}

#[test]
fn the_changed_on_the_server_question_of_core_opens_its_dialog_once() {
    let mut harness = sftp_screen("2.2b");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::EditChanged));
    // The Keep both line names core's free name.
    assert!(
        harness
            .query_by_label("Keep both (upload as config (1).php)")
            .is_some()
    );
    // Enter answers (Keep both); the fixture core then drops the question.
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().edit_changed.is_none());

    // A new question for the next save opens the dialog again; Stop on its row closes it.
    let mut next = fixtures::edit_changed_question();
    next.serial = 2;
    next.server = None;
    harness
        .state_mut()
        .change_snapshot(move |snapshot| snapshot.edit_changed = Some(next));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::EditChanged));
    harness
        .state_mut()
        .change_snapshot(|snapshot| snapshot.edit_changed = None);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
}

#[test]
fn the_changed_on_the_server_cards_show_core_facts() {
    let question = fixtures::edit_changed_question();
    let info = EditChangedInfo::from_question(&question, false);
    assert_eq!(info.name, "config.php");
    assert_eq!(info.folder, "/var/www/shop");
    let server = info.server.unwrap();
    assert_eq!(
        (server.size.as_str(), server.modified.as_str()),
        ("3.6 KB", "2026-12-09 12:46")
    );
    assert_eq!(
        (info.copy.size.as_str(), info.copy.modified.as_str()),
        ("3.4 KB", "2026-12-09 12:47")
    );
    assert_eq!(info.renamed, "config (1).php");
    let gone = penssh_core::transfer::edit::EditChangedQuestion {
        server: None,
        ..question
    };
    assert!(
        EditChangedInfo::from_question(&gone, false)
            .server
            .is_none()
    );
}

#[test]
fn the_changed_on_the_server_choices_map_to_core_answers() {
    use penssh_core::transfer::edit::EditAnswer;
    assert_eq!(EditChoice::Overwrite.answer(), EditAnswer::Overwrite);
    assert_eq!(EditChoice::KeepBoth.answer(), EditAnswer::KeepBoth);
    assert_eq!(EditChoice::DontUpload.answer(), EditAnswer::DontUpload);
    assert_eq!(EditChoice::default(), EditChoice::KeepBoth);
}

/// A main window whose `ssh.exe` is missing, with a fake install.
///
/// @param result what the fake elevated dism.exe does.
/// @param installs whether a finished install leaves `ssh.exe` behind.
/// @param runs counts how often the install was launched.
/// @param release when set, the fake install waits until it turns true.
/// @return the harness.
fn ssh_window(
    result: LaunchResult,
    installs: bool,
    runs: Arc<AtomicUsize>,
    release: Option<Arc<AtomicBool>>,
) -> Harness<'static, MainWindow> {
    let present = Arc::new(AtomicBool::new(false));
    let for_find = Arc::clone(&present);
    let tools = OpenSshTools::new(
        Arc::new(move || {
            for_find.load(Ordering::SeqCst).then(|| SshFound {
                path: PathBuf::from("ssh.exe"),
                on_path: true,
            })
        }),
        Arc::new(move |_owner| {
            runs.fetch_add(1, Ordering::SeqCst);
            if let Some(release) = &release {
                while !release.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            if installs {
                present.store(true, Ordering::SeqCst);
            }
            result.clone()
        }),
    );
    Harness::builder()
        .with_size([900.0, 600.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut MainWindow| {
                window.show(ui);
            },
            MainWindow::with_fixtures_and_ssh(tools),
        )
}

/// Runs frames until a check on the window holds, or five seconds pass.
///
/// @param harness the window.
/// @param done the check.
fn run_until(harness: &mut Harness<'_, MainWindow>, done: impl Fn(&MainWindow) -> bool) {
    let started = Instant::now();
    while !done(harness.state()) && started.elapsed() < Duration::from_secs(5) {
        harness.run_steps(1);
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.run_steps(STEPS);
}

#[test]
fn the_start_check_shows_the_ssh_missing_banner_with_its_button() {
    let mut harness = ssh_window(LaunchResult::Exited(0), false, Arc::default(), None);
    harness.run_steps(STEPS);
    assert!(harness.state().ssh_banner().is_none());
    harness.state_mut().start_ssh_check();
    run_until(&mut harness, |window| window.ssh_banner().is_some());
    let (banner, button) = harness.state().ssh_banner().expect("the banner shows");
    assert_eq!(banner.title, "ssh.exe was not found.");
    assert_eq!(button.label, "Install OpenSSH Client");
    assert!(harness.query_by_label("Install OpenSSH Client").is_some());
}

#[test]
fn a_terminal_without_ssh_opens_nothing_and_shows_the_banner() {
    let mut harness = ssh_window(LaunchResult::Exited(0), false, Arc::default(), None);
    harness.run_steps(STEPS);
    harness.get_all_by_label("Terminal").next().unwrap().click();
    harness.run_steps(STEPS);
    // The key is ready; then the terminal finds no ssh.exe.
    let id = terminal_request(&harness, "web-01");
    harness.state().agent.end_fixed_request(
        id,
        TerminalOutcome::Ready {
            identity_file: PathBuf::from(r"C:\penssh\public\k.pub"),
        },
    );
    run_until(&mut harness, |window| window.ssh_banner().is_some());
    assert!(harness.state().launched.is_empty());
    let (banner, _) = harness.state().ssh_banner().expect("the banner shows");
    assert_eq!(banner.title, "ssh.exe was not found.");
}

#[test]
fn the_install_button_is_off_while_it_runs_and_a_working_install_ends_in_a_note() {
    let runs = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let mut harness = ssh_window(
        LaunchResult::Exited(0),
        true,
        Arc::clone(&runs),
        Some(Arc::clone(&release)),
    );
    harness.state_mut().start_ssh_check();
    run_until(&mut harness, |window| window.ssh_banner().is_some());
    harness.get_by_label("Install OpenSSH Client").click();
    harness.run_steps(STEPS);
    let (_, button) = harness.state().ssh_banner().expect("still shown");
    assert_eq!(button.label, "Installing…");
    assert!(button.busy);
    // A click on the switched-off button starts nothing more.
    harness.get_by_label("Installing…").click();
    harness.run_steps(STEPS);
    release.store(true, Ordering::SeqCst);
    run_until(&mut harness, |window| window.ssh_banner().is_none());
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(
        harness.state().ssh_note(),
        Some("OpenSSH Client is installed.")
    );
}

#[test]
fn a_declined_install_shows_the_failure_and_try_again_runs_it_again() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut harness = ssh_window(LaunchResult::Declined, false, Arc::clone(&runs), None);
    harness.state_mut().start_ssh_check();
    run_until(&mut harness, |window| window.ssh_banner().is_some());
    harness.get_by_label("Install OpenSSH Client").click();
    run_until(&mut harness, |window| {
        window
            .ssh_banner()
            .is_some_and(|(_, button)| button.label == "Try again")
    });
    let (banner, button) = harness.state().ssh_banner().expect("the failure shows");
    assert_eq!(banner.title, "OpenSSH Client could not be installed.");
    assert!(
        banner
            .detail
            .starts_with("Windows did not give permission.")
    );
    assert_eq!(button.label, "Try again");
    harness.get_by_label("Try again").click();
    run_until(&mut harness, |_| runs.load(Ordering::SeqCst) == 2);
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[test]
fn a_failed_install_names_windows_as_the_reason() {
    let mut harness = ssh_window(LaunchResult::Exited(1), false, Arc::default(), None);
    harness.state_mut().start_ssh_check();
    run_until(&mut harness, |window| window.ssh_banner().is_some());
    harness.get_by_label("Install OpenSSH Client").click();
    run_until(&mut harness, |window| {
        window
            .ssh_banner()
            .is_some_and(|(_, button)| button.label == "Try again")
    });
    let (banner, _) = harness.state().ssh_banner().expect("the failure shows");
    assert!(
        banner
            .detail
            .starts_with("Windows could not add the feature (it may need Windows Update")
    );
}

// ------------------------------------------------------------------ milestone 10: main window

/// A folder under the temp folder with key files and settings, removed when dropped.
struct KeyFolder(PathBuf);

impl KeyFolder {
    /// Makes an empty folder.
    ///
    /// @param name what the folder is for.
    /// @return the folder.
    fn new(name: &str) -> KeyFolder {
        let path = std::env::temp_dir().join(format!(
            "penssh-test-main-{name}-{}-{}",
            std::process::id(),
            penssh_core::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&path).unwrap();
        KeyFolder(path)
    }

    /// Writes a file in the folder.
    ///
    /// @param name the file name.
    /// @param text the content.
    /// @return the file's path.
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for KeyFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The unencrypted ED25519 key of the core tests.
const PLAIN_KEY: &str = include_str!("../../core/src/agent/test_keys/ed25519_plain");

/// A line as `ssh-keygen` writes it into a `.pub` file.
const PUBLIC_KEY_LINE: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIIjSdPufz0NGMqZ0YBjmvrAVhI5BtPWJUGkqzbiygmMp test";

/// Opens the File menu and clicks a line.
///
/// @param harness the main window.
/// @param line the text of the line.
fn choose_in_file_menu(harness: &mut Harness<'_, MainWindow>, line: &str) {
    harness.get_by_label("File").click();
    harness.run_steps(STEPS);
    harness.get_by_label(line).click();
    harness.run_steps(STEPS);
}

#[test]
fn the_main_window_has_no_sidebar_and_only_the_file_and_help_menus() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    // No page list and no View menu.
    for gone in ["Keys", "View", "Hosts", "Unlock key…"] {
        assert!(harness.query_by_label(gone).is_none(), "{gone}");
    }
    assert!(harness.query_by_label("File").is_some());
    assert!(harness.query_by_label("Help").is_some());
    // The toolbar starts at the left edge of the window and the cards run to the right edge.
    let new_profile = harness.get_by_label("New profile").rect();
    assert!(new_profile.min.x < 30.0, "{new_profile:?}");
    let last_button = harness.get_all_by_label("Import").last().unwrap().rect();
    assert!(last_button.max.x > 860.0, "{last_button:?}");
    // The gear is the rightmost toolbar control.
    let gear = harness.get_by_label("Settings").rect();
    assert!((gear.width() - 32.0).abs() < 0.5, "{gear:?}");
    assert!(gear.min.x > 840.0, "{gear:?}");
    harness.get_by_label("File").click();
    harness.run_steps(STEPS);
    // "New profile" is both the toolbar button and a line of the menu.
    for line in ["New profile", "Open SSH config…", "Settings…", "Quit"] {
        assert!(harness.query_all_by_label(line).count() >= 1, "{line}");
    }
    assert_eq!(harness.query_all_by_label("New profile").count(), 2);
}

#[test]
fn the_gear_and_file_settings_open_the_settings_dialog() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.get_by_label("Settings").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::Settings));
    // The dialog shows the values in use: 1 hour and the fixture terminal.
    assert!(harness.query_by_label("1 hour").is_some());
    assert!(harness.query_by_label("Windows Terminal").is_some());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);

    choose_in_file_menu(&mut harness, "Settings…");
    assert_eq!(harness.state().dialog, Some(MainDialog::Settings));
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
    // Cancel changes nothing.
    assert!(harness.state().agent.sent().is_empty());
}

#[test]
fn save_in_settings_applies_the_lock_time_and_the_terminal_at_once() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.7");
    harness.run_steps(STEPS);
    harness.get_by_label("1 hour").click();
    harness.run_steps(STEPS);
    harness.get_by_label("4 hours").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Windows Terminal").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Windows PowerShell").click();
    harness.run_steps(STEPS);
    // Nothing is applied before Save.
    assert!(harness.state().agent.sent().is_empty());
    assert_eq!(
        harness.state().default_terminal(),
        penssh_core::terminal::TerminalKind::WindowsTerminal
    );
    harness.get_by_label("Save").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
    assert!(matches!(
        harness.state().agent.sent(),
        [AgentCommand::SetLockAfter(
            penssh_core::agent::LockAfter::Hours4
        )]
    ));
    assert_eq!(
        harness.state().default_terminal(),
        penssh_core::terminal::TerminalKind::Powershell
    );
    // A new profile starts with the new default terminal.
    harness.get_by_label("New profile").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().profile.fields.terminal,
        Some(penssh_core::terminal::TerminalKind::Powershell)
    );
}

#[test]
fn settings_are_written_to_settings_toml_off_the_ui_thread() {
    let folder = KeyFolder::new("settings");
    let path = folder.0.join("settings.toml");
    std::fs::write(&path, "[transfers]\nparallel = 6\n").unwrap();
    let mut harness = main_window();
    harness.state_mut().save_settings_at(path.clone());
    harness.state_mut().show_screen("1.7");
    harness.run_steps(STEPS);
    harness.get_by_label("1 hour").click();
    harness.run_steps(STEPS);
    harness.get_by_label("15 minutes").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Windows Terminal").click();
    harness.run_steps(STEPS);
    harness.get_by_label("PowerShell 7 (pwsh)").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Save").click();
    run_until(&mut harness, |window| window.dialog.is_none());
    assert_eq!(harness.state().dialog, None);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("lock_after = \"15m\""), "{text}");
    assert!(text.contains("default = \"pwsh\""), "{text}");
    // The other values stay.
    assert!(text.contains("parallel = 6"), "{text}");
}

#[test]
fn a_terminal_that_was_only_found_on_path_is_not_saved_unless_changed() {
    let folder = KeyFolder::new("settings-found");
    let path = folder.0.join("settings.toml");
    let mut harness = main_window();
    harness.state_mut().save_settings_at(path.clone());
    harness.state_mut().show_screen("1.7");
    harness.run_steps(STEPS);
    harness.get_by_label("1 hour").click();
    harness.run_steps(STEPS);
    harness.get_by_label("4 hours").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Save").click();
    run_until(&mut harness, |window| window.dialog.is_none());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("lock_after = \"4h\""), "{text}");
    assert!(!text.contains("[terminal]"), "{text}");
}

#[test]
fn a_settings_write_error_shows_in_the_dialog_and_keeps_it_open() {
    let folder = KeyFolder::new("settings-error");
    // A folder where the file should be: it cannot be read, so PenSSH refuses to write it.
    let path = folder.0.join("settings.toml");
    std::fs::create_dir(&path).unwrap();
    let mut harness = main_window();
    harness.state_mut().save_settings_at(path);
    harness.state_mut().show_screen("1.7");
    harness.run_steps(STEPS);
    harness.get_by_label("Save").click();
    run_until(&mut harness, |window| {
        window.settings_values().error.is_some()
    });
    assert_eq!(harness.state().dialog, Some(MainDialog::Settings));
    let error = harness.state().settings_values().error.clone().unwrap();
    assert!(error.contains("settings.toml"), "{error}");
    assert!(!harness.state().settings_values().saving);
    // Cancel closes it.
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
}

#[test]
fn the_status_bar_shows_the_unlocked_keys_the_agent_state_and_lock_all() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    // Two fixture keys are unlocked; the first locks in 12 minutes.
    assert_eq!(
        harness.state().status_bar_state(),
        StatusBar::Unlocked {
            count: 2,
            first_locks_in: Some(12)
        }
    );
    harness.get_by_label("Lock all").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().agent.sent(),
        [AgentCommand::LockAll]
    ));

    // No key unlocked and the agent runs: no bar, and no button.
    harness.state().agent.edit_fixed(|snapshot| {
        for key in &mut snapshot.keys {
            key.state = penssh_core::agent::KeyState::Locked;
        }
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().status_bar_state(), StatusBar::Hidden);
    assert!(harness.query_by_label("Lock all").is_none());

    // One key that never locks (Until PenSSH closes): "1 key", no minutes.
    harness.state().agent.edit_fixed(|snapshot| {
        snapshot.keys[0].state = penssh_core::agent::KeyState::Unlocked { locks_at: None };
    });
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().status_bar_state(),
        StatusBar::Unlocked {
            count: 1,
            first_locks_in: None
        }
    );
    assert!(harness.query_by_label("Lock all").is_some());

    // The agent does not run: the reason shows, there is no Lock all.
    let mut down = main_window();
    down.state_mut().show_screen("1.7b");
    down.run_steps(STEPS);
    assert_eq!(
        down.state().status_bar_state(),
        StatusBar::AgentDown {
            reason: "Another PenSSH already uses the agent pipe.".to_owned()
        }
    );
    assert!(down.query_by_label("Lock all").is_none());

    // Starting, without keys: no bar either.
    let mut starting = main_window();
    starting.state().agent.edit_fixed(|snapshot| {
        snapshot.status = penssh_core::agent::AgentStatus::Starting;
        snapshot.keys.clear();
    });
    starting.run_steps(STEPS);
    assert_eq!(starting.state().status_bar_state(), StatusBar::Hidden);
}

#[test]
fn login_with_has_two_segments_and_keeps_the_key_when_switching_back() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2");
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Key").is_some());
    assert!(harness.query_by_label("Password").is_some());
    assert!(harness.query_by_label("Agent").is_none());
    harness.get_by_label("Password").click();
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Change…").is_none());
    harness.get_by_label("Key").click();
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Change…").is_some());
    assert_eq!(
        harness.state().profile.fields.key_file,
        "~/.ssh/servers_ed25519"
    );
}

#[test]
fn the_key_box_shows_import_key_without_a_key_and_change_with_one() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2e");
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Change…").is_none());
    harness.get_by_label("Import key…").click();
    harness.run_steps(STEPS);
    // The fixture window opens no picker; it only counts the click.
    assert_eq!(harness.state().key_picks(), 1);

    let mut harness = main_window();
    harness.state_mut().show_screen("1.2");
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Import key…").is_none());
    // Its type, state and warning were read for the fixture key.
    let details = harness.state().key_details().unwrap().clone();
    assert_eq!(details.name, "servers_ed25519");
    assert_eq!(details.type_label.as_deref(), Some("ED25519"));
    assert_eq!(
        details.warnings,
        ["Other Windows accounts can read this file"]
    );
    assert!(harness.state().dialog_key_unlocked());
    harness.get_by_label("Change…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().key_picks(), 1);
}

#[test]
fn a_chosen_key_file_is_checked_off_the_ui_thread_and_shown() {
    let folder = KeyFolder::new("import");
    let key = folder.file("work_ed25519", PLAIN_KEY);
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2e");
    harness.run_steps(STEPS);
    harness.state().choose_key_file(&key);
    // A file under the user folder is kept in the ~/… form.
    let home = penssh_core::paths::home_dir();
    let stored = penssh_core::paths::contract_tilde(&key, home.as_deref());
    run_until(&mut harness, |window| {
        window.profile.fields.key_file == stored
    });
    assert_eq!(harness.state().profile.fields.key_file, stored);
    let details = harness.state().key_details().unwrap().clone();
    assert_eq!(details.name, "work_ed25519");
    assert_eq!(details.type_label.as_deref(), Some("ED25519"));
    assert!(!details.encrypted);
    assert!(
        details
            .warnings
            .contains(&"No passphrase: anyone who copies this file can log in".to_owned()),
        "{:?}",
        details.warnings
    );
    assert_eq!(harness.state().key_message(), None);
    // The box shows the key now: Change…, no Import key….
    assert!(harness.query_by_label("Change…").is_some());
    assert!(harness.query_by_label("Import key…").is_none());
    assert_eq!(harness.state().profile.errors.key_file, None);
}

#[test]
fn a_refused_key_file_keeps_the_old_key_and_shows_its_message() {
    let folder = KeyFolder::new("refused");
    let public = folder.file("id_ed25519.pub", PUBLIC_KEY_LINE);
    let text = folder.file("notes.txt", "not a key at all\n");
    let missing = folder.0.join("gone_ed25519");
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2");
    harness.run_steps(STEPS);

    harness.state().choose_key_file(&public);
    run_until(&mut harness, |window| window.key_message().is_some());
    assert_eq!(
        harness.state().key_message(),
        Some(
            "id_ed25519.pub is a public key. Choose the private key file next to it (the one \
             without .pub)."
        )
    );
    // The old value stays.
    assert_eq!(
        harness.state().profile.fields.key_file,
        "~/.ssh/servers_ed25519"
    );
    assert_eq!(
        harness.state().key_details().map(|info| info.name.as_str()),
        Some("servers_ed25519")
    );

    harness.state().choose_key_file(&text);
    run_until(&mut harness, |window| {
        window.key_message() == Some("notes.txt is not a private key file PenSSH can read.")
    });
    assert_eq!(
        harness.state().key_message(),
        Some("notes.txt is not a private key file PenSSH can read.")
    );

    harness.state().choose_key_file(&missing);
    run_until(&mut harness, |window| {
        window
            .key_message()
            .is_some_and(|message| message.starts_with("gone_ed25519 could not be read: "))
    });
    let message = harness.state().key_message().unwrap().to_owned();
    assert!(message.ends_with('.'), "{message}");
    assert_eq!(
        harness.state().profile.fields.key_file,
        "~/.ssh/servers_ed25519"
    );
}

#[test]
fn forget_deletes_the_saved_passphrase_of_the_key() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2f");
    harness.run_steps(STEPS);
    assert!(harness.state().key_details().unwrap().passphrase_saved);
    assert!(!harness.state().dialog_key_unlocked());
    harness.get_by_label("Forget").click();
    run_until(&mut harness, |window| {
        !window.forgotten_passphrases().is_empty()
    });
    // The call that deletes the saved passphrase was made for this key's fingerprint.
    assert_eq!(
        harness.state().forgotten_passphrases(),
        ["SHA256:7bK2mWcE9aQh…Lr41dQ"]
    );
    assert!(!harness.state().key_details().unwrap().passphrase_saved);
    assert!(harness.query_by_label("Forget").is_none());
    // The key itself stays chosen.
    assert_eq!(
        harness.state().profile.fields.key_file,
        r"D:\keys\storage.ppk"
    );
}

#[test]
fn a_terminal_on_a_locked_key_asks_in_the_passphrase_dialog_and_launches_nothing() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    // storage logs in with a locked .ppk key (the fourth profile).
    harness.get_all_by_label("Terminal").nth(3).unwrap().click();
    harness.run_steps(STEPS);
    let requests: Vec<String> = harness
        .state()
        .agent
        .sent()
        .iter()
        .filter_map(|command| match command {
            AgentCommand::UnlockForTerminal(request) => Some(request.profile.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(requests, ["storage"]);
    assert!(harness.state().launched.is_empty());
    // The agent asks; the dialog of screen 1.6 shows and nothing starts.
    harness.state().agent.edit_fixed(|snapshot| {
        snapshot.prompt = Some(fixtures::terminal_unlock_prompt(false));
    });
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Unlock and open terminal").is_some());
    assert!(harness.state().launched.is_empty());
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().agent.sent().last(),
        Some(AgentCommand::CancelPrompt)
    ));
    assert!(harness.state().launched.is_empty());
}

#[test]
fn open_ssh_config_asks_core_from_the_card_and_from_the_file_menu() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.get_by_label("Open ~/.ssh/config").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().config_opens().len(), 1);
    choose_in_file_menu(&mut harness, "Open SSH config…");
    assert_eq!(harness.state().config_opens().len(), 2);
    assert_eq!(
        harness.state().config_opens()[0],
        harness.state().config_opens()[1]
    );
    // The button stays while searching.
    "zzz".clone_into(&mut harness.state_mut().search);
    harness.run_steps(STEPS);
    assert!(
        !harness
            .get_by_label("Open ~/.ssh/config")
            .accesskit_node()
            .is_disabled()
    );
    // Nothing was created or opened for real.
    assert_eq!(harness.state().banner, None);
}

#[test]
fn open_ssh_config_is_off_with_its_tooltip_when_the_file_is_missing() {
    let mut harness = main_window();
    harness.state_mut().config.exists = false;
    harness.state_mut().config.hosts.clear();
    harness.run_steps(STEPS);
    let button = harness.get_by_label("Open ~/.ssh/config");
    assert!(button.accesskit_node().is_disabled());
    button.hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("There is no ~/.ssh/config file.")
            .is_some()
    );
    harness.get_by_label("Open ~/.ssh/config").click();
    harness.run_steps(STEPS);
    assert!(harness.state().config_opens().is_empty());

    // The menu line is off too and does nothing.
    harness.get_by_label("File").click();
    harness.run_steps(STEPS);
    assert!(
        harness
            .get_by_label("Open SSH config…")
            .accesskit_node()
            .is_disabled()
    );
    harness.get_by_label("Open SSH config…").click();
    harness.run_steps(STEPS);
    assert!(harness.state().config_opens().is_empty());
    assert_eq!(harness.state().dialog, None);
}

// ---------------------------------------------------------------- pause and resume (2.1g, 2.1h, 1.1h)

/// The state of a row of the Queue tab.
///
/// @param window the SFTP window.
/// @param id the row id.
/// @return the state.
fn row_state(window: &SftpWindow, id: u64) -> RowState {
    window
        .snapshot()
        .queue
        .iter()
        .find(|row| row.id == id)
        .map(|row| row.state)
        .expect("the row is in the queue")
}

#[test]
fn a_row_pause_button_pauses_only_its_row_and_resume_puts_it_back_to_waiting() {
    let mut harness = sftp_screen("2.1g");
    assert_eq!(row_state(harness.state(), 2), RowState::Running);
    assert_eq!(row_state(harness.state(), 3), RowState::Paused);
    // The first Pause belongs to the running row; Pause all has another label.
    harness.get_all_by_label("Pause").next().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(row_state(harness.state(), 2), RowState::Paused);
    assert_eq!(row_state(harness.state(), 3), RowState::Paused);

    // The last visible Resume belongs to the download (row 4); the others stay paused.
    harness.get_all_by_label("Resume").last().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(row_state(harness.state(), 4), RowState::Waiting);
    assert_eq!(row_state(harness.state(), 2), RowState::Paused);
    assert_eq!(row_state(harness.state(), 3), RowState::Paused);
}

#[test]
fn pause_all_pauses_every_row_that_can_be_paused_and_leaves_out_the_time_left() {
    let mut harness = sftp_screen("2.1b");
    assert!(
        harness
            .state()
            .snapshot()
            .queue_summary
            .as_ref()
            .is_some_and(|summary| summary.rate.contains("left"))
    );
    assert!(harness.query_by_label("Resume all").is_none());
    harness.get_by_label("Pause all").click();
    harness.run_steps(STEPS);
    let snapshot = harness.state().snapshot();
    assert!(snapshot.queue.iter().all(|row| {
        !matches!(
            row.state,
            RowState::Running | RowState::Waiting | RowState::Checking | RowState::Asking
        )
    }));
    let summary = snapshot.queue_summary.clone().expect("a summary");
    assert!(summary.counts.contains("paused"), "{}", summary.counts);
    assert!(!summary.rate.contains("left"), "{}", summary.rate);

    // Nothing can be paused now: Resume all takes the place of Pause all.
    assert!(harness.query_by_label("Pause all").is_none());
    harness.get_by_label("Resume all").click();
    harness.run_steps(STEPS);
    assert!(
        harness
            .state()
            .snapshot()
            .queue
            .iter()
            .all(|row| row.state != RowState::Paused)
    );
    assert!(harness.query_by_label("Resume all").is_none());
}

#[test]
fn a_row_paused_by_a_lost_connection_has_resume_off_with_its_tooltip() {
    let mut harness = sftp_screen("2.5");
    let paused = harness.get_all_by_label("Resume").count();
    assert!(paused > 0);
    for button in harness.get_all_by_label("Resume") {
        assert!(button.accesskit_node().is_disabled());
    }
    // Clicking a disabled Resume sends nothing.
    harness.get_all_by_label("Resume").next().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(harness.get_all_by_label("Resume").count(), paused);
    // Pause all stays while a waiting row can be paused. Once the connection took every row,
    // Resume all takes its place and is off for the same reason.
    assert!(harness.query_by_label("Pause all").is_some());
    harness.state_mut().change_snapshot(|snapshot| {
        let mut rows = (*snapshot.queue).clone();
        for row in rows.iter_mut().filter(|row| row.state == RowState::Waiting) {
            row.state = RowState::Paused;
            row.waiting_for_connection = true;
            row.buttons = penssh_core::transfer::queue::buttons_for(RowState::Paused);
        }
        snapshot.queue = Arc::new(rows);
    });
    harness.run_steps(STEPS);
    assert!(
        harness
            .get_by_label("Resume all")
            .accesskit_node()
            .is_disabled()
    );

    harness.get_all_by_label("Resume").next().unwrap().hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("Waiting for the connection")
            .is_some()
    );
}

#[test]
fn a_row_the_user_paused_can_be_resumed_while_connected() {
    let harness = sftp_screen("2.1g");
    for button in harness.get_all_by_label("Resume") {
        assert!(!button.accesskit_node().is_disabled());
    }
}

#[test]
fn restored_rows_show_the_banner_and_resume_all_closes_it() {
    let mut harness = sftp_screen("2.1h");
    assert_eq!(harness.state().snapshot().restored, 3);
    // The banner and the Queue header both have Resume all; Discard is only in the banner.
    assert_eq!(harness.get_all_by_label("Resume all").count(), 2);
    assert!(harness.query_by_label("Discard").is_some());
    harness
        .get_all_by_label("Resume all")
        .next()
        .unwrap()
        .click();
    harness.run_steps(STEPS);
    let snapshot = harness.state().snapshot();
    assert!(
        snapshot
            .queue
            .iter()
            .all(|row| row.state == RowState::Waiting)
    );
    assert_eq!(snapshot.restored, 0);
    assert!(harness.query_by_label("Discard").is_none());
}

#[test]
fn discard_asks_first_and_cancel_keeps_the_rows() {
    let mut harness = sftp_screen("2.1h");
    harness.get_by_label("Discard").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::DiscardRestored));
    // Enter is the default answer: Cancel.
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().snapshot().queue.len(), 3);
    assert!(harness.query_by_label("Discard").is_some());

    harness.get_by_label("Discard").click();
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().snapshot().queue.len(), 3);
}

#[test]
fn discard_in_the_question_removes_the_restored_rows_and_the_banner() {
    let mut harness = sftp_screen("2.1h");
    harness.get_by_label("Discard").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::DiscardRestored));
    // The banner button and the dialog button share the label; the dialog's is drawn last.
    assert_eq!(harness.get_all_by_label("Discard").count(), 2);
    harness.get_all_by_label("Discard").last().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().queue.is_empty());
    assert_eq!(harness.state().snapshot().restored, 0);
    assert!(harness.query_by_label("Discard").is_none());
}

#[test]
fn the_banner_closes_when_no_restored_row_is_left() {
    let mut harness = sftp_screen("2.1h");
    // Each row's own Resume takes it out of the count.
    for _ in 0..3 {
        harness.get_all_by_label("Resume").next().unwrap().click();
        harness.run_steps(STEPS);
    }
    assert_eq!(harness.state().snapshot().restored, 0);
    assert!(harness.query_by_label("Discard").is_none());
}

// ---------------------------------------------------------------- 1.1h

/// The hosts with unfinished transfers, as screen 1.1h names them.
///
/// @return the fixture hosts.
fn left_hosts() -> Vec<penssh_core::transfer::journal::LeftOver> {
    fixtures::left_over_hosts()
}

#[test]
fn the_hosts_page_names_hosts_with_unfinished_transfers_and_opens_one() {
    let mut harness = main_run();
    harness
        .state_mut()
        .window
        .show_unfinished_hosts(left_hosts());
    harness.run_steps(STEPS);
    harness.get_by_label("Open storage").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().action,
        Some(MainAction::OpenSftp(
            penssh_core::ssh::plan::HostRef::ConfigHost("storage".to_owned())
        ))
    );

    let mut harness = main_run();
    harness
        .state_mut()
        .window
        .show_unfinished_hosts(left_hosts());
    harness.run_steps(STEPS);
    harness.get_by_label("Open web-01").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().action,
        Some(MainAction::OpenSftp(
            penssh_core::ssh::plan::HostRef::Profile("web-01".to_owned())
        ))
    );
}

#[test]
fn the_x_hides_the_unfinished_note_and_it_has_at_most_three_buttons() {
    let mut harness = main_run();
    let hosts: Vec<_> = (1..=5)
        .map(|index| penssh_core::transfer::journal::LeftOver {
            host: format!("profile/h{index}"),
            title: format!("h{index}"),
            rows: index,
        })
        .collect();
    harness.state_mut().window.show_unfinished_hosts(hosts);
    harness.run_steps(STEPS);
    assert_eq!(harness.get_all_by_label_contains("Open h").count(), 3);
    harness.get_by_label("Close").click();
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Open h1").is_none());
    assert!(harness.query_by_label("Close").is_none());
}

#[test]
fn no_note_shows_without_unfinished_transfers() {
    let mut harness = main_run();
    harness.run_steps(STEPS);
    assert!(harness.query_by_label_contains("Open web-01").is_none());
}

#[test]
fn a_message_of_the_agent_shows_once_in_the_banner_and_can_be_dismissed() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().banner, None);
    harness.state().agent.edit_fixed(|snapshot| {
        snapshot.message = Some("Credential Manager refused the passphrase.".to_owned());
    });
    harness.run_steps(STEPS);
    let banner = harness.state().banner.clone().unwrap();
    assert_eq!(banner.detail, "Credential Manager refused the passphrase.");
    // Dismissed, the same message does not come back.
    harness.state_mut().banner = None;
    harness.run_steps(STEPS);
    assert_eq!(harness.state().banner, None);
    // A different message shows.
    harness.state().agent.edit_fixed(|snapshot| {
        snapshot.message = Some("The public key file could not be written.".to_owned());
    });
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().banner.clone().unwrap().detail,
        "The public key file could not be written."
    );
}

#[test]
fn cancel_in_settings_is_off_while_a_save_is_pending() {
    let folder = KeyFolder::new("settings-pending");
    let mut harness = main_window();
    harness
        .state_mut()
        .save_settings_at(folder.0.join("settings.toml"));
    harness.state_mut().show_screen("1.7");
    harness.run_steps(STEPS);
    assert!(!is_main_off(&harness, "Cancel"));
    harness.state_mut().mark_settings_saving();
    harness.run_steps(STEPS);
    assert!(is_main_off(&harness, "Cancel"));
    assert!(is_main_off(&harness, "Save"));
}

/// Tells whether a button of the main window is greyed out.
///
/// @param harness the main window.
/// @param label the button's text.
/// @return true when it is greyed out.
fn is_main_off(harness: &Harness<'_, MainWindow>, label: &str) -> bool {
    harness.get_by_label(label).accesskit_node().is_disabled()
}

#[test]
fn open_in_the_unfinished_note_for_a_profile_without_a_key_opens_edit_profile() {
    let mut harness = main_run();
    let hosts = vec![penssh_core::transfer::journal::LeftOver {
        host: "profile/web-02".to_owned(),
        title: "web-02".to_owned(),
        rows: 2,
    }];
    harness.state_mut().window.show_unfinished_hosts(hosts);
    harness.run_steps(STEPS);
    harness.get_by_label("Open web-02").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().action, None);
    assert_eq!(harness.state().window.dialog, Some(MainDialog::Profile));
    assert_eq!(
        harness.state().window.profile.errors.key_file.as_deref(),
        Some("Import the key file this server accepts.")
    );
}

#[test]
fn the_host_cards_scroll_below_the_banner_instead_of_running_under_the_status_bar() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.1c");
    harness.run_steps(STEPS);
    // The last host row stays reachable: scrolling brings it above the status bar.
    let row = harness.get_all_by_label("Import").last().unwrap().rect();
    let before = row.min.y;
    harness.event(Event::PointerMoved(Pos2::new(450.0, 300.0)));
    harness.run_steps(1);
    harness.event(Event::MouseWheel {
        unit: eframe::egui::MouseWheelUnit::Point,
        phase: eframe::egui::TouchPhase::Move,
        source: eframe::egui::MouseWheelSource::Wheel,
        delta: eframe::egui::Vec2::new(0.0, -200.0),
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(STEPS);
    let after = harness
        .get_all_by_label("Import")
        .last()
        .unwrap()
        .rect()
        .min
        .y;
    assert!(after < before, "{before} -> {after}");
}

#[test]
fn while_a_save_runs_the_dialog_cannot_be_closed_deleted_or_raced_by_an_import() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2f");
    harness.run_steps(STEPS);
    harness.state_mut().hold_profile_save();
    harness.run_steps(STEPS);
    // Save shows its busy state; Cancel, Save and Delete are off.
    assert!(is_main_off(&harness, "Saving…"));
    assert!(is_main_off(&harness, "Cancel"));
    assert!(is_main_off(&harness, "Delete profile"));
    harness.get_by_label("Cancel").click();
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
    // The store is not written by anything else meanwhile.
    let before = harness.state().store.profiles().len();
    harness.state_mut().import_host_now(0);
    harness.state_mut().delete_profile_now();
    assert_eq!(harness.state().store.profiles().len(), before);
    // After the answer the controls come back.
    harness.state_mut().release_profile_save();
    harness.run_steps(STEPS);
    assert!(!is_main_off(&harness, "Cancel"));
    assert!(!is_main_off(&harness, "Save"));
}

// ---------------------------------------------------------------- permissions (2.11, 2.12, 2.12b, 2.12c)

/// The head of the Permissions column on screen 2.1 (remote pane).
const PERMISSIONS_HEAD: Pos2 = Pos2::new(960.0, 158.0);
/// The head of the Owner column on screen 2.1 (remote pane).
const OWNER_HEAD: Pos2 = Pos2::new(1030.0, 158.0);
/// The Octal field of screen 2.12.
const OCTAL_FIELD: Pos2 = Pos2::new(410.0, 392.0);

/// The centre of a pane row on screen 2.1, in either pane; on the remote side row 0 is html
/// and row 6 is index.php. Rows are 22 points high with a 1-point line on top.
///
/// @param row the row index.
/// @return the y position.
const fn row_y(row: u16) -> f32 {
    186.0 + 23.0 * row as f32
}

/// The names of the remote rows in the order shown.
///
/// @param window the SFTP window.
/// @return the names.
fn remote_names(window: &SftpWindow) -> Vec<String> {
    window
        .pane_state(false)
        .rows
        .iter()
        .map(|row| row.name.clone())
        .collect()
}

/// The Permissions text of a remote row.
///
/// @param window the SFTP window.
/// @param name the row's name.
/// @return the text, or None when there is no such row.
fn remote_mode(window: &SftpWindow, name: &str) -> Option<String> {
    window
        .pane_state(false)
        .rows
        .iter()
        .find(|row| row.name == name)
        .map(|row| row.permissions.clone())
}

/// Replaces the text of the Octal field of the open Permissions dialog.
///
/// @param harness the window.
/// @param field where the field is on screen.
/// @param text what to type.
fn type_octal(harness: &mut Harness<'_, SftpWindow>, field: Pos2, text: &str) {
    click_at(harness, field, PointerButton::Primary);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(STEPS);
    harness.event(Event::Text(text.to_owned()));
    harness.run_steps(STEPS);
}

/// The tooltip of the index.php row's Permissions and Owner cells.
const RIGHTS_TOOLTIP: &str = "Owner deploy (1000) · group www-data (33) · 0644";

/// Tells whether a tooltip with this text is showing (a tooltip is a node and its label).
///
/// @param harness the window.
/// @param text the tooltip text.
/// @return true when it is.
fn has_tooltip(harness: &Harness<'_, SftpWindow>, text: &str) -> bool {
    harness.query_all_by_label(text).count() > 0
}

#[test]
fn only_the_remote_pane_has_permissions_and_owner_texts_and_both_columns_sort() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let remote = harness.state().pane_state(false);
    let index = remote.rows.iter().find(|row| row.name == "index.php");
    assert_eq!(index.map(|row| row.permissions.as_str()), Some("rw-r--r--"));
    assert_eq!(index.map(|row| row.owner.as_str()), Some("deploy"));
    // Every local row has neither.
    assert!(
        harness
            .state()
            .pane_state(true)
            .rows
            .iter()
            .all(|row| row.permissions.is_empty() && row.owner.is_empty())
    );

    // A click on the Permissions head sorts by the mode number: folders first, 750 before 755.
    click_at(&mut harness, PERMISSIONS_HEAD, PointerButton::Primary);
    assert_eq!(
        harness.state().pane_state(false).sort,
        penssh_core::entry::SortColumn::Permissions
    );
    assert_eq!(
        remote_names(harness.state())[..4],
        ["logs", "html", "uploads", "current"]
    );
    // The same head again flips the direction; the Owner head sorts by owner.
    click_at(&mut harness, OWNER_HEAD, PointerButton::Primary);
    click_at(&mut harness, OWNER_HEAD, PointerButton::Primary);
    let pane = harness.state().pane_state(false);
    assert_eq!(pane.sort, penssh_core::entry::SortColumn::Owner);
    assert!(pane.descending);
    // www-data is the greatest owner of the folders, root of the files.
    assert_eq!(pane.rows[0].name, "uploads");
    assert_eq!(pane.rows[4].name, "robots.txt");
}

#[test]
fn hovering_the_permissions_or_owner_cell_shows_owner_group_and_octal() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // The Name cell has no such tooltip.
    harness.hover_at(Pos2::new(650.0, row_y(6)));
    harness.run_steps(STEPS * 4);
    assert!(!has_tooltip(&harness, RIGHTS_TOOLTIP));
    harness.hover_at(Pos2::new(1030.0, row_y(6)));
    harness.run_steps(STEPS * 4);
    assert!(has_tooltip(&harness, RIGHTS_TOOLTIP));
    // The Permissions cell shows the same text.
    harness.hover_at(Pos2::new(600.0, row_y(6)));
    harness.run_steps(STEPS);
    harness.hover_at(Pos2::new(950.0, row_y(6)));
    harness.run_steps(STEPS * 4);
    assert!(has_tooltip(&harness, RIGHTS_TOOLTIP));
}

#[test]
fn permissions_is_a_line_of_the_remote_row_menu_only() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, LOCAL_SELECTED_ROW, PointerButton::Secondary);
    assert!(harness.state().menu_open());
    assert!(harness.query_by_label("Permissions…").is_none());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);

    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Permissions…"));
    harness.get_by_label("Permissions…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    let title = harness
        .state()
        .permissions_state()
        .map(|dialog| dialog.title().to_owned());
    assert_eq!(title.as_deref(), Some("Permissions of composer.json"));
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
}

#[test]
fn permissions_is_off_while_disconnected_and_while_a_change_runs() {
    let mut harness = sftp_screen("2.5");
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(is_off(&harness, "Permissions…"));
    harness.get_by_label("Permissions…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);

    let mut harness = sftp_screen("2.12c");
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(is_off(&harness, "Permissions…"));
    harness.get_by_label("Permissions…").hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("A permissions change is running.")
            .is_some()
    );
    harness.get_by_label("Permissions…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
}

#[test]
fn the_dialog_for_one_item_starts_on_its_bits_and_enter_with_nothing_to_change_sends_nothing() {
    let mut harness = sftp_screen("2.12");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    let Some(dialog) = harness.state().permissions_state() else {
        panic!("the dialog is open");
    };
    assert_eq!(dialog.title(), "Permissions of index.php");
    assert_eq!(dialog.octal(), "0644");
    assert_eq!(
        (dialog.owner(), dialog.group()),
        (Some("deploy"), Some("www-data"))
    );
    // No folder: no part below the line.
    assert!(harness.query_by_label_contains("Also change").is_none());
    assert!(!is_off(&harness, "Change"));

    let log_before = harness.state().snapshot().log.len();
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(harness.state().snapshot().log.len(), log_before);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );
}

#[test]
fn escape_and_cancel_close_the_permissions_dialog_without_changing_anything() {
    let mut harness = sftp_screen("2.12");
    harness.get_by_label("Owner Execute").click();
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );

    let mut harness = sftp_screen("2.12");
    harness.get_by_label("Owner Execute").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );
}

#[test]
fn the_boxes_and_the_octal_field_follow_each_other_and_change_sets_the_bits() {
    let mut harness = sftp_screen("2.12");
    harness.get_by_label("Owner Execute").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Set user ID").click();
    harness.run_steps(STEPS);
    let octal = harness
        .state()
        .permissions_state()
        .map(|dialog| dialog.octal().to_owned());
    assert_eq!(octal.as_deref(), Some("4744"));

    // Text that is not 3 or 4 digits from 0 to 7 turns Change off, and Enter does nothing.
    type_octal(&mut harness, OCTAL_FIELD, "9");
    assert!(is_off(&harness, "Change"));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    harness.get_by_label("Change").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );

    // 3 digits set every box.
    type_octal(&mut harness, OCTAL_FIELD, "640");
    assert!(!is_off(&harness, "Change"));
    let boxes = harness
        .state()
        .permissions_state()
        .map(PermissionsDialog::boxes);
    assert_eq!(
        boxes,
        Some(penssh_core::sftp::permissions::boxes_of_mode(0o640))
    );
    harness.get_by_label("Change").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r-----")
    );
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some("Changed the permissions of index.php to rw-r-----.")
    );
}

#[test]
fn the_dialog_for_several_items_shows_dashes_and_the_folder_part() {
    let mut harness = sftp_screen("2.12b");
    let Some(dialog) = harness.state().permissions_state() else {
        panic!("the dialog is open");
    };
    assert_eq!(dialog.title(), "Permissions of 3 items");
    assert_eq!(dialog.octal(), "");
    assert_eq!((dialog.owner(), dialog.group()), (None, None));
    // Group Write (the fifth box) differs between the items.
    assert_eq!(dialog.boxes()[4], BitBox::Dash);
    assert!(dialog.has_folders());
    assert!(
        harness
            .query_by_label("Also change everything inside the 2 folders")
            .is_some()
    );
    assert!(harness.query_by_label("Only files").is_some());

    // The dash goes ticked, empty, dash again.
    for expected in [BitBox::Ticked, BitBox::Empty, BitBox::Dash] {
        harness.get_by_label("Group Write").click();
        harness.run_steps(STEPS);
        let state = harness
            .state()
            .permissions_state()
            .map(|dialog| dialog.boxes()[4]);
        assert_eq!(state, Some(expected));
    }
    // A full octal removes every dash for good.
    type_octal(&mut harness, Pos2::new(400.0, 342.0), "600");
    let state = harness.state().permissions_state();
    assert!(state.is_some_and(|dialog| !dialog.boxes().contains(&BitBox::Dash)));
}

#[test]
fn only_files_changes_the_selected_files_and_leaves_the_selected_folders() {
    let mut harness = sftp_screen("2.12b");
    // Owner Execute is a dash (the folders have it, index.php has not): tick it.
    harness.get_by_label("Owner Execute").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Only files").click();
    harness.run_steps(STEPS);
    let scope = harness
        .state()
        .permissions_state()
        .map(PermissionsDialog::scope);
    assert_eq!(scope, Some(penssh_core::sftp::Scope::OnlyFiles));
    harness.get_by_label("Change").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rwxr--r--")
    );
    assert_eq!(
        remote_mode(harness.state(), "html").as_deref(),
        Some("rwxr-xr-x")
    );
    assert_eq!(
        remote_mode(harness.state(), "uploads").as_deref(),
        Some("rwxrwxr-x")
    );
}

#[test]
fn files_and_folders_changes_the_selected_folders_too() {
    let mut harness = sftp_screen("2.12b");
    // Others Write is empty on all three items; tick it, with the default scope.
    harness.get_by_label("Others Write").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Change").click();
    harness.run_steps(STEPS);
    assert_eq!(
        remote_mode(harness.state(), "html").as_deref(),
        Some("rwxr-xrwx")
    );
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--rw-")
    );
}

#[test]
fn enter_on_a_focused_box_toggles_that_box_and_does_not_send_a_change() {
    let mut harness = sftp_screen("2.12b");
    let log_before = harness.state().snapshot().log.len();
    // A box of the grid.
    harness.get_by_label("Owner Execute").focus();
    harness.run_steps(STEPS);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    let state = harness
        .state()
        .permissions_state()
        .map(|dialog| dialog.boxes()[2]);
    assert_eq!(state, Some(BitBox::Ticked));
    assert_eq!(harness.state().snapshot().log.len(), log_before);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r--r--")
    );

    // A box under the grid, reached by Tab like the others: Enter toggles it only.
    harness.get_by_label("Sticky").focus();
    harness.run_steps(STEPS);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Permissions));
    let state = harness
        .state()
        .permissions_state()
        .map(|dialog| dialog.boxes()[11]);
    assert_eq!(state, Some(BitBox::Ticked));
    assert_eq!(harness.state().snapshot().log.len(), log_before);
    assert_eq!(
        remote_mode(harness.state(), "html").as_deref(),
        Some("rwxr-xr-x")
    );
}

#[test]
fn enter_in_the_octal_field_is_change() {
    let mut harness = sftp_screen("2.12");
    type_octal(&mut harness, OCTAL_FIELD, "640");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(
        remote_mode(harness.state(), "index.php").as_deref(),
        Some("rw-r-----")
    );
}

#[test]
fn a_dash_box_is_announced_as_mixed() {
    use eframe::egui::accesskit::Toggled;
    let harness = sftp_screen("2.12b");
    let dash = harness
        .get_by_label("Owner Execute")
        .accesskit_node()
        .toggled();
    assert_eq!(dash, Some(Toggled::Mixed));
    let ticked = harness
        .get_by_label("Owner Read")
        .accesskit_node()
        .toggled();
    assert_eq!(ticked, Some(Toggled::True));
    let empty = harness
        .get_by_label("Others Write")
        .accesskit_node()
        .toggled();
    assert_eq!(empty, Some(Toggled::False));
}

// ---------------------------------------------------------------- bookmarks (screen 2.13)

/// Opens the Bookmarks list of a pane with its button.
///
/// @param harness the SFTP window.
/// @param local true for the local pane's button.
fn open_bookmarks(harness: &mut Harness<'_, SftpWindow>, local: bool) {
    let index = if local { 0 } else { 1 };
    harness
        .get_all_by_label("Bookmarks")
        .nth(index)
        .expect("both panes have the button")
        .click();
    harness.run_steps(STEPS);
}

/// The bookmarks of a pane in the window's store.
///
/// @param window the SFTP window.
/// @param local true for the local list.
/// @return the bookmarks in order.
fn stored_bookmarks(window: &SftpWindow, local: bool) -> Vec<String> {
    let list = if local {
        BookmarkList::Local
    } else {
        BookmarkList::Host("profile/web-01".to_owned())
    };
    window
        .places_store()
        .expect("the fixture window keeps bookmarks")
        .bookmarks(&list)
}

/// The remote folder the pane shows.
///
/// @param window the SFTP window.
/// @return the path text.
fn remote_folder(window: &SftpWindow) -> String {
    window.pane_state(false).path_text()
}

/// An SFTP window whose panes have not listed yet: core tries `/srv/missing` on the server and
/// `D:\Photos` on this PC.
///
/// @return the harness, after a few frames.
fn window_trying_start_folders() -> Harness<'static, SftpWindow> {
    let window = SftpWindow::with_fixtures_changed("web-01", |snapshot| {
        for local in [true, false] {
            let pane = snapshot.pane_mut(local);
            pane.listing = None;
            pane.loading = true;
        }
        snapshot.remote.opening = Some(Folder::from_remote_path("/srv/missing"));
        snapshot.local.opening = Some(Folder::local("D:", vec!["Photos".to_owned()]));
    });
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, window: &mut SftpWindow| {
                window.show(ui);
            },
            window,
        );
    harness.run_steps(STEPS);
    harness
}

/// The middle of a part of the remote address bar, measured as the bar lays it out.
///
/// @param harness the window.
/// @param index the part after the root "/": 0 for the first folder.
/// @return the point.
fn remote_path_part(harness: &Harness<'static, SftpWindow>, index: usize) -> Pos2 {
    let pane = harness.state().pane_rect(false);
    // The bar: under the 8 px padding and the 28 px tools row, 6 px gap, 28 px high.
    let bar_left = pane.left() + 1.0 + 8.0;
    let bar_middle = pane.top() + 1.0 + 8.0 + 28.0 + 6.0 + 14.0;
    let font = crate::ui::theme::theme().mono(12.0);
    let width = |text: &str| {
        harness.ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(text.to_owned(), font.clone(), eframe::egui::Color32::BLACK)
                .size()
                .x
        })
    };
    let parts = &harness.state().pane_state(false).path;
    // The root "/" part, then each folder: a gap or a separator, and the part with 3 px sides.
    let mut x = bar_left + 8.0 + width("/") + 6.0;
    for (position, part) in parts.iter().enumerate() {
        if position == 0 {
            x += 2.0;
        } else {
            x += width("/") + 4.0;
        }
        let part_width = width(part) + 6.0;
        if position == index {
            return Pos2::new(x + part_width / 2.0, bar_middle);
        }
        x += part_width;
    }
    panic!("the bar has no part {index}");
}

#[test]
fn the_address_bars_show_the_start_folder_being_tried_not_the_root() {
    let mut harness = window_trying_start_folders();
    assert!(!harness.state().pane_state(false).loaded);
    assert_eq!(remote_folder(harness.state()), "/srv/missing");
    assert_eq!(harness.state().pane_state(true).path_text(), r"D:\Photos");
    // That folder failed: the bar moves on to the next try.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.remote.opening = Some(Folder::from_remote_path("/var/www/shop"));
    });
    harness.run_steps(STEPS);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
    // The listing arrives: the pane shows it, and later tries no longer move the bar.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.remote.opening = None;
        snapshot.remote.loading = false;
        snapshot.remote.listing = Some(Listing {
            serial: 100,
            folder: Folder::from_remote_path("/var/www/shop"),
            entries: Arc::new(Vec::new()),
            kind: ListKind::Open,
            select: None,
        });
    });
    harness.run_steps(STEPS);
    assert!(harness.state().pane_state(false).loaded);
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.remote.opening = Some(Folder::from_remote_path("/home/deploy"));
    });
    harness.run_steps(STEPS);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
}

#[test]
fn a_part_of_the_folder_being_tried_can_be_clicked_while_it_loads() {
    let mut harness = window_trying_start_folders();
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.remote.opening = Some(Folder::from_remote_path("/var/www/shop"));
    });
    harness.run_steps(STEPS);
    // "www" of /var/www/shop: the user's folder wins over the start folder.
    let www = remote_path_part(&harness, 1);
    click_at(&mut harness, www, PointerButton::Primary);
    assert!(harness.state().pane_state(false).loaded);
    assert_eq!(remote_folder(harness.state()), "/var/www");
    assert_eq!(harness.state().snapshot().remote.opening, None);
}

#[test]
fn a_path_typed_while_the_start_folder_loads_is_opened() {
    let mut harness = window_trying_start_folders();
    // A click on the bar past its parts edits the folder being tried.
    let pane = harness.state().pane_rect(false);
    let bar_end = Pos2::new(
        pane.right() - 30.0,
        pane.top() + 1.0 + 8.0 + 28.0 + 6.0 + 14.0,
    );
    click_at(&mut harness, bar_end, PointerButton::Primary);
    harness.event(Event::Text("/var/log".to_owned()));
    harness.run_steps(1);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert!(harness.state().pane_state(false).loaded);
    assert_eq!(remote_folder(harness.state()), "/var/log");
    assert_eq!(harness.state().snapshot().remote.opening, None);
}

/// Clicks a pane's address bar past its parts, so it is edited with its folder selected, and
/// types a text over it; the suggestions of the text have time to arrive.
///
/// @param harness the SFTP window.
/// @param local true for the local pane.
/// @param text the text to type.
fn type_in_bar(harness: &mut Harness<'_, SftpWindow>, local: bool, text: &str) {
    let pane = harness.state().pane_rect(local);
    let bar_end = Pos2::new(
        pane.right() - 30.0,
        pane.top() + 1.0 + 8.0 + 28.0 + 6.0 + 14.0,
    );
    click_at(harness, bar_end, PointerButton::Primary);
    harness.event(Event::Text(text.to_owned()));
    harness.run_steps(STEPS);
}

/// Presses a key with modifiers and lets the window draw.
///
/// @param harness the SFTP window.
/// @param modifiers the modifiers.
/// @param key the key.
fn press(harness: &mut Harness<'_, SftpWindow>, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(STEPS);
}

#[test]
fn tab_completes_the_only_folder_and_keeps_the_keyboard_in_the_bar() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, false, "/var/www/sh");
    assert_eq!(harness.state().suggestion_lines(false).0, ["shop"]);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(false).as_deref(),
        Some("/var/www/shop/")
    );
    // The list now offers the folders of /var/www/shop: a link to a folder counts, files do not.
    assert_eq!(
        harness.state().suggestion_lines(false).0,
        ["current", "html", "logs", "uploads"]
    );
    // Tab did not move the keyboard: typing goes on at the end of the bar.
    harness.event(Event::Text("u".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().path_edit(false).as_deref(),
        Some("/var/www/shop/u")
    );
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(false).as_deref(),
        Some("/var/www/shop/uploads/")
    );
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(harness.state().path_edit(false), None);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop/uploads");
}

#[test]
fn tab_walks_several_local_matches_ignoring_case() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, true, r"d:\photos\2");
    assert_eq!(harness.state().suggestion_lines(true).0, ["2025", "2026"]);
    // The common start first, then each match in turn; Shift+Tab goes back.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(true).as_deref(),
        Some(r"d:\photos\202")
    );
    assert_eq!(
        harness.state().suggestion_lines(true),
        (vec!["2025".to_owned(), "2026".to_owned()], None)
    );
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(true).as_deref(),
        Some(r"d:\photos\2025")
    );
    assert_eq!(harness.state().suggestion_lines(true).1, Some(0));
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(true).as_deref(),
        Some(r"d:\photos\2026")
    );
    press(&mut harness, Modifiers::SHIFT, Key::Tab);
    assert_eq!(
        harness.state().path_edit(true).as_deref(),
        Some(r"d:\photos\2025")
    );
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(
        harness.state().pane_state(true).path_text(),
        r"D:\Photos\2025"
    );
}

#[test]
fn arrows_choose_a_suggestion_and_enter_opens_it() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, false, "/");
    assert_eq!(
        harness.state().suggestion_lines(false),
        (
            vec![
                "etc".to_owned(),
                "home".to_owned(),
                "srv".to_owned(),
                "var".to_owned()
            ],
            None
        )
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(harness.state().suggestion_lines(false).1, Some(1));
    press(&mut harness, Modifiers::NONE, Key::ArrowUp);
    assert_eq!(harness.state().suggestion_lines(false).1, Some(0));
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    // The chosen folder fills the bar; the list keeps its four lines.
    assert_eq!(harness.state().path_edit(false).as_deref(), Some("/home"));
    assert_eq!(harness.state().suggestion_lines(false).0.len(), 4);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(remote_folder(harness.state()), "/home");
}

#[test]
fn a_separator_after_an_arrow_lists_the_folders_of_the_chosen_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, false, "/v");
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(harness.state().path_edit(false).as_deref(), Some("/var"));
    harness.event(Event::Text("/".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().path_edit(false).as_deref(), Some("/var/"));
    assert_eq!(
        harness.state().suggestion_lines(false),
        (vec!["log".to_owned(), "www".to_owned()], None)
    );
    // Escape closes the list and keeps the text; the second one ends editing.
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(
        harness.state().path_edit(false).as_deref(),
        Some("/var/log")
    );
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.state().suggestion_lines(false).0.is_empty());
    assert_eq!(
        harness.state().path_edit(false).as_deref(),
        Some("/var/log")
    );
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(harness.state().path_edit(false), None);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
}

#[test]
fn escape_closes_the_suggestions_then_ends_editing() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, false, "/v");
    assert_eq!(harness.state().suggestion_lines(false).0, ["var"]);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert!(harness.state().suggestion_lines(false).0.is_empty());
    assert_eq!(harness.state().path_edit(false).as_deref(), Some("/v"));
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(harness.state().path_edit(false), None);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
}

#[test]
fn a_click_on_a_suggestion_opens_its_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, false, "/var/");
    assert_eq!(harness.state().suggestion_lines(false).0, ["log", "www"]);
    harness.get_by_label("www").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().path_edit(false), None);
    assert_eq!(remote_folder(harness.state()), "/var/www");
}

#[test]
fn a_click_on_the_suggestion_list_outside_its_lines_keeps_editing() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, false, "/var/");
    assert_eq!(harness.state().suggestion_lines(false).0, ["log", "www"]);
    // The list's 6 px margin, under the bar's left end (the scroll track behaves the same).
    let pane = harness.state().pane_rect(false);
    let bar_bottom = pane.top() + 1.0 + 8.0 + 28.0 + 6.0 + 28.0;
    let margin = Pos2::new(pane.left() + 1.0 + 8.0 + 3.0, bar_bottom + 4.0 + 3.0);
    click_at(&mut harness, margin, PointerButton::Primary);
    assert_eq!(harness.state().path_edit(false).as_deref(), Some("/var/"));
    assert_eq!(harness.state().suggestion_lines(false).0, ["log", "www"]);
    // The keyboard is still in the bar.
    harness.event(Event::Text("w".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().path_edit(false).as_deref(), Some("/var/w"));
}

#[test]
fn a_folder_that_does_not_open_puts_the_old_folder_back_in_the_bar() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, false, "/nowhere");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
    assert_eq!(
        harness.state().pane_state(false).bar_folder().text(),
        "/var/www/shop"
    );
    assert!(harness.state().snapshot().error.is_some());
    // A folder that opens is in the bar at once.
    type_in_bar(&mut harness, false, "/var/log");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(
        harness.state().pane_state(false).bar_folder().text(),
        "/var/log"
    );
}

#[test]
fn ctrl_l_edits_the_active_bar_and_tab_gives_the_keyboard_back_to_the_list() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // The local pane is active at first.
    press(&mut harness, Modifiers::COMMAND, Key::L);
    assert_eq!(
        harness.state().path_edit(true).as_deref(),
        Some(r"D:\Photos\2026")
    );
    // Nothing typed: Tab leaves the bar, and the arrows move in the local list.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(harness.state().path_edit(true), None);
    assert!(harness.ctx.memory(|memory| memory.focused().is_none()));
    let before = harness.state().pane_state(true).cursor;
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_ne!(harness.state().pane_state(true).cursor, before);
    assert!(harness.state().pane_state(true).cursor.is_some());
    // Escape that ends editing gives the list the keyboard too.
    press(&mut harness, Modifiers::COMMAND, Key::L);
    assert!(harness.state().path_edit(true).is_some());
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(harness.state().path_edit(true), None);
    let before = harness.state().pane_state(true).cursor;
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_ne!(harness.state().pane_state(true).cursor, before);
    // Once something is typed, Tab completes instead of leaving.
    press(&mut harness, Modifiers::COMMAND, Key::L);
    harness.event(Event::Text(r"D:\Pho".to_owned()));
    harness.run_steps(STEPS);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(
        harness.state().path_edit(true).as_deref(),
        Some(r"D:\Photos\")
    );
}

#[test]
fn tab_switches_panes_and_each_keeps_its_cursor_and_selection() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Primary,
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    let local_cursor = harness.state().pane_state(true).cursor;
    let local_selection = selected(harness.state(), true);
    assert_eq!(local_selection.len(), 1);
    // Tab: the remote list has the keyboard, no button took it.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert!(harness.ctx.memory(|memory| memory.focused().is_none()));
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(harness.state().pane_state(false).cursor, Some(0));
    assert_eq!(selected(harness.state(), false), ["html"]);
    // The local pane kept its row and selection meanwhile.
    assert_eq!(harness.state().pane_state(true).cursor, local_cursor);
    assert_eq!(selected(harness.state(), true), local_selection);
    // Back to the local pane: Down goes on from where it was.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(
        harness.state().pane_state(true).cursor,
        local_cursor.map(|row| row + 1)
    );
    // And the remote pane kept its own.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_eq!(selected(harness.state(), false), ["logs"]);
}

/// The name of the row under a pane's keyboard cursor.
///
/// @param window the SFTP window.
/// @param local true for the local pane.
/// @return the name, or None without a cursor.
fn cursor_name(window: &SftpWindow, local: bool) -> Option<String> {
    let pane = window.pane_state(local);
    pane.cursor
        .and_then(|row| pane.rows.get(row))
        .map(|row| row.name.clone())
}

#[test]
fn ctrl_f_filters_and_tab_or_escape_give_the_keyboard_back_to_the_list() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Primary,
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    let old = cursor_name(harness.state(), true).expect("a cursor row");
    let first = harness.state().pane_state(true).rows[0].name.clone();
    assert_ne!(old, first);

    // A filter that keeps the cursor row: Tab leaves the box, the cursor stays on it.
    press(&mut harness, Modifiers::COMMAND, Key::F);
    harness.event(Event::Text(old.clone()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().pane_state(true).filter, old);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert!(harness.ctx.memory(|memory| memory.focused().is_none()));
    assert_eq!(harness.state().pane_state(true).filter, old);
    assert_eq!(
        cursor_name(harness.state(), true).as_deref(),
        Some(old.as_str())
    );

    // Escape clears the filter; the cursor is still on the old row.
    press(&mut harness, Modifiers::COMMAND, Key::F);
    // All the text was selected: typing replaces it.
    harness.event(Event::Text(first.clone()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().pane_state(true).filter, first);
    assert_eq!(cursor_name(harness.state(), true), None);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    assert_eq!(harness.state().pane_state(true).filter, "");
    assert!(harness.ctx.memory(|memory| memory.focused().is_none()));
    assert_eq!(
        cursor_name(harness.state(), true).as_deref(),
        Some(old.as_str())
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    assert_ne!(
        cursor_name(harness.state(), true).as_deref(),
        Some(old.as_str())
    );

    // A filter without the cursor row: Tab puts the cursor on the first row left.
    press(&mut harness, Modifiers::COMMAND, Key::F);
    harness.event(Event::Text(first.clone()));
    harness.run_steps(STEPS);
    press(&mut harness, Modifiers::NONE, Key::Tab);
    assert_eq!(harness.state().pane_state(true).cursor, Some(0));
    assert_eq!(
        cursor_name(harness.state(), true).as_deref(),
        Some(first.as_str())
    );
}

/// Counts the rectangles of the last frame with a fill or an outline of a colour.
///
/// @param harness the test harness.
/// @param color the colour looked for.
/// @param outline true to match the outline colour, false the fill.
/// @return how many rectangles have it.
fn rects_in(
    harness: &Harness<'_, SftpWindow>,
    color: eframe::egui::Color32,
    outline: bool,
) -> usize {
    /// Counts in one shape and the shapes inside it.
    ///
    /// @param shape the shape.
    /// @param color the colour looked for.
    /// @param outline true to match the outline colour.
    /// @return the count.
    fn count(shape: &eframe::egui::Shape, color: eframe::egui::Color32, outline: bool) -> usize {
        match shape {
            eframe::egui::Shape::Rect(rect) => {
                let found = if outline {
                    rect.stroke.color == color && rect.stroke.width > 0.0
                } else {
                    rect.fill == color
                };
                usize::from(found)
            }
            eframe::egui::Shape::Vec(shapes) => shapes
                .iter()
                .map(|inner| count(inner, color, outline))
                .sum(),
            _ => 0,
        }
    }
    harness
        .output()
        .shapes
        .iter()
        .map(|clipped| count(&clipped.shape, color, outline))
        .sum()
}

#[test]
fn the_pane_without_the_keyboard_shows_its_selection_and_cursor_in_grey() {
    let theme = crate::ui::theme::theme();
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(150.0, row_y(4)),
        PointerButton::Primary,
    );
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    harness.run_steps(STEPS);
    // The local pane has the keyboard: blue selection and cursor, nothing grey.
    assert!(rects_in(&harness, theme.primary_tint, false) >= 1);
    assert!(rects_in(&harness, theme.primary, true) >= 1);
    assert_eq!(rects_in(&harness, theme.selection_inactive, false), 0);
    assert_eq!(rects_in(&harness, theme.cursor_inactive, true), 0);

    // Tab and Down in the remote pane: the local row turns grey, the remote one is blue.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    press(&mut harness, Modifiers::NONE, Key::ArrowDown);
    harness.run_steps(STEPS);
    assert_eq!(rects_in(&harness, theme.selection_inactive, false), 1);
    assert_eq!(rects_in(&harness, theme.cursor_inactive, true), 1);
    assert!(rects_in(&harness, theme.primary_tint, false) >= 1);
    assert_eq!(selected(harness.state(), false), ["html"]);

    // Back to the local pane: the remote row is the grey one now.
    press(&mut harness, Modifiers::NONE, Key::Tab);
    harness.run_steps(STEPS);
    assert_eq!(rects_in(&harness, theme.selection_inactive, false), 1);
    assert_eq!(rects_in(&harness, theme.cursor_inactive, true), 1);
    assert!(harness.state().pane_state(true).cursor.is_some());
}

#[test]
fn a_typed_tilde_opens_the_home_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    type_in_bar(&mut harness, false, "~");
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(remote_folder(harness.state()), "/home/deploy");
}

#[test]
fn the_bookmarks_list_lists_the_bookmarks_and_marks_the_current_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    open_bookmarks(&mut harness, false);
    assert!(harness.state().menu_open());
    for path in fixtures::REMOTE_BOOKMARKS {
        assert!(harness.query_by_label(path).is_some(), "{path} is listed");
    }
    // The pane's folder /var/www/shop is a bookmark: the last line removes it.
    assert!(harness.query_by_label("Remove this bookmark").is_some());
    assert!(harness.query_by_label("Bookmark this folder").is_none());
    assert!(harness.query_by_label("No bookmarks yet.").is_none());
    // The local list has the local bookmarks only.
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    open_bookmarks(&mut harness, true);
    assert!(harness.query_by_label(r"D:\Work\Clients").is_some());
    assert!(harness.query_by_label("/var/log/nginx").is_none());
}

#[test]
fn a_bookmark_opens_its_folder_and_back_returns() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let list = BookmarkList::Host("profile/web-01".to_owned());
    harness
        .state()
        .places_store()
        .unwrap()
        .add_bookmark(&list, "/var/www/shop/html")
        .unwrap();
    open_bookmarks(&mut harness, false);
    harness.get_by_label("/var/www/shop/html").click();
    harness.run_steps(STEPS);
    assert!(!harness.state().menu_open());
    assert_eq!(remote_folder(harness.state()), "/var/www/shop/html");
    // The html folder is a bookmark now: the list marks it and offers to remove it.
    open_bookmarks(&mut harness, false);
    assert!(harness.query_by_label("Remove this bookmark").is_some());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    harness.get_all_by_label("Back").nth(1).unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
}

#[test]
fn a_bookmark_that_does_not_open_keeps_the_folder_and_the_bookmark() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    open_bookmarks(&mut harness, false);
    harness.get_by_label("/var/log/nginx").click();
    harness.run_steps(STEPS);
    assert_eq!(remote_folder(harness.state()), "/var/www/shop");
    assert_eq!(
        harness
            .state()
            .snapshot()
            .error
            .as_ref()
            .map(|banner| banner.title.clone()),
        Some("Could not open /var/log/nginx.".to_owned())
    );
    assert!(stored_bookmarks(harness.state(), false).contains(&"/var/log/nginx".to_owned()));
}

#[test]
fn the_last_line_removes_and_adds_the_current_folder() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    open_bookmarks(&mut harness, false);
    harness.get_by_label("Remove this bookmark").click();
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some("Removed the bookmark /var/www/shop")
    );
    assert!(!stored_bookmarks(harness.state(), false).contains(&"/var/www/shop".to_owned()));
    open_bookmarks(&mut harness, false);
    assert!(harness.query_by_label("Remove this bookmark").is_none());
    harness.get_by_label("Bookmark this folder").click();
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some("Bookmarked /var/www/shop")
    );
    // A new bookmark goes to the end of the list.
    assert_eq!(
        stored_bookmarks(harness.state(), false)
            .last()
            .map(String::as_str),
        Some("/var/www/shop")
    );
}

#[test]
fn an_empty_list_says_so_and_can_still_bookmark() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let store = harness.state().places_store().unwrap().clone();
    for path in fixtures::LOCAL_BOOKMARKS {
        store.remove_bookmark(&BookmarkList::Local, path).unwrap();
    }
    open_bookmarks(&mut harness, true);
    assert!(harness.query_by_label("No bookmarks yet.").is_some());
    // The line is only a note: a click on it does nothing.
    harness.get_by_label("No bookmarks yet.").click();
    harness.run_steps(STEPS);
    assert!(harness.state().menu_open());
    harness.get_by_label("Bookmark this folder").click();
    harness.run_steps(STEPS);
    assert_eq!(
        stored_bookmarks(harness.state(), true),
        vec![r"D:\Photos\2026".to_owned()]
    );
}

#[test]
fn fifty_bookmarks_turn_bookmark_this_folder_off() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let store = harness.state().places_store().unwrap().clone();
    let list = BookmarkList::Host("profile/web-01".to_owned());
    store.remove_bookmark(&list, "/var/www/shop").unwrap();
    let mut index = 0;
    while store.bookmarks(&list).len() < penssh_core::places::MAX_BOOKMARKS {
        store
            .add_bookmark(&list, &format!("/srv/f{index}"))
            .unwrap();
        index += 1;
    }
    open_bookmarks(&mut harness, false);
    assert!(is_off(&harness, "Bookmark this folder"));
    // 52 lines do not fit the window: the bookmarks scroll and the last line stays inside it.
    let last_line = harness
        .get_by_label("Bookmark this folder")
        .accesskit_node()
        .bounding_box()
        .expect("the line is drawn");
    assert!(last_line.y1 <= 640.0, "{last_line:?}");
    harness.get_by_label("Bookmark this folder").hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("50 bookmarks at most. Remove one first.")
            .is_some()
    );
    // Ctrl+D cannot add a 51st either; the banner says why.
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness.run_steps(STEPS);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(
        store.bookmarks(&list).len(),
        penssh_core::places::MAX_BOOKMARKS
    );
    assert_eq!(
        harness
            .state()
            .snapshot()
            .error
            .as_ref()
            .map(|banner| (banner.title.clone(), banner.reason.clone())),
        Some((
            "Could not save the bookmark.".to_owned(),
            "50 bookmarks at most. Remove one first.".to_owned()
        ))
    );
}

#[test]
fn the_remote_bookmarks_button_is_off_while_not_connected() {
    let mut harness = sftp_screen("2.5");
    let remote_off = harness
        .get_all_by_label("Bookmarks")
        .nth(1)
        .unwrap()
        .accesskit_node()
        .is_disabled();
    assert!(remote_off);
    let local_off = harness
        .get_all_by_label("Bookmarks")
        .next()
        .unwrap()
        .accesskit_node()
        .is_disabled();
    assert!(!local_off);
    harness
        .get_all_by_label("Bookmarks")
        .nth(1)
        .unwrap()
        .hover();
    harness.run_steps(STEPS * 4);
    assert!(harness.query_by_label("Not connected.").is_some());
    harness
        .get_all_by_label("Bookmarks")
        .nth(1)
        .unwrap()
        .click();
    harness.run_steps(STEPS);
    assert!(!harness.state().menu_open());
    // Ctrl+D in the remote pane changes nothing either.
    let before = stored_bookmarks(harness.state(), false);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness.run_steps(STEPS);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(stored_bookmarks(harness.state(), false), before);
}

#[test]
fn ctrl_d_bookmarks_the_folder_of_the_active_pane() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    // The local pane is active at first; D:\Photos\2026 is a bookmark.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some(r"Removed the bookmark D:\Photos\2026")
    );
    assert_eq!(
        stored_bookmarks(harness.state(), true),
        vec![r"D:\Work\Clients".to_owned()]
    );
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some(r"Bookmarked D:\Photos\2026")
    );
    // A click in the remote pane makes it the active one.
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    harness.run_steps(STEPS);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    harness.run_steps(STEPS);
    assert_eq!(
        last_log(harness.state()).as_deref(),
        Some("Removed the bookmark /var/www/shop")
    );
    assert!(!stored_bookmarks(harness.state(), false).contains(&"/var/www/shop".to_owned()));
}

#[test]
fn deleting_a_profile_removes_its_bookmarks_and_last_folders() {
    let mut window = MainWindow::with_fixtures();
    let id = window.store.profiles()[0].id.clone();
    let deleted = BookmarkList::Host(format!("profile/{id}"));
    let other = BookmarkList::Host("config/other".to_owned());
    window.places.add_bookmark(&deleted, "/var/www").unwrap();
    window.places.add_bookmark(&other, "/srv").unwrap();
    window
        .places
        .save_last_folders(&format!("profile/{id}"), Some("/var/www"), None)
        .unwrap();
    window.open_edit_profile(0);
    window.delete_profile_now();
    assert!(
        window
            .store
            .profiles()
            .iter()
            .all(|profile| profile.id != id)
    );
    assert!(window.places.bookmarks(&deleted).is_empty());
    assert_eq!(
        window.places.last_folders(&format!("profile/{id}")).remote,
        None
    );
    // Other hosts keep theirs.
    assert_eq!(window.places.bookmarks(&other), vec!["/srv".to_owned()]);
}

/// Where other programs' files go in a test: a temporary folder with its own pipes.
///
/// @param folder the temporary folder, used as the user folder too.
/// @param config_file the generated config's path.
/// @return the setup.
fn other_programs_setup(
    folder: &Path,
    config_file: PathBuf,
) -> penssh_core::other_programs::OtherProgramsSetup {
    let test_id = penssh_core::profiles::new_id(&[]);
    penssh_core::other_programs::OtherProgramsSetup {
        control_pipe: format!(r"\\.\pipe\penssh-test-control-{test_id}"),
        agent_pipe: format!(r"\\.\pipe\penssh-test-agent-{test_id}"),
        config_file: Some(config_file),
        public_dir: Some(folder.join("public")),
        home: Some(folder.to_path_buf()),
        system_ssh: None,
        own_pid: std::process::id(),
        known_hosts_command: None,
        toast_icon: None,
        access_times: penssh_core::other_programs::access::AccessTimes::default(),
        secrets: std::sync::Arc::new(penssh_core::secrets::MemorySecrets::default()),
    }
}

#[test]
fn the_profiles_go_to_the_generated_ssh_config_and_a_failed_write_shows_once() {
    use penssh_core::other_programs::OtherPrograms;

    let engine = penssh_core::engine::Engine::start().unwrap();
    let folder = std::env::temp_dir().join(format!(
        "penssh-test-ui-config-{}",
        penssh_core::profiles::new_id(&[])
    ));
    let config = folder.join("ssh_config");
    let mut harness = main_window();
    let view = harness.state().agent.link();
    harness.state_mut().set_other_programs(OtherPrograms::start(
        &engine,
        view,
        other_programs_setup(&folder, config.clone()),
        Arc::new(|| {}),
    ));
    let has_host = |host: &str| {
        std::fs::read_to_string(&config).is_ok_and(|text| text.contains(&format!("Host {host}\n")))
    };
    run_until(&mut harness, |_| has_host("web-01"));
    assert!(has_host("web-01"));
    assert!(has_host("shop-staging"));
    // A renamed profile is written again under its new alias.
    let mut renamed = harness.state().store.profiles()[0].clone();
    renamed.name = "Web 01 (new)".to_owned();
    harness.state_mut().store.save_profile(renamed).unwrap();
    run_until(&mut harness, |_| has_host("web-01-new"));
    assert!(has_host("web-01-new"));
    assert!(!has_host("web-01"));
    assert_eq!(harness.state().banner, None);

    // A folder where the file should be: the banner says so, once per reason.
    let blocked = folder.join("blocked");
    std::fs::create_dir_all(blocked.join("inside")).unwrap();
    let mut harness = main_window();
    let view = harness.state().agent.link();
    harness.state_mut().set_other_programs(OtherPrograms::start(
        &engine,
        view,
        other_programs_setup(&folder, blocked.clone()),
        Arc::new(|| {}),
    ));
    run_until(&mut harness, |window| window.banner.is_some());
    let banner = harness.state().banner.clone().unwrap();
    assert_eq!(
        banner.title,
        "Could not write the ssh config for other programs."
    );
    assert!(
        banner
            .detail
            .starts_with(&format!("{}: ", blocked.display())),
        "{}",
        banner.detail
    );
    harness.state_mut().banner = None;
    let mut renamed = harness.state().store.profiles()[0].clone();
    renamed.name = "web-02".to_owned();
    harness.state_mut().store.save_profile(renamed).unwrap();
    run_until(&mut harness, |window| window.config_writes_handled() >= 2);
    assert_eq!(harness.state().config_writes_handled(), 2);
    assert_eq!(harness.state().banner, None);
    drop(harness);
    drop(engine);
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn penssh_open_restores_and_focuses_the_main_window() {
    use penssh_core::other_programs::OtherPrograms;
    use penssh_core::other_programs::control::{
        ANSWER_TIME, ControlAnswer, ControlRequest, ask_blocking,
    };

    let engine = penssh_core::engine::Engine::start().unwrap();
    let folder = std::env::temp_dir().join(format!(
        "penssh-test-ui-open-{}",
        penssh_core::profiles::new_id(&[])
    ));
    let setup = other_programs_setup(&folder, folder.join("ssh_config"));
    let pipe = setup.control_pipe.clone();
    let mut harness = main_window();
    let view = harness.state().agent.link();
    harness.state_mut().set_other_programs(OtherPrograms::start(
        &engine,
        view,
        setup,
        Arc::new(|| {}),
    ));
    harness.run_steps(STEPS);
    let commands = &harness.output().viewport_output[&ViewportId::ROOT].commands;
    assert!(
        !commands.contains(&ViewportCommand::Minimized(false)),
        "{commands:?}"
    );

    let started = Instant::now();
    let answer = loop {
        match ask_blocking(&pipe, &ControlRequest::Open, ANSWER_TIME) {
            Ok(answer) => break answer,
            Err(error) => {
                assert!(started.elapsed() < Duration::from_secs(10), "{error}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    assert_eq!(answer, ControlAnswer::Opened);
    harness.run_steps(1);
    let first = harness.output().viewport_output[&ViewportId::ROOT]
        .commands
        .clone();
    assert!(first.contains(&ViewportCommand::Visible(true)), "{first:?}");
    assert!(
        first.contains(&ViewportCommand::Minimized(false)),
        "{first:?}"
    );
    assert!(!first.contains(&ViewportCommand::Focus), "{first:?}");
    harness.run_steps(1);
    let second = harness.output().viewport_output[&ViewportId::ROOT]
        .commands
        .clone();
    assert!(second.contains(&ViewportCommand::Focus), "{second:?}");
    // One request restores once.
    harness.run_steps(1);
    let third = &harness.output().viewport_output[&ViewportId::ROOT].commands;
    assert!(
        !third.contains(&ViewportCommand::Minimized(false)),
        "{third:?}"
    );
    drop(harness);
    drop(engine);
    let _ = std::fs::remove_dir_all(folder);
}

// ---------------------------------------------------------------- other programs' prompts

/// A main window with the fixtures whose access control shows a fixed state.
///
/// @param screen the design screen to put the window in first.
/// @return the harness, after a few frames.
fn access_window(screen: &str) -> Harness<'static, MainWindow> {
    let mut harness = main_window();
    assert!(harness.state_mut().show_screen(screen), "{screen}");
    harness.run_steps(STEPS);
    harness
}

/// Replaces what access control shows, as if core had changed it.
///
/// @param harness the window.
/// @param view the new state.
fn set_access_view(harness: &mut Harness<'_, MainWindow>, view: AccessView) {
    harness
        .state_mut()
        .set_other_programs(OtherPrograms::fixed_access(view, Vec::new()));
    harness.run_steps(STEPS);
}

#[test]
fn each_access_button_sends_its_own_answer() {
    for (label, scope) in [
        ("Allow once", Some(AllowScope::Once)),
        ("Allow for 1 hour", Some(AllowScope::Hour)),
        ("Allow until PenSSH closes", Some(AllowScope::UntilClose)),
        ("Deny", None),
    ] {
        let mut harness = access_window("1.8");
        harness.get_by_label(label).click();
        harness.run_steps(STEPS);
        match (harness.state().access_sent().as_slice(), scope) {
            (
                [
                    AccessCommand::Allow {
                        card: 1,
                        scope: sent,
                        passphrase: None,
                        password: None,
                        remember: false,
                    },
                ],
                Some(expected),
            ) => assert_eq!(*sent, expected, "{label}"),
            ([AccessCommand::Deny { card: 1 }], None) => {}
            (other, _) => panic!("{label}: unexpected commands {other:?}"),
        }
    }
}

#[test]
fn a_locked_key_prompt_unlocks_first_with_the_typed_passphrase() {
    let mut harness = access_window("1.8b");
    // The program is not signed and its parent has ended.
    assert!(harness.query_by_label("Not signed").is_some());
    assert!(
        harness
            .query_by_label("ssh.exe ← bash.exe ← (ended)")
            .is_some()
    );
    assert!(
        harness
            .query_by_label("It wants to log in with the key storage.ppk, which is locked.")
            .is_some()
    );
    harness
        .get_by_label_contains("Remember in Windows Credential Manager")
        .click();
    harness.run_steps(STEPS);
    harness.get_by_label("Allow once").click();
    harness.run_steps(STEPS);
    match harness.state().access_sent().as_slice() {
        [
            AccessCommand::Allow {
                card: 1,
                scope: AllowScope::Once,
                passphrase: Some(passphrase),
                password: None,
                remember: true,
            },
        ] => assert_eq!(passphrase.expose(), "fixture-text"),
        other => panic!("unexpected commands {other:?}"),
    }
    // The text left the window with the command.
    assert_eq!(harness.state().typed_passphrase(1), "");
}

#[test]
fn the_allow_buttons_are_off_while_the_passphrase_field_is_empty() {
    let mut harness = access_window("1.8b");
    harness.state_mut().type_passphrase(1, "");
    harness.run_steps(STEPS);
    for label in [
        "Allow once",
        "Allow for 1 hour",
        "Allow until PenSSH closes",
    ] {
        assert!(
            harness.get_by_label(label).accesskit_node().is_disabled(),
            "{label}"
        );
    }
    assert!(!harness.get_by_label("Deny").accesskit_node().is_disabled());
    harness.get_by_label("Allow once").click();
    harness.run_steps(STEPS);
    assert!(harness.state().access_sent().is_empty());
}

#[test]
fn a_second_request_keeps_the_passphrase_field_and_allow_wipes_its_text_box() {
    use eframe::egui::text_edit::TextEditState;

    let mut harness = access_window("1.8b");
    // Typed for real, so the text box keeps its own copies (the undo history).
    harness.state_mut().type_passphrase(1, "");
    harness.run_steps(STEPS);
    harness.event(Event::Text("typed-secret".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().typed_passphrase(1), "typed-secret");
    let single = harness.state().passphrase_field_id(1).unwrap();
    assert!(!text_box_copies(&harness.ctx, single).is_empty());
    assert!(harness.ctx.memory(|memory| memory.has_focus(single)));

    // A second request: the dialog switches to its list, the field keeps its id and keyboard.
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![
                fixtures::access_card_storage(1),
                fixtures::access_card_shop_staging(2),
            ],
            ..AccessView::default()
        },
    );
    assert_eq!(harness.state().passphrase_field_id(1), Some(single));
    assert!(harness.ctx.memory(|memory| memory.has_focus(single)));
    assert_eq!(harness.state().typed_passphrase(1), "typed-secret");

    harness
        .get_all_by_label("Allow once")
        .next()
        .unwrap()
        .click();
    harness.run_steps(STEPS);
    match harness.state().access_sent().as_slice() {
        [
            AccessCommand::Allow {
                card: 1,
                passphrase: Some(passphrase),
                ..
            },
        ] => assert_eq!(passphrase.expose(), "typed-secret"),
        other => panic!("unexpected commands {other:?}"),
    }
    // The text box's copies went with the command.
    assert_eq!(harness.state().typed_passphrase(1), "");
    assert_eq!(text_box_copies(&harness.ctx, single), Vec::<String>::new());
    // Core takes the answered card away: no text box state is left for its field.
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![fixtures::access_card_shop_staging(2)],
            ..AccessView::default()
        },
    );
    assert!(TextEditState::load(&harness.ctx, single).is_none());
}

/// The texts a text box keeps in its undo history.
///
/// @param ctx the egui context.
/// @param id the text box.
/// @return the texts that are not empty.
fn text_box_copies(ctx: &eframe::egui::Context, id: eframe::egui::Id) -> Vec<String> {
    let Some(state) = eframe::egui::text_edit::TextEditState::load(ctx, id) else {
        return Vec::new();
    };
    let mut undoer = state.undoer();
    let mut current = (state.cursor.char_range().unwrap_or_default(), String::new());
    let mut copies = Vec::new();
    while let Some(previous) = undoer.undo(&current) {
        let previous = previous.clone();
        if !previous.1.is_empty() {
            copies.push(previous.1.clone());
        }
        current = previous;
    }
    copies
}

#[test]
fn one_unlock_takes_the_passphrase_field_from_every_card_on_that_key() {
    let mut harness = access_window("1.8b");
    assert_eq!(harness.state().typed_passphrase(1), "fixture-text");
    let mut card = fixtures::access_card_storage(1);
    card.needs_passphrase = false;
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![card],
            ..AccessView::default()
        },
    );
    // The typed text is wiped and the card keeps only its access buttons.
    assert_eq!(harness.state().typed_passphrase(1), "");
    assert!(
        harness
            .query_by_label("It wants to log in with the key storage.ppk.")
            .is_some()
    );
    assert!(
        !harness
            .get_by_label("Allow once")
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn two_requests_are_two_cards_answered_each_on_its_own() {
    let mut harness = access_window("1.8e");
    harness.run_steps(STEPS);
    assert!(
        harness
            .query_by_label_contains("Two requests come from claude.exe.")
            .is_some()
    );
    assert_eq!(harness.get_all_by_label("Deny").count(), 2);
    // The first card answers first, then the list scrolls to the second one.
    harness
        .get_all_by_label("Allow for 1 hour")
        .next()
        .unwrap()
        .click();
    harness.run_steps(STEPS);
    harness.event(Event::PointerMoved(Pos2::new(450.0, 300.0)));
    harness.run_steps(1);
    harness.event(Event::MouseWheel {
        unit: eframe::egui::MouseWheelUnit::Point,
        phase: eframe::egui::TouchPhase::Move,
        source: eframe::egui::MouseWheelSource::Wheel,
        delta: Vec2::new(0.0, -400.0),
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(STEPS);
    harness.get_all_by_label("Deny").nth(1).unwrap().click();
    harness.run_steps(STEPS);
    match harness.state().access_sent().as_slice() {
        [
            AccessCommand::Allow {
                card: 1,
                scope: AllowScope::Hour,
                ..
            },
            AccessCommand::Deny { card: 2 },
        ] => {}
        other => panic!("unexpected commands {other:?}"),
    }
}

#[test]
fn escape_hides_the_access_dialog_without_answering_and_open_brings_it_back() {
    let mut harness = access_window("1.8e");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::Hide]
    ));

    // Core now says the dialog is hidden: the bar names the waiting requests and offers Open.
    let hidden = AccessView {
        cards: vec![
            fixtures::access_card_web_01(1),
            fixtures::access_card_shop_staging(2),
        ],
        hidden: true,
        ..AccessView::default()
    };
    set_access_view(&mut harness, hidden.clone());
    assert_eq!(harness.state().programs_bar().waiting, 2);
    assert!(harness.query_by_label("Allow once").is_none());
    harness.get_by_label("Open").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::Show]
    ));

    // With no key unlocked the bar still shows, with "No key unlocked".
    let mut locked = access_window("1.8b");
    set_access_view(&mut locked, hidden);
    assert_eq!(locked.state().status_bar_state(), StatusBar::NoKey);
}

#[test]
fn the_dialog_says_when_the_program_stopped_waiting() {
    let harness = access_window("1.8g");
    assert!(
        harness
            .query_by_label("The program stopped waiting. Your answer counts for its next try.")
            .is_some()
    );
    let harness = access_window("1.8");
    assert!(
        harness
            .query_by_label_contains("The program stopped waiting")
            .is_none()
    );
}

#[test]
fn the_unlock_prompt_of_an_allowed_program_unlocks_or_cancels() {
    let mut harness = access_window("1.8d");
    // Real core gives this card needs_passphrase: false; what the user types must survive the
    // frames and reach the command.
    harness.state_mut().type_passphrase(1, "");
    harness.event(Event::Text("hunter2".to_owned()));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().typed_passphrase(1), "hunter2");
    harness.get_by_label("Unlock").click();
    harness.run_steps(STEPS);
    match harness.state().access_sent().as_slice() {
        [
            AccessCommand::Unlock {
                card: 1,
                passphrase,
                remember: false,
            },
        ] => assert_eq!(passphrase.expose(), "hunter2"),
        other => panic!("unexpected commands {other:?}"),
    }
    assert_eq!(harness.state().typed_passphrase(1), "");

    // Escape is Cancel.
    let mut harness = access_window("1.8d");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::CancelUnlock { card: 1 }]
    ));
}

#[test]
fn the_host_key_dialog_of_a_program_trusts_or_cancels() {
    let mut harness = access_window("1.11");
    assert!(
        harness
            .query_by_label("claude.exe is connecting (ssh.exe ← bash.exe ← claude.exe).")
            .is_some()
    );
    harness.get_by_label("Trust and connect").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::TrustHostKey {
            card: 1,
            save: true
        }]
    ));

    // The box can be unticked: trusted for this connection only.
    let mut harness = access_window("1.11");
    harness.get_by_label_contains("Save it in").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().host_key_save_box(1), Some(false));
    harness.get_by_label("Trust and connect").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::TrustHostKey {
            card: 1,
            save: false
        }]
    ));

    let mut harness = access_window("1.11");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::CancelHostKey { card: 1 }]
    ));
}

#[test]
fn the_changed_host_key_dialog_replaces_or_cancels() {
    let mut harness = access_window("1.11b");
    assert!(
        harness
            .query_by_label("claude.exe is connecting (ssh.exe ← bash.exe ← claude.exe).")
            .is_some()
    );
    harness.get_by_label("Replace the saved key").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::TrustHostKey {
            card: 1,
            save: true
        }]
    ));
    let mut harness = access_window("1.11b");
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::CancelHostKey { card: 1 }]
    ));
}

#[test]
fn the_status_bar_names_the_allowed_programs_and_opens_the_activity_log() {
    let mut harness = access_window("1.9");
    // The log dialog is open over the bar: close it to use the bar.
    harness.get_by_label("Close").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
    assert_eq!(
        harness.state().status_bar_state(),
        StatusBar::Unlocked {
            count: 1,
            first_locks_in: Some(47)
        }
    );
    assert_eq!(harness.state().programs_bar().allowed, 1);
    harness.get_by_label("Activity").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::ProgramAccess));

    // Lock all also ends the grants.
    harness.get_by_label("Close").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Lock all").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::EndGrants]
    ));

    // A grant with no key unlocked still shows the bar, with Lock all.
    let mut locked = access_window("1.8d");
    set_access_view(
        &mut locked,
        AccessView {
            grants: vec![fixtures::grant_web_01()],
            ..AccessView::default()
        },
    );
    assert_eq!(locked.state().status_bar_state(), StatusBar::NoKey);
    assert!(locked.query_by_label("Lock all").is_some());
}

#[test]
fn the_program_access_log_lists_lines_and_clear_asks_core() {
    let mut harness = access_window("1.9");
    assert!(
        harness
            .query_by_label("12:42:10 codex.exe db-backup password denied")
            .is_some()
    );
    assert!(
        harness
            .query_by_label(
                "12:44:31 claude.exe web-01 key servers_ed25519 used, allowed until 13:41"
            )
            .is_some()
    );
    harness.get_by_label("Clear").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::ClearLog]
    ));
    // Escape closes the log.
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);

    // File > Program access… opens it.
    let mut harness = main_window();
    harness.run_steps(STEPS);
    choose_in_file_menu(&mut harness, "Program access…");
    assert_eq!(harness.state().dialog, Some(MainDialog::ProgramAccess));
}

#[test]
fn the_unlock_prompt_shows_the_stopped_waiting_note() {
    let mut harness = access_window("1.8d");
    assert!(
        harness
            .query_by_label_contains("The program stopped waiting")
            .is_none()
    );
    let mut card = fixtures::unlock_card_web_01(1);
    card.stopped_waiting = true;
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![card],
            ..AccessView::default()
        },
    );
    assert!(
        harness
            .query_by_label("The program stopped waiting. Your answer counts for its next try.")
            .is_some()
    );
}

#[test]
fn a_new_card_does_not_take_the_keyboard_from_the_one_being_typed_in() {
    let two = |count: u64| AccessView {
        cards: (1..=count).map(fixtures::access_card_storage).collect(),
        ..AccessView::default()
    };
    let mut harness = main_window();
    set_access_view(&mut harness, two(2));
    let focused = harness.ctx.memory(|memory| memory.focused());
    assert!(focused.is_some());
    // A third request arrives while the user is typing in one of the first two.
    set_access_view(&mut harness, two(3));
    assert_eq!(harness.ctx.memory(|memory| memory.focused()), focused);
}

#[test]
fn hiding_the_dialog_wipes_what_was_typed_in_its_cards() {
    let mut harness = access_window("1.8b");
    assert_eq!(harness.state().typed_passphrase(1), "fixture-text");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().typed_passphrase(1), "");
}

#[test]
fn the_program_host_key_dialog_adds_nothing_to_the_texts_of_2_3() {
    let mut harness = access_window("1.11");
    let mut card = fixtures::host_key_card(1, false);
    card.requests = 2;
    set_access_view(
        &mut harness,
        AccessView {
            host_keys: vec![card],
            ..AccessView::default()
        },
    );
    assert!(
        harness
            .query_by_label_contains("connections wait")
            .is_none()
    );
}

/// Opens screen 1.8c or 1.8f with an empty password field and types a password with real key
/// events.
///
/// @param screen the design screen.
/// @param text what to type.
/// @return the window.
fn password_window(screen: &str, text: &str) -> Harness<'static, MainWindow> {
    let mut harness = access_window(screen);
    harness.state_mut().type_passphrase(1, "");
    harness.run_steps(STEPS);
    harness.event(Event::Text(text.to_owned()));
    harness.run_steps(STEPS);
    harness
}

#[test]
fn a_password_card_allows_with_the_typed_password_and_wipes_it() {
    use eframe::egui::text_edit::TextEditState;

    let mut harness = password_window("1.8c", "s3cret-pw");
    assert_eq!(harness.state().typed_passphrase(1), "s3cret-pw");
    assert!(
        harness
            .query_by_label("It wants the password of this profile.")
            .is_some()
    );
    assert!(
        harness
            .query_by_label_contains("Saved at once: PenSSH cannot see whether the login works.")
            .is_some()
    );
    // No red line: no password was refused yet.
    assert!(
        harness
            .query_by_label_contains("The server did not accept")
            .is_none()
    );
    let field = harness.state().passphrase_field_id(1).unwrap();
    assert!(harness.ctx.memory(|memory| memory.has_focus(field)));
    assert!(!text_box_copies(&harness.ctx, field).is_empty());
    harness
        .get_by_label_contains("Remember in Windows Credential Manager")
        .click();
    harness.run_steps(STEPS);
    harness.get_by_label("Allow until PenSSH closes").click();
    harness.run_steps(STEPS);
    match harness.state().access_sent().as_slice() {
        [
            AccessCommand::Allow {
                card: 1,
                scope: AllowScope::UntilClose,
                passphrase: None,
                password: Some(password),
                remember: true,
            },
        ] => assert_eq!(password.expose(), "s3cret-pw"),
        other => panic!("unexpected commands {other:?}"),
    }
    assert_eq!(harness.state().typed_passphrase(1), "");
    assert_eq!(text_box_copies(&harness.ctx, field), Vec::<String>::new());
    // Core takes the answered card away: no text box state is left for its field.
    set_access_view(&mut harness, AccessView::default());
    assert!(TextEditState::load(&harness.ctx, field).is_none());
}

#[test]
fn the_allow_buttons_of_a_password_card_are_off_while_its_field_is_empty() {
    let mut harness = access_window("1.8c");
    harness.state_mut().type_passphrase(1, "");
    harness.run_steps(STEPS);
    for label in [
        "Allow once",
        "Allow for 1 hour",
        "Allow until PenSSH closes",
    ] {
        assert!(
            harness.get_by_label(label).accesskit_node().is_disabled(),
            "{label}"
        );
    }
    assert!(!harness.get_by_label("Deny").accesskit_node().is_disabled());
    harness.get_by_label("Allow once").click();
    harness.run_steps(STEPS);
    assert!(harness.state().access_sent().is_empty());
}

#[test]
fn enter_in_a_password_field_of_an_access_card_allows_and_denies_nothing() {
    let mut harness = password_window("1.8c", "s3cret-pw");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert!(harness.state().access_sent().is_empty());
    assert_eq!(harness.state().typed_passphrase(1), "s3cret-pw");
}

#[test]
fn a_password_card_with_a_saved_password_has_no_field_and_sends_no_password() {
    let mut card = fixtures::access_card_db_backup(1);
    card.needs_password = false;
    let mut harness = main_window();
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![card],
            ..AccessView::default()
        },
    );
    assert!(
        harness
            .query_by_label("It wants the password of this profile.")
            .is_some()
    );
    assert!(harness.query_by_label("Password").is_none());
    assert!(
        harness
            .query_by_label_contains("Remember in Windows Credential Manager")
            .is_none()
    );
    harness.get_by_label("Allow once").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::Allow {
            card: 1,
            scope: AllowScope::Once,
            passphrase: None,
            password: None,
            remember: false,
        }]
    ));
}

#[test]
fn a_password_field_keeps_its_id_and_the_keyboard_when_the_dialog_becomes_a_list() {
    let mut harness = password_window("1.8c", "typed-secret");
    let single = harness.state().passphrase_field_id(1).unwrap();
    assert!(harness.ctx.memory(|memory| memory.has_focus(single)));
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![
                fixtures::access_card_db_backup(1),
                fixtures::access_card_shop_staging(2),
            ],
            ..AccessView::default()
        },
    );
    assert_eq!(harness.state().passphrase_field_id(1), Some(single));
    assert!(harness.ctx.memory(|memory| memory.has_focus(single)));
    assert_eq!(harness.state().typed_passphrase(1), "typed-secret");
    harness
        .get_all_by_label("Allow once")
        .next()
        .unwrap()
        .click();
    harness.run_steps(STEPS);
    match harness.state().access_sent().as_slice() {
        [
            AccessCommand::Allow {
                card: 1,
                password: Some(password),
                ..
            },
        ] => assert_eq!(password.expose(), "typed-secret"),
        other => panic!("unexpected commands {other:?}"),
    }
    assert_eq!(text_box_copies(&harness.ctx, single), Vec::<String>::new());
}

#[test]
fn hiding_the_dialog_wipes_a_typed_password_and_its_text_box() {
    let mut harness = password_window("1.8c", "typed-secret");
    let field = harness.state().passphrase_field_id(1).unwrap();
    assert!(!text_box_copies(&harness.ctx, field).is_empty());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().typed_passphrase(1), "");
    assert_eq!(text_box_copies(&harness.ctx, field), Vec::<String>::new());
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::Hide]
    ));
}

#[test]
fn a_password_card_that_stops_asking_for_a_password_loses_what_was_typed() {
    let mut harness = password_window("1.8c", "typed-secret");
    let field = harness.state().passphrase_field_id(1).unwrap();
    // Another card saved the profile's password.
    let mut card = fixtures::access_card_db_backup(1);
    card.needs_password = false;
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![card],
            ..AccessView::default()
        },
    );
    assert_eq!(harness.state().typed_passphrase(1), "");
    assert_eq!(text_box_copies(&harness.ctx, field), Vec::<String>::new());
}

#[test]
fn the_password_prompt_of_an_allowed_program_logs_in_with_the_typed_password() {
    use eframe::egui::text_edit::TextEditState;

    let mut harness = password_window("1.8f", "typed-pw");
    assert!(
        harness
            .query_by_label("claude.exe wants to log in to backup@10.0.4.17.")
            .is_some()
    );
    assert!(
        harness
            .query_by_label("The server did not accept the password. Type it again.")
            .is_some()
    );
    // The prompt has no Allow or Deny buttons.
    assert!(harness.query_by_label("Allow once").is_none());
    assert!(harness.query_by_label("Deny").is_none());
    let field = harness.state().passphrase_field_id(1).unwrap();
    assert!(harness.ctx.memory(|memory| memory.has_focus(field)));
    harness
        .get_by_label_contains("Remember in Windows Credential Manager")
        .click();
    harness.run_steps(STEPS);
    harness.get_by_label("Log in").click();
    harness.run_steps(STEPS);
    match harness.state().access_sent().as_slice() {
        [
            AccessCommand::LogIn {
                card: 1,
                password,
                remember: true,
            },
        ] => assert_eq!(password.expose(), "typed-pw"),
        other => panic!("unexpected commands {other:?}"),
    }
    assert_eq!(harness.state().typed_passphrase(1), "");
    assert_eq!(text_box_copies(&harness.ctx, field), Vec::<String>::new());
    set_access_view(&mut harness, AccessView::default());
    assert!(TextEditState::load(&harness.ctx, field).is_none());
}

#[test]
fn the_password_prompt_ignores_an_empty_field_and_enter_logs_in_with_the_typed_text() {
    let mut harness = access_window("1.8f");
    harness.get_by_label("Log in").click();
    harness.run_steps(STEPS);
    assert!(harness.state().access_sent().is_empty());
    // Enter with text in the field is Log in, as in the unlock prompt.
    let mut harness = password_window("1.8f", "typed-pw");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::LogIn { card: 1, .. }]
    ));
}

#[test]
fn cancel_and_escape_cancel_the_password_prompt_and_wipe_the_field() {
    let mut harness = password_window("1.8f", "typed-pw");
    let field = harness.state().passphrase_field_id(1).unwrap();
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::CancelPassword { card: 1 }]
    ));
    assert_eq!(harness.state().typed_passphrase(1), "");
    assert_eq!(text_box_copies(&harness.ctx, field), Vec::<String>::new());

    let mut harness = password_window("1.8f", "typed-pw");
    let field = harness.state().passphrase_field_id(1).unwrap();
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().access_sent().as_slice(),
        [AccessCommand::CancelPassword { card: 1 }]
    ));
    assert_eq!(harness.state().typed_passphrase(1), "");
    assert_eq!(text_box_copies(&harness.ctx, field), Vec::<String>::new());
}

#[test]
fn the_password_prompt_without_a_refusal_has_no_red_line_and_shows_the_stopped_note() {
    let mut card = fixtures::password_card_db_backup(1);
    card.password_rejected = false;
    card.stopped_waiting = true;
    let mut harness = main_window();
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![card],
            ..AccessView::default()
        },
    );
    assert!(
        harness
            .query_by_label_contains("The server did not accept")
            .is_none()
    );
    assert!(
        harness
            .query_by_label("The program stopped waiting. Your answer counts for its next try.")
            .is_some()
    );
}

#[test]
fn access_requests_come_before_a_password_prompt_and_a_new_one_keeps_the_keyboard() {
    let mut harness = access_window("1.8f");
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![
                fixtures::password_card_db_backup(1),
                fixtures::access_card_web_01(2),
            ],
            ..AccessView::default()
        },
    );
    assert!(harness.query_by_label("Allow once").is_some());
    assert!(harness.query_by_label("Log in").is_none());

    // A password card that arrives while the user types elsewhere never takes the keyboard.
    let mut harness = main_window();
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![fixtures::access_card_storage(1)],
            ..AccessView::default()
        },
    );
    let focused = harness.ctx.memory(|memory| memory.focused());
    assert!(focused.is_some());
    set_access_view(
        &mut harness,
        AccessView {
            cards: vec![
                fixtures::access_card_storage(1),
                fixtures::access_card_db_backup(2),
            ],
            ..AccessView::default()
        },
    );
    assert_eq!(harness.ctx.memory(|memory| memory.focused()), focused);
}

/// Opens a Settings screen of Other programs with its fixed rows.
///
/// @param screen the screen number: 1.7, 1.7c, 1.7d, 1.7e or 1.7f.
/// @return the harness.
fn settings_screen(screen: &str) -> Harness<'static, MainWindow> {
    let mut harness = main_window();
    harness.state_mut().show_screen(screen);
    harness.run_steps(STEPS);
    harness
}

/// Changes what the fixed rows of an open Settings dialog show.
///
/// @param harness the main window.
/// @param change what to change in the rows now shown.
fn change_rows(
    harness: &mut Harness<'_, MainWindow>,
    change: impl FnOnce(&mut penssh_core::other_programs::settings_rows::RowsView),
) {
    let mut view = harness.state().settings_view();
    change(&mut view);
    let rows = penssh_core::other_programs::settings_rows::SettingsRows::fixed(view);
    harness.state_mut().set_settings_rows(rows);
    harness.run_steps(STEPS);
}

#[test]
fn opening_settings_sends_check_to_the_rows() {
    let mut harness = main_window();
    harness.get_by_label("Settings").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::Settings));
    assert_eq!(
        harness.state().settings_rows_sent(),
        &[penssh_core::other_programs::settings_rows::RowsCommand::Check]
    );
}

#[test]
fn every_settings_screen_of_other_programs_draws() {
    for screen in ["1.7", "1.7c", "1.7d", "1.7e", "1.7f"] {
        let mut harness = main_window();
        assert!(harness.state_mut().show_screen(screen), "screen {screen}");
        harness.run_steps(STEPS);
        assert_eq!(harness.state().dialog, Some(MainDialog::Settings));
    }
}

#[test]
fn the_rows_of_other_programs_show_what_is_not_set_up() {
    let harness = settings_screen("1.7");
    assert!(
        harness
            .query_by_label("ssh <host> with the ssh of Windows")
            .is_some()
    );
    assert!(harness.query_by_label("Not set up").is_some());
    assert!(harness.query_by_label("Add to ~/.ssh/config…").is_some());
    assert!(
        harness
            .query_by_label("The penssh command on PATH")
            .is_some()
    );
    assert!(harness.query_by_label("Not on PATH").is_some());
    assert!(harness.query_by_label("Add to PATH…").is_some());
    assert!(harness.query_by_label("Remove from PATH").is_none());
}

#[test]
fn the_rows_of_other_programs_show_what_is_set_up() {
    let harness = settings_screen("1.7c");
    assert!(
        harness
            .query_by_label("~/.ssh/config includes PenSSH's hosts")
            .is_some()
    );
    assert!(harness.query_by_label("On PATH").is_some());
    assert!(harness.query_by_label("Remove from PATH").is_some());
    assert!(harness.query_by_label("Add to ~/.ssh/config…").is_none());
    assert!(harness.query_by_label("Add to PATH…").is_none());
}

#[test]
fn a_build_from_source_has_no_path_button() {
    let harness = settings_screen("1.7f");
    assert!(
        harness
            .query_by_label("Not available in this build")
            .is_some()
    );
    assert!(harness.query_by_label("Add to PATH…").is_none());
    assert!(harness.query_by_label("Remove from PATH").is_none());
    // The ssh row is not affected.
    assert!(harness.query_by_label("Add to ~/.ssh/config…").is_some());
}

#[test]
fn rows_still_checking_have_no_buttons() {
    use penssh_core::other_programs::settings_rows::{IncludeRow, PathRow};
    let mut harness = settings_screen("1.7");
    change_rows(&mut harness, |view| {
        view.include = IncludeRow::Checking;
        view.path = PathRow::Checking;
    });
    assert_eq!(harness.query_all_by_label("Checking…").count(), 2);
    assert!(harness.query_by_label("Add to ~/.ssh/config…").is_none());
    assert!(harness.query_by_label("Add to PATH…").is_none());
}

#[test]
fn add_to_ssh_config_asks_first_and_sends_add_on_confirm() {
    use penssh_core::other_programs::settings_rows::RowsCommand;
    let mut harness = settings_screen("1.7");
    harness.get_by_label("Add to ~/.ssh/config…").click();
    harness.run_steps(STEPS);
    assert!(harness.state().settings_confirm().is_some());
    assert!(
        harness
            .query_by_label(
                "PenSSH adds these two lines at the top of C:\\Users\\dev\\.ssh\\config and changes nothing else:"
            )
            .is_some()
    );
    // Nothing is edited until Add.
    assert_eq!(
        harness.state().settings_rows_sent(),
        &[RowsCommand::ClearError]
    );
    harness.get_by_label("Add").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().settings_rows_sent(),
        &[RowsCommand::ClearError, RowsCommand::AddInclude]
    );
    // The confirmation stays open until the row turns SetUp.
    assert!(harness.state().settings_confirm().is_some());
}

#[test]
fn the_ssh_config_confirmation_says_creates_when_there_is_no_file() {
    use penssh_core::other_programs::settings_rows::IncludeRow;
    let mut harness = settings_screen("1.7d");
    change_rows(&mut harness, |view| {
        view.include = IncludeRow::NotSetUp { file_exists: false };
    });
    assert!(
        harness
            .query_by_label("PenSSH creates C:\\Users\\dev\\.ssh\\config with these two lines:")
            .is_some()
    );
}

#[test]
fn cancel_in_a_confirmation_closes_it_and_clears_the_error() {
    use penssh_core::other_programs::settings_rows::RowsCommand;
    let mut harness = settings_screen("1.7e");
    // The Cancel of Settings is behind the confirmation: the last one is the confirmation's.
    let cancel = harness
        .query_all_by_label("Cancel")
        .last()
        .expect("a Cancel button");
    cancel.click();
    harness.run_steps(STEPS);
    assert!(harness.state().settings_confirm().is_none());
    assert_eq!(
        harness.state().settings_rows_sent(),
        &[RowsCommand::ClearError]
    );
    // Settings itself stays open.
    assert_eq!(harness.state().dialog, Some(MainDialog::Settings));
}

#[test]
fn escape_closes_the_confirmation_before_settings() {
    let mut harness = settings_screen("1.7d");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(harness.state().settings_confirm().is_none());
    assert_eq!(harness.state().dialog, Some(MainDialog::Settings));
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
}

#[test]
fn the_ssh_config_confirmation_closes_when_the_row_is_set_up() {
    use penssh_core::other_programs::settings_rows::IncludeRow;
    let mut harness = settings_screen("1.7d");
    assert!(harness.state().settings_confirm().is_some());
    change_rows(&mut harness, |view| view.include = IncludeRow::SetUp);
    assert!(harness.state().settings_confirm().is_none());
    assert_eq!(harness.state().dialog, Some(MainDialog::Settings));
}

#[test]
fn the_path_confirmation_closes_when_the_row_is_on_path() {
    use penssh_core::other_programs::settings_rows::PathRow;
    let mut harness = settings_screen("1.7e");
    assert!(harness.state().settings_confirm().is_some());
    change_rows(&mut harness, |view| view.path = PathRow::OnPath);
    assert!(harness.state().settings_confirm().is_none());
}

#[test]
fn a_confirmation_stays_open_with_the_error_when_the_edit_failed() {
    use penssh_core::other_programs::settings_rows::{IncludeRow, RowAction, RowError};
    let mut harness = settings_screen("1.7d");
    let text = "~/.ssh/config could not be changed: the file is read-only.";
    change_rows(&mut harness, |view| {
        view.error = Some(RowError {
            action: RowAction::AddInclude,
            text: text.to_owned(),
        });
    });
    assert!(harness.state().settings_confirm().is_some());
    assert_eq!(harness.query_all_by_label(text).count(), 1);
    // Even a row that turned SetUp keeps the dialog while an error is there.
    change_rows(&mut harness, |view| view.include = IncludeRow::SetUp);
    assert!(harness.state().settings_confirm().is_some());
}

#[test]
fn the_confirmation_buttons_are_off_while_its_edit_runs() {
    use penssh_core::other_programs::settings_rows::RowAction;
    let mut harness = settings_screen("1.7e");
    assert!(!is_main_off(&harness, "Add to PATH"));
    change_rows(&mut harness, |view| view.busy = Some(RowAction::AddToPath));
    assert!(is_main_off(&harness, "Add to PATH"));
    let cancel = harness
        .query_all_by_label("Cancel")
        .last()
        .expect("a Cancel button");
    assert!(cancel.accesskit_node().is_disabled());
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(
        harness.state().settings_confirm().is_some(),
        "Escape does not cancel a running edit"
    );
}

#[test]
fn row_buttons_are_off_while_an_edit_runs() {
    use penssh_core::other_programs::settings_rows::RowAction;
    let mut harness = settings_screen("1.7");
    assert!(!is_main_off(&harness, "Add to ~/.ssh/config…"));
    assert!(!is_main_off(&harness, "Add to PATH…"));
    change_rows(&mut harness, |view| view.busy = Some(RowAction::AddInclude));
    assert!(is_main_off(&harness, "Add to ~/.ssh/config…"));
    assert!(is_main_off(&harness, "Add to PATH…"));

    let mut harness = settings_screen("1.7c");
    change_rows(&mut harness, |view| {
        view.busy = Some(RowAction::RemoveFromPath);
    });
    assert!(is_main_off(&harness, "Remove from PATH"));
}

#[test]
fn remove_from_path_acts_at_once_and_a_failure_shows_under_the_row() {
    use penssh_core::other_programs::settings_rows::{RowAction, RowError, RowsCommand};
    let mut harness = settings_screen("1.7c");
    harness.get_by_label("Remove from PATH").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().settings_rows_sent(),
        &[RowsCommand::RemoveFromPath]
    );
    assert!(harness.state().settings_confirm().is_none());
    let text = "PATH could not be changed: it would be longer than 32767 characters.";
    assert!(harness.query_by_label(text).is_none());
    change_rows(&mut harness, |view| {
        view.error = Some(RowError {
            action: RowAction::RemoveFromPath,
            text: text.to_owned(),
        });
    });
    assert_eq!(harness.query_all_by_label(text).count(), 1);
}

#[test]
fn the_old_copy_left_line_shows_under_the_ssh_row() {
    let mut harness = settings_screen("1.7");
    let text = "~/.ssh/config.penssh-old is left from an earlier try; check it, then delete it.";
    assert!(harness.query_by_label(text).is_none());
    change_rows(&mut harness, |view| view.old_copy_left = true);
    assert_eq!(harness.query_all_by_label(text).count(), 1);
}

#[test]
fn a_moved_penssh_shows_the_old_folders_under_the_path_row() {
    use penssh_core::other_programs::settings_rows::RowsCommand;
    let mut harness = settings_screen("1.7c");
    assert!(harness.query_by_label("Remove old folder").is_none());
    change_rows(&mut harness, |view| {
        view.old_path_folders = vec![
            std::path::PathBuf::from("D:\\Old\\PenSSH\\cli"),
            std::path::PathBuf::from("E:\\Other\\cli"),
        ];
    });
    assert!(
        harness
            .query_by_label(
                "PATH still has the folder of a moved PenSSH: D:\\Old\\PenSSH\\cli, E:\\Other\\cli"
            )
            .is_some()
    );
    harness.get_by_label("Remove old folder").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().settings_rows_sent(),
        &[RowsCommand::RemoveOldFromPath]
    );
}

#[test]
fn the_moved_penssh_line_is_also_in_the_path_confirmation() {
    use penssh_core::other_programs::settings_rows::RowsCommand;
    let mut harness = settings_screen("1.7e");
    assert_eq!(
        harness
            .query_all_by_label("PATH still has the folder of a moved PenSSH: D:\\Old\\PenSSH\\cli")
            .count(),
        1,
        "the Settings dialog behind the confirmation does not draw it a second time"
    );
    harness.get_by_label("Remove old folder").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().settings_rows_sent(),
        &[RowsCommand::RemoveOldFromPath]
    );
    // The confirmation stays: only Add or Cancel close it.
    assert!(harness.state().settings_confirm().is_some());
}

#[test]
fn remove_old_folder_is_off_while_it_runs_and_its_failure_shows_under_the_line() {
    use penssh_core::other_programs::settings_rows::{RowAction, RowError};
    let mut harness = settings_screen("1.7e");
    assert!(!is_main_off(&harness, "Remove old folder"));
    change_rows(&mut harness, |view| {
        view.busy = Some(RowAction::RemoveOldFromPath);
    });
    assert!(is_main_off(&harness, "Remove old folder"));
    let text =
        "PATH could not be changed: another program keeps changing it; try again in a moment.";
    change_rows(&mut harness, |view| {
        view.busy = None;
        view.error = Some(RowError {
            action: RowAction::RemoveOldFromPath,
            text: text.to_owned(),
        });
    });
    assert!(!is_main_off(&harness, "Remove old folder"));
    assert_eq!(harness.query_all_by_label(text).count(), 1);
}

#[test]
fn settings_has_no_moved_penssh_line_without_old_folders() {
    let harness = settings_screen("1.7");
    assert!(harness.query_by_label("Remove old folder").is_none());
}

#[test]
fn a_build_from_source_never_offers_to_remove_an_old_folder() {
    let mut harness = settings_screen("1.7f");
    change_rows(&mut harness, |view| {
        view.old_path_folders = vec![std::path::PathBuf::from("D:\\Apps\\PenSSH\\cli")];
    });
    assert!(harness.query_by_label("Remove old folder").is_none());
}

#[test]
fn a_folder_on_path_that_could_not_be_recorded_closes_the_confirmation_and_shows_under_the_row() {
    use penssh_core::other_programs::settings_rows::{PathRow, RowAction, RowError};
    let mut harness = settings_screen("1.7e");
    let text = "The folder is on PATH, but PenSSH could not note it to offer its removal after a move: C:\\Users\\dev\\AppData\\Roaming\\penssh\\settings.toml could not be saved: Permission denied.";
    change_rows(&mut harness, |view| {
        view.path = PathRow::OnPath;
        view.error = Some(RowError {
            action: RowAction::RecordPathFolder,
            text: text.to_owned(),
        });
    });
    assert!(harness.state().settings_confirm().is_none());
    assert_eq!(harness.query_all_by_label(text).count(), 1);
}

#[test]
fn a_path_row_error_comes_right_under_the_row_before_the_moved_penssh_line() {
    use penssh_core::other_programs::settings_rows::{RowAction, RowError};
    let mut harness = settings_screen("1.7c");
    let text = "PATH could not be changed: access is denied.";
    change_rows(&mut harness, |view| {
        view.old_path_folders = vec![std::path::PathBuf::from("D:\\Old\\PenSSH\\cli")];
        view.error = Some(RowError {
            action: RowAction::RemoveFromPath,
            text: text.to_owned(),
        });
    });
    let error_top = harness.get_by_label(text).rect().top();
    let line_top = harness
        .get_by_label("PATH still has the folder of a moved PenSSH: D:\\Old\\PenSSH\\cli")
        .rect()
        .top();
    assert!(error_top < line_top, "{error_top} < {line_top}");
}
