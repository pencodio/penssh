// Design screens: 2.6, 2.6b, 2.20, 2.21, 2.21b (Cut, Copy and Paste in the SFTP window).

//! UI tests of milestone 13, steps 3 and 4: the clipboard keys and menu lines, the faded cut
//! rows, the × button of the status bar, the items-already-exist question, and files copied in
//! Explorer. The keys come as winit sends them with egui-winit's clipboard shortcuts off: plain
//! key presses. The rules behind the Paste tooltips and the Windows clipboard are unit-tested in
//! `sftp/clipboard/`.

use super::main_window::sftp_screen;
use super::sftp_panes::{REMOTE_FILE_ROW, is_off, queue_names};
use super::*;

use penssh_core::paste::ClashChoice;

use crate::sftp::clipboard::Clipboard;
use crate::sftp::clipboard::Summary;
use crate::sftp::clipboard::system::MemoryClipboard;

/// The summary of what waits on the clipboard of a window.
///
/// @param count how many items.
/// @param cut true for cut.
/// @param on_server true for server items.
/// @return the summary.
fn waiting(count: usize, cut: bool, on_server: bool) -> Option<Summary> {
    Some(Summary {
        count,
        cut,
        on_server,
    })
}

/// The one selected name of a pane.
///
/// @param harness the window.
/// @param side the pane.
/// @return the name.
fn the_selected(harness: &Harness<'_, SftpWindow>, side: Side) -> String {
    let names = selected(harness.state(), side);
    assert_eq!(names.len(), 1, "one row is selected");
    names[0].clone()
}

#[test]
fn ctrl_c_x_and_v_copy_cut_and_paste_on_the_active_pane() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    assert_eq!(the_selected(&harness, Side::Remote), "composer.json");

    // Ctrl+C copies; nothing is faded for a copy.
    press_keys(&mut harness, Key::C);
    assert_eq!(harness.state().clipboard_summary(), waiting(1, false, true));
    assert!(
        !harness
            .state()
            .pane_state(Side::Remote)
            .is_cut("composer.json")
    );

    // Ctrl+V in the folder the item came from makes a copy under a free name, and the
    // clipboard stays for pasting again.
    press_keys(&mut harness, Key::V);
    let copy = the_selected(&harness, Side::Remote);
    assert_eq!(copy, "composer (1).json");
    assert!(
        queue_names(harness.state()).contains(&"Copy composer.json to /var/www/shop".to_owned())
    );
    assert_eq!(harness.state().clipboard_summary(), waiting(1, false, true));

    // Ctrl+X: the row is faded. Pasting a cut into its own folder does nothing.
    press_keys(&mut harness, Key::X);
    assert_eq!(harness.state().clipboard_summary(), waiting(1, true, true));
    assert!(harness.state().pane_state(Side::Remote).is_cut(&copy));
    let rows = harness.state().pane_state(Side::Remote).row_count();
    let queued = queue_names(harness.state()).len();
    press_keys(&mut harness, Key::V);
    assert_eq!(harness.state().pane_state(Side::Remote).row_count(), rows);
    assert_eq!(queue_names(harness.state()).len(), queued);
    assert!(harness.state().pane_state(Side::Remote).is_cut(&copy));

    // Tab gives the keyboard to the local pane: the cut pastes there as a download, which
    // empties the clipboard and the fading.
    harness.key_press(Key::Tab);
    harness.run_steps(STEPS);
    press_keys(&mut harness, Key::V);
    assert_eq!(harness.state().clipboard_summary(), None);
    assert!(!harness.state().pane_state(Side::Remote).is_cut(&copy));
    assert_eq!(queue_names(harness.state()).last(), Some(&copy));
    assert_eq!(harness.state().bottom_tab(), BottomTab::Queue);
}

/// Presses Ctrl and a key.
///
/// @param harness the window.
/// @param key the key.
fn press_keys(harness: &mut Harness<'_, SftpWindow>, key: Key) {
    harness.key_press_modifiers(Modifiers::COMMAND, key);
    harness.run_steps(STEPS);
}

#[test]
fn the_clipboard_keys_leave_a_box_that_has_the_keyboard_alone() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    let memory = follow_memory_clipboard(&mut harness);
    // The local pane has three photos selected. Ctrl+F gives the filter box the keyboard,
    // where Ctrl+C copies text and Ctrl+V pastes the clipboard's text.
    press_keys(&mut harness, Key::F);
    press_keys(&mut harness, Key::C);
    press_keys(&mut harness, Key::X);
    assert_eq!(harness.state().clipboard_summary(), None);
    memory.copy_text_elsewhere("IMG");
    press_keys(&mut harness, Key::V);
    assert_eq!(harness.state().pane_state(Side::Local).filter, "IMG");
    assert_eq!(harness.state().clipboard_summary(), None);
}

/// Makes the window follow a Windows clipboard in memory, which the test can change as
/// another program would.
///
/// @param harness the window.
/// @return the Windows clipboard.
fn follow_memory_clipboard(harness: &mut Harness<'_, SftpWindow>) -> MemoryClipboard {
    let memory = MemoryClipboard::default();
    let clipboard = Clipboard::with_system(Box::new(memory.clone()));
    harness.state_mut().share_clipboard(clipboard, None);
    harness.run_steps(STEPS);
    memory
}

#[test]
fn ctrl_v_pastes_files_copied_in_explorer_though_the_clipboard_holds_no_text() {
    let mut harness = sftp_window();
    let memory = follow_memory_clipboard(&mut harness);
    // Explorer copies a file: the status bar shows it at the next frame.
    memory.copy_files_elsewhere(&[r"E:\Reports\q3.pdf"], false);
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().clipboard_summary(),
        waiting(1, false, false)
    );

    // Ctrl+V comes as a bare key (no text to paste): the local pane copies the file, and the
    // copy stays on the clipboard.
    let queued = queue_names(harness.state()).len();
    press_keys(&mut harness, Key::V);
    assert_eq!(queue_names(harness.state()).len(), queued + 1);
    assert_eq!(
        harness.state().clipboard_summary(),
        waiting(1, false, false)
    );

    // Explorer cuts another file: Shift+Insert pastes it (a move, without a row in the
    // fixtures), which empties both clipboards and tells Explorer.
    memory.copy_files_elsewhere(&[r"E:\Reports\q4.pdf"], true);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().clipboard_summary(), waiting(1, true, false));
    harness.key_press_modifiers(Modifiers::SHIFT, Key::Insert);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().clipboard_summary(), None);
    assert_eq!(memory.files_now(), None);
    assert_eq!(memory.moved_reports(), 1);
}

#[test]
fn the_row_menu_has_cut_copy_and_paste_and_paste_waits_for_something_copied() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Cut"));
    assert!(!is_off(&harness, "Copy"));
    assert!(is_off(&harness, "Paste"), "nothing to paste yet");

    harness.get_by_label("Copy").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().clipboard_summary(), waiting(1, false, true));
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Secondary);
    assert!(!is_off(&harness, "Paste"));
    harness.get_by_label("Paste").click();
    harness.run_steps(STEPS);
    assert_eq!(
        the_selected(&harness, Side::Remote),
        "composer (1).json",
        "the menu pastes into the pane's folder as Ctrl+V does"
    );

    // The empty-space menu has the line too (screen 2.6b).
    let empty = sftp_screen("2.6b");
    assert!(is_off(&empty, "Paste"));
}

#[test]
fn the_status_bar_clear_button_empties_the_clipboard_and_the_fading() {
    let mut harness = sftp_screen("2.21");
    assert_eq!(harness.state().clipboard_summary(), waiting(2, true, true));
    assert!(harness.state().pane_state(Side::Remote).is_cut("index.php"));
    harness.get_by_label("Clear the clipboard").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().clipboard_summary(), None);
    assert!(!harness.state().pane_state(Side::Remote).is_cut("index.php"));
}

#[test]
fn the_exists_question_keeps_both_by_default_and_escape_pastes_nothing() {
    let mut harness = sftp_screen("2.20");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::PasteClash));
    assert_eq!(harness.state().paste_choice(), Some(ClashChoice::KeepBoth));
    let queued = queue_names(harness.state()).len();
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(queue_names(harness.state()).len(), queued);
    assert_eq!(harness.state().clipboard_summary(), waiting(3, false, true));

    // Enter is Paste, the default button: the paste is sent.
    let mut harness = sftp_screen("2.20");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert_eq!(queue_names(harness.state()).len(), queued + 1);
}
