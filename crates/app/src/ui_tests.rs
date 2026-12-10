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
use penssh_core::sftp::ConnectionState;
use penssh_core::terminal::SshFound;
use penssh_core::transfer::Direction;
use penssh_core::transfer::conflict::{ClashAnswer, FileExistsQuestion};
use penssh_core::transfer::queue::{RowButton, RowState};

use crate::main_window::about::{self, OpenTarget};
use crate::main_window::quit::{self, BusyWindow, QuitAnswer};
use crate::main_window::{MainAction, MainDialog, MainWindow, Page};
use crate::sftp::explorer_drag::{DragOutcome, Shell};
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

#[test]
fn delete_from_the_toolbar_removes_the_selection_after_confirming() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let before = harness.state().pane_state(true).rows.len();
    harness.get_by_label("Delete").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::Delete));

    // The toolbar button and the dialog button share the label; the dialog's is drawn last.
    let buttons = harness.get_all_by_label("Delete").count();
    assert_eq!(buttons, 2);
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
    harness.get_by_label("Delete").click();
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
        Pos2::new(150.0, 296.0),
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
        Pos2::new(150.0, 188.0),
        PointerButton::Primary,
    );
    assert_eq!(selected(harness.state(), true), vec!["Holiday".to_owned()]);
    // Ctrl held down while clicking the second row.
    harness.event(Event::ModifiersChanged(Modifiers::COMMAND));
    click_at(
        &mut harness,
        Pos2::new(150.0, 215.0),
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
const LOCAL_SELECTED_ROW: Pos2 = Pos2::new(150.0, 296.0);
/// The screen position of the remote row of composer.json (screen 2.1).
const REMOTE_FILE_ROW: Pos2 = Pos2::new(700.0, 350.0);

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
        Pos2::new(800.0, 323.0),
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
        Pos2::new(200.0, 323.0),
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
        Pos2::new(800.0, 323.0),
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
    // The second remote entry (after ".."), still listed (dimmed) on screen 2.5.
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
    click_at(&mut harness, Pos2::new(118.0, 14.0), PointerButton::Primary);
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
fn the_sidebar_switches_pages() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, Pos2::new(60.0, 134.0), PointerButton::Primary);
    assert_eq!(harness.state().page, Page::Keys);
}

#[test]
fn every_design_screen_draws() {
    for screen in [
        "2.1", "2.1b", "2.1c", "2.1d", "2.1e", "2.1f", "2.2", "2.2b", "2.3", "2.3b", "2.4", "2.5",
        "2.5b", "2.6", "2.6b", "2.6c", "2.6d", "2.7", "2.8", "2.9", "2.10",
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
        "1.1", "1.1b", "1.1c", "1.1d", "1.1e", "1.1f", "1.1g", "1.2", "1.2b", "1.2c", "1.2d",
        "1.3", "1.3b", "1.3c", "1.3d", "1.4", "1.4b", "1.5", "1.6", "1.6b",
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
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
    assert_eq!(harness.state().store.profiles().len(), 4);
    assert!(harness.query_by_label("Delete profile").is_none());

    "web-02.example.com".clone_into(&mut harness.state_mut().profile.fields.host);
    "22".clone_into(&mut harness.state_mut().profile.fields.port);
    harness.get_by_label("Save").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);
    let profiles = harness.state().store.profiles();
    assert_eq!(profiles.len(), 5);
    assert_eq!(profiles[4].name, "web-02");
    assert_eq!(
        harness.state().selected.as_deref(),
        Some(profiles[4].id.as_str())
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
    assert_eq!(names, ["shop-staging", "db-backup", "storage"]);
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
    // The fixture agent runs, so ssh is pointed at its pipe.
    assert!(args.contains(&r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev".to_owned()));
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
    harness.state_mut().show_screen("1.3d");
    harness.state_mut().page = Page::Hosts;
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

    // The Keys page's own Unlock dialog (1.3b) leaves the window as it is.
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
fn the_unlock_dialog_sends_the_passphrase_and_wipes_the_field() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.3b");
    harness.run_steps(STEPS);
    harness.state_mut().remember_passphrase = true;
    // The dialog's Unlock, drawn after the page's Unlock buttons.
    harness.get_all_by_label("Unlock").last().unwrap().click();
    harness.run_steps(STEPS);
    let sent = harness.state().agent.sent().to_vec();
    match sent.as_slice() {
        [
            AgentCommand::SubmitPassphrase {
                key,
                passphrase,
                remember,
            },
        ] => {
            assert_eq!(key, "~/.ssh/work_ed25519");
            assert_eq!(passphrase.expose(), "fixture-text");
            assert!(remember);
        }
        other => panic!("unexpected commands {other:?}"),
    }
    assert!(harness.state().passphrase_is_empty());
}

#[test]
fn cancel_closes_the_unlock_dialog() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.3c");
    harness.run_steps(STEPS);
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert!(matches!(
        harness.state().agent.sent(),
        [AgentCommand::CancelPrompt]
    ));
}

#[test]
fn key_buttons_send_commands() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.3");
    harness.run_steps(STEPS);
    harness.get_all_by_label("Lock").next().unwrap().click();
    harness.run_steps(STEPS);
    harness.get_by_label("Unlock").click();
    harness.run_steps(STEPS);
    harness.get_all_by_label("Remove").last().unwrap().click();
    harness.run_steps(STEPS);
    harness.get_by_label("Lock all").click();
    harness.run_steps(STEPS);
    let sent: Vec<String> = harness
        .state()
        .agent
        .sent()
        .iter()
        .map(|command| format!("{command:?}"))
        .collect();
    assert_eq!(
        sent,
        [
            r#"Lock("~/.ssh/servers_ed25519")"#,
            r#"Unlock("~/.ssh/ops_rsa")"#,
            r#"Remove("~/.ssh/ops_rsa")"#,
            "LockAll",
        ]
    );
}

#[test]
fn terminals_skip_the_agent_when_it_does_not_run() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.3d");
    harness.state_mut().page = Page::Hosts;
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
    harness.drag_at(Pos2::new(150.0, 296.0));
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
    harness.drop_at(Pos2::new(800.0, 323.0));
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
