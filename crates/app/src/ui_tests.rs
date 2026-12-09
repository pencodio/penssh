//! Tests that drive the windows the way a user does, with egui_kittest: clicks, keys and drags.

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

use penssh_core::agent::AgentCommand;

use crate::main_window::{MainDialog, MainWindow, Page};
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
        "2.1", "2.1b", "2.1c", "2.1d", "2.1e", "2.2", "2.3", "2.3b", "2.4", "2.5", "2.5b", "2.6",
        "2.6b", "2.6c", "2.7", "2.8", "2.9",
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
