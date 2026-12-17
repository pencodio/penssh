// Design screens: 1.1j (the right-click menu of a profile row), 1.2c (Delete…).

//! UI tests of the right-click menu of a profile row of the Hosts page: the lines and their
//! order, the selection, and what each line asks for.

use super::*;
use eframe::egui::OutputCommand;
use penssh_core::ssh::plan::HostRef;

use super::dialogs::main_run;
use super::main_window::terminal_request;

// In the 900 x 600 test window the first profile row is centred at y = 181 and the rows are 37
// apart (see `host_columns.rs`): shop-staging 218, db-backup 255, storage 292, web-02 329. The
// first row of the config card is centred at y = 440.
const SECOND_ROW: Pos2 = Pos2::new(100.0, 218.0);
const WEB_02_ROW: Pos2 = Pos2::new(100.0, 329.0);
const CONFIG_ROW: Pos2 = Pos2::new(100.0, 440.0);

/// Every line of the menu, in order.
const LINES: [&str; 9] = [
    "Open terminal",
    "Open SFTP",
    "Edit…",
    "Duplicate",
    "Move up",
    "Move down",
    "Copy ssh command",
    "Copy address",
    "Delete…",
];

/// Clicks a line of the open menu and collects what the next frames copy to the clipboard.
///
/// @param harness the window.
/// @param label the line.
/// @return the texts copied, in order.
fn click_line_and_collect_copies<State>(
    harness: &mut Harness<'_, State>,
    label: &str,
) -> Vec<String> {
    harness.get_by_label(label).click();
    let mut copied = Vec::new();
    for _ in 0..STEPS {
        harness.run_steps(1);
        for command in &harness.output().platform_output.commands {
            if let OutputCommand::CopyText(text) = command {
                copied.push(text.clone());
            }
        }
    }
    copied
}

#[test]
fn right_click_opens_the_menu_with_its_lines_in_order_and_selects_the_row() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Open SFTP").is_none());
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    let tops: Vec<f32> = LINES
        .iter()
        .map(|label| harness.get_by_label(label).rect().top())
        .collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "lines out of order: {tops:?}"
    );
    let second = harness.state().store.profiles()[1].id.clone();
    assert_eq!(harness.state().selected.as_ref(), Some(&second));
    // Escape closes it without doing anything.
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("Open SFTP").is_none());
    assert_eq!(harness.state().dialog, None);
}

#[test]
fn right_click_on_a_row_button_opens_the_menu_too() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let terminal = harness.get_all_by_label("Terminal").nth(1).unwrap().rect();
    click_at(&mut harness, terminal.center(), PointerButton::Secondary);
    assert!(harness.query_by_label("Open SFTP").is_some());
    assert!(harness.state().launched.is_empty());
}

#[test]
fn the_config_card_has_no_menu() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, CONFIG_ROW, PointerButton::Secondary);
    assert!(harness.query_by_label("Open SFTP").is_none());
}

#[test]
fn open_terminal_does_what_the_terminal_button_does() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    click_at(
        &mut harness,
        Pos2::new(100.0, SECOND_ROW.y - 37.0),
        PointerButton::Secondary,
    );
    harness.get_by_label("Open terminal").click();
    harness.run_steps(STEPS);
    // The agent runs, so the key is made ready first.
    terminal_request(&harness, "web-01");
}

#[test]
fn open_sftp_asks_the_app_for_a_window() {
    let mut harness = main_run();
    harness.run_steps(STEPS);
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    harness.get_by_label("Open SFTP").click();
    harness.run_steps(STEPS);
    let id = harness.state().window.store.profiles()[1].id.clone();
    assert_eq!(
        harness.state().action,
        Some(MainAction::OpenSftp(HostRef::Profile(id)))
    );
}

#[test]
fn open_sftp_on_a_profile_without_a_key_opens_edit_profile() {
    let mut harness = main_run();
    harness.run_steps(STEPS);
    click_at(&mut harness, WEB_02_ROW, PointerButton::Secondary);
    harness.get_by_label("Open SFTP").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().action, None);
    assert_eq!(harness.state().window.dialog, Some(MainDialog::Profile));
}

#[test]
fn edit_opens_edit_profile() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    harness.get_by_label("Edit…").click();
    harness.run_steps(STEPS);
    let second = harness.state().store.profiles()[1].id.clone();
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
    assert_eq!(harness.state().profile.editing.as_ref(), Some(&second));
}

#[test]
fn duplicate_opens_new_profile_filled_with_a_copy_and_saves_nothing() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let count = harness.state().store.profiles().len();
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    harness.get_by_label("Duplicate").click();
    harness.run_steps(STEPS);
    let state = harness.state();
    assert_eq!(state.dialog, Some(MainDialog::Profile));
    assert_eq!(state.profile.editing, None);
    let fields = &state.profile.fields;
    assert_eq!(fields.name, "shop-staging copy");
    assert_eq!(fields.host, "staging.shop.example.com");
    assert_eq!(fields.port, "2222");
    assert_eq!(fields.user, "deploy");
    assert_eq!(fields.key_file, state.store.profiles()[1].key_file);
    assert!(!fields.key_file.is_empty());
    assert!(!state.profile.password_saved);
    assert_eq!(state.store.profiles().len(), count);
}

#[test]
fn copy_ssh_command_puts_ssh_and_the_alias_on_the_clipboard() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    let copied = click_line_and_collect_copies(&mut harness, "Copy ssh command");
    assert_eq!(copied, ["ssh shop-staging"]);
    assert!(harness.query_by_label("Open SFTP").is_none());
}

#[test]
fn copy_ssh_command_is_off_for_a_profile_the_generated_config_leaves_out() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    // web-02 is a key profile without a key file.
    click_at(&mut harness, WEB_02_ROW, PointerButton::Secondary);
    assert!(
        harness
            .get_by_label("Copy ssh command")
            .accesskit_node()
            .is_disabled()
    );
    assert!(
        !harness
            .get_by_label("Copy address")
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn copy_address_puts_the_rows_address_on_the_clipboard() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    let copied = click_line_and_collect_copies(&mut harness, "Copy address");
    assert_eq!(copied, ["deploy@staging.shop.example.com:2222"]);
}

#[test]
fn delete_asks_first_and_cancel_closes_the_dialog() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let count = harness.state().store.profiles().len();
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    harness.get_by_label("Delete…").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::DeleteProfile));
    assert_eq!(harness.state().store.profiles().len(), count);
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    // No Edit profile under it to go back to.
    assert_eq!(harness.state().dialog, None);
    assert_eq!(harness.state().store.profiles().len(), count);
}

#[test]
fn delete_removes_the_profile_after_the_confirmation() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let count = harness.state().store.profiles().len();
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    harness.get_by_label("Delete…").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Delete").click();
    harness.run_steps(STEPS);
    let names: Vec<String> = harness
        .state()
        .store
        .profiles()
        .iter()
        .map(|profile| profile.name.clone())
        .collect();
    assert_eq!(names.len(), count - 1);
    assert!(!names.contains(&"shop-staging".to_owned()), "{names:?}");
    assert_eq!(harness.state().dialog, None);
}

/// The profile names in saved order.
fn names(harness: &Harness<'_, MainWindow>) -> Vec<String> {
    harness
        .state()
        .store
        .profiles()
        .iter()
        .map(|profile| profile.name.clone())
        .collect()
}

#[test]
fn move_up_and_down_reorder_the_rows_and_keep_the_selection() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let second = harness.state().store.profiles()[1].id.clone();
    click_at(&mut harness, SECOND_ROW, PointerButton::Secondary);
    harness.get_by_label("Move up").click();
    harness.run_steps(STEPS);
    assert_eq!(names(&harness)[..2], ["shop-staging", "web-01"]);
    assert_eq!(harness.state().selected.as_ref(), Some(&second));
    // The row is now first, so Move up is off and Move down moves it back.
    click_at(
        &mut harness,
        Pos2::new(100.0, SECOND_ROW.y - 37.0),
        PointerButton::Secondary,
    );
    assert!(
        harness
            .get_by_label("Move up")
            .accesskit_node()
            .is_disabled()
    );
    harness.get_by_label("Move down").click();
    harness.run_steps(STEPS);
    assert_eq!(names(&harness)[..2], ["web-01", "shop-staging"]);
    assert_eq!(harness.state().selected.as_ref(), Some(&second));
}

#[test]
fn move_down_is_off_on_the_last_profile() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, WEB_02_ROW, PointerButton::Secondary);
    assert!(
        harness
            .get_by_label("Move down")
            .accesskit_node()
            .is_disabled()
    );
    assert!(
        !harness
            .get_by_label("Move up")
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn both_move_lines_are_off_while_the_search_has_text() {
    let mut harness = main_window();
    harness.state_mut().search = "s".to_owned();
    harness.run_steps(STEPS);
    // shop-staging is the first match.
    click_at(
        &mut harness,
        Pos2::new(100.0, 181.0),
        PointerButton::Secondary,
    );
    for label in ["Move up", "Move down"] {
        assert!(harness.get_by_label(label).accesskit_node().is_disabled());
    }
    let before = names(&harness);
    harness.get_by_label("Move down").click();
    harness.run_steps(STEPS);
    assert_eq!(names(&harness), before);
}
