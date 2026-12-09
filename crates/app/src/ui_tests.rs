//! Tests that drive the windows the way a user does, with egui_kittest: clicks, keys and drags.

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use penssh_core::agent::AgentCommand;

use crate::main_window::quit::{self, BusyWindow, QuitAnswer};
use crate::main_window::{MainDialog, MainWindow, Page};
use crate::sftp::queue_view::QueueState;
use crate::sftp::transfer_dialogs::{
    self, CloseAnswer, CloseBusyInfo, EditChangedInfo, EditChoice, FileFacts,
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
        Pos2::new(150.0, 323.0),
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
        Pos2::new(150.0, 191.0),
        PointerButton::Primary,
    );
    assert_eq!(selected(harness.state(), true), vec!["Holiday".to_owned()]);
    // Ctrl held down while clicking the second row.
    harness.event(Event::ModifiersChanged(Modifiers::COMMAND));
    click_at(
        &mut harness,
        Pos2::new(150.0, 224.0),
        PointerButton::Primary,
    );
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    assert_eq!(selected(harness.state(), true).len(), 2);
}

#[test]
fn transfers_are_off_until_the_next_version() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    for label in ["Upload", "Download"] {
        let button = harness.get_by_label(label);
        assert!(button.accesskit_node().is_disabled(), "{label}");
    }
    // Dragging rows to the other pane queues nothing.
    harness.drag_at(Pos2::new(150.0, 323.0));
    harness.run_steps(1);
    for step in 1..=10_u8 {
        harness.hover_at(Pos2::new(150.0 + f32::from(step) * 65.0, 323.0));
        harness.run_steps(1);
    }
    harness.drop_at(Pos2::new(800.0, 323.0));
    harness.run_steps(STEPS);
    assert!(harness.state().queue.is_empty());
    // The menu line is off too.
    click_at(
        &mut harness,
        Pos2::new(150.0, 323.0),
        PointerButton::Secondary,
    );
    let upload = harness.get_by_label("Upload to /var/www/shop");
    assert!(upload.accesskit_node().is_disabled());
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
        Pos2::new(700.0, 313.0),
        PointerButton::Secondary,
    );
    assert!(harness.state().menu_open());
    let rename = harness.get_by_label("Rename");
    assert!(rename.accesskit_node().is_disabled());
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
fn the_sidebar_switches_pages() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, Pos2::new(60.0, 134.0), PointerButton::Primary);
    assert_eq!(harness.state().page, Page::Keys);
}

#[test]
fn every_design_screen_draws() {
    for screen in [
        "2.1", "2.1b", "2.1c", "2.1d", "2.1e", "2.2", "2.2b", "2.3", "2.3b", "2.4", "2.5", "2.5b",
        "2.6", "2.6b", "2.6c", "2.7", "2.8", "2.9", "2.10",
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
        "1.1", "1.1b", "1.1c", "1.2", "1.2b", "1.2c", "1.2d", "1.3", "1.3b", "1.3c", "1.3d", "1.4",
        "1.5",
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
    let launched = &harness.state().launched;
    assert_eq!(launched.len(), 1);
    assert_eq!(launched[0].program, "wt.exe");
    let args = &launched[0].args;
    assert_eq!(args[..4], ["new-tab", "--title", "web-01", "ssh"]);
    assert!(args.contains(&"IdentitiesOnly=yes".to_owned()));
    // The fixture agent runs, so ssh is pointed at its pipe.
    assert!(args.contains(&r"IdentityAgent=\\\\.\\pipe\\penssh-agent-dev".to_owned()));
    assert_eq!(
        args.last().map(String::as_str),
        Some("deploy@web-01.example.com")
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
    harness.run_steps(STEPS);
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

// ---------------------------------------------------------------- the moved Queue tab

#[test]
fn the_queue_tab_shows_the_fixture_rows_and_cancel_removes_one() {
    let mut harness = sftp_screen("2.1b");
    let before = harness.state().queue.len();
    assert_eq!(before, 5);
    // The first Cancel belongs to the first row that is running (the second row).
    harness.get_all_by_label("Cancel").next().unwrap().click();
    harness.run_steps(STEPS);
    let queue = &harness.state().queue;
    assert_eq!(queue.len(), before - 1);
    assert!(
        queue
            .iter()
            .all(|item| item.name != "IMG_20261124_181611.jpg")
    );
}

#[test]
fn retry_failed_and_clear_finished_change_the_queue() {
    let mut harness = sftp_screen("2.1b");
    assert!(
        harness
            .state()
            .queue
            .iter()
            .any(|item| item.state == QueueState::Failed)
    );
    harness.get_by_label("Retry failed").click();
    harness.run_steps(STEPS);
    assert!(
        harness
            .state()
            .queue
            .iter()
            .all(|item| item.state != QueueState::Failed)
    );
    harness.get_by_label("Clear finished").click();
    harness.run_steps(STEPS);
    let queue = &harness.state().queue;
    assert_eq!(queue.len(), 4);
    assert!(queue.iter().all(|item| item.state != QueueState::Done));
}

#[test]
fn the_row_retry_button_puts_one_failed_row_back_to_waiting() {
    let mut harness = sftp_screen("2.1b");
    harness.get_by_label("Retry").click();
    harness.run_steps(STEPS);
    let failed = harness
        .state()
        .queue
        .iter()
        .find(|item| item.name == "IMG_20261124_181744.jpg")
        .expect("the row stays in the queue");
    assert_eq!(failed.state, QueueState::Waiting);
    assert!(failed.note.is_empty());
}

// ---------------------------------------------------------------- the file-exists dialog (2.2)

#[test]
fn the_file_exists_dialog_starts_on_overwrite_if_newer_with_the_box_ticked() {
    let harness = sftp_screen("2.2");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
    assert_eq!(harness.state().conflict_answer(), (1, true));
}

#[test]
fn escape_and_both_buttons_close_the_file_exists_dialog() {
    let mut harness = sftp_screen("2.2");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);

    let mut harness = sftp_screen("2.2");
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);

    let mut harness = sftp_screen("2.2");
    harness.get_by_label("Cancel upload").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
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
