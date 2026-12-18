// Design screens: 1.1, 1.1b, 1.1h, 1.2b, 1.2c, 1.2d, 1.2e, 1.2f, 1.4, 1.4b, 1.6, 1.7 (the main window).

//! UI tests of the main window: the host search, the Help menu and About, the profile dialogs,
//! the terminal requests, the settings, the key field and the unfinished-transfers note.

use super::dialogs::main_run;
use super::opened_files::run_until;
use super::*;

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
        "2.1", "2.1b", "2.1c", "2.1d", "2.1e", "2.1f", "2.1g", "2.1h", "2.1i", "2.2", "2.2b",
        "2.3", "2.3b", "2.4", "2.5", "2.5b", "2.6", "2.6b", "2.6c", "2.6d", "2.7", "2.8", "2.9",
        "2.10", "2.11", "2.12", "2.12b", "2.12c",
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
        "1.1", "1.1b", "1.1c", "1.1d", "1.1e", "1.1f", "1.1g", "1.1h", "1.1j", "1.2", "1.2b",
        "1.2c", "1.2d", "1.2e", "1.2f", "1.4", "1.4b", "1.5", "1.5b", "1.6", "1.6b", "1.7", "1.7b",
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
fn the_saved_password_shows_once_credential_manager_answers() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2d");
    harness.run_steps(STEPS);
    let id = harness.state().profile.editing.clone().unwrap();
    harness.state_mut().profile.password_saved = false;
    let (sender, answer) = std::sync::mpsc::channel();
    harness.state_mut().set_password_check(&id, answer);
    harness.run_steps(STEPS);
    assert!(!harness.state().profile.password_saved, "no answer yet");
    sender.send(true).unwrap();
    harness.run_steps(STEPS);
    assert!(harness.state().profile.password_saved);

    // An answer for a profile the dialog no longer shows changes nothing.
    harness.state_mut().profile.password_saved = false;
    let (sender, answer) = std::sync::mpsc::channel();
    harness
        .state_mut()
        .set_password_check("another-profile", answer);
    sender.send(true).unwrap();
    harness.run_steps(STEPS);
    assert!(!harness.state().profile.password_saved);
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

#[test]
fn terminal_on_a_profile_follows_the_settings_default() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    harness.state_mut().show_screen("1.7");
    harness.run_steps(STEPS);
    harness.get_by_label("Windows Terminal").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Windows PowerShell").click();
    harness.run_steps(STEPS);
    harness.get_by_label("Save").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, None);

    harness.get_all_by_label("Terminal").next().unwrap().click();
    harness.run_steps(STEPS);
    let id = terminal_request(&harness, "web-01");
    harness.state().agent.end_fixed_request(
        id,
        TerminalOutcome::Ready {
            identity_file: PathBuf::from(
                r"C:\Users\dev\AppData\Local\penssh\public\q3Vt-R0h_N6l.pub",
            ),
        },
    );
    run_until(&mut harness, |window| !window.launched.is_empty());
    assert_eq!(harness.state().launched[0].program, "powershell.exe");
}

/// The one terminal request sent to the fixture agent.
///
/// @param harness the main window.
/// @param profile the profile name it must be for.
/// @return the request id.
pub(super) fn terminal_request(harness: &Harness<'static, MainWindow>, profile: &str) -> u64 {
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
    assert!(
        harness
            .state()
            .agent
            .snapshot()
            .prompt
            .as_ref()
            .unwrap()
            .wrong
    );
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
pub(super) fn sftp_screen(screen: &str) -> Harness<'static, SftpWindow> {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().show_screen(&ctx, screen));
    harness.run_steps(STEPS);
    harness
}

// ------------------------------------------------------------------ milestone 10: main window

/// A folder under the temp folder with key files and settings, removed when dropped.
pub(super) struct KeyFolder(PathBuf);

impl KeyFolder {
    /// Makes an empty folder.
    ///
    /// @param name what the folder is for.
    /// @return the folder.
    pub(super) fn new(name: &str) -> KeyFolder {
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
    pub(super) fn file(&self, name: &str, text: &str) -> PathBuf {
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
pub(super) const PLAIN_KEY: &str = include_str!("../../../core/src/agent/test_keys/ed25519_plain");

/// A line as `ssh-keygen` writes it into a `.pub` file.
pub(super) const PUBLIC_KEY_LINE: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIIjSdPufz0NGMqZ0YBjmvrAVhI5BtPWJUGkqzbiygmMp test";

/// Opens the File menu and clicks a line.
///
/// @param harness the main window.
/// @param line the text of the line.
pub(super) fn choose_in_file_menu(harness: &mut Harness<'_, MainWindow>, line: &str) {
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
    // Settings (gear and text) is the rightmost toolbar control.
    let settings = harness.get_by_label("Settings").rect();
    assert!(settings.width() > 60.0, "{settings:?}");
    assert!(settings.max.x > 870.0, "{settings:?}");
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
    // The profile dialog has no Terminal field: the Settings default is the only choice.
    // The host cards behind it keep their Terminal buttons, so the count must not grow.
    let before = harness.get_all_by_label("Terminal").count();
    harness.get_by_label("New profile").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog, Some(MainDialog::Profile));
    assert_eq!(harness.get_all_by_label("Terminal").count(), before);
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

// ---------------------------------------------------------------- 1.1h

/// The hosts with unfinished transfers, as screen 1.1h names them.
///
/// @return the fixture hosts.
pub(super) fn left_hosts() -> Vec<penssh_core::transfer::journal::LeftOver> {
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
pub(super) fn is_main_off(harness: &Harness<'_, MainWindow>, label: &str) -> bool {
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

#[test]
fn the_name_hint_follows_the_typed_name_and_is_left_out_while_it_is_empty() {
    let mut harness = main_window();
    harness.state_mut().show_screen("1.2b");
    harness.state_mut().profile.fields.name.clear();
    harness.run_steps(STEPS);
    assert!(
        harness
            .query_by_label_contains("Other programs: ssh")
            .is_none()
    );
    "Zeta box".clone_into(&mut harness.state_mut().profile.fields.name);
    harness.run_steps(STEPS);
    assert!(
        harness
            .query_by_label_contains("Other programs: ssh")
            .is_some()
    );
    assert!(harness.query_by_label("zeta-box").is_some());
    // An earlier profile has the alias already: the hint shows the number ssh will get.
    "WEB-02!".clone_into(&mut harness.state_mut().profile.fields.name);
    harness.run_steps(STEPS);
    assert!(harness.query_by_label("web-02-2").is_some());
    // A very long name shortens the alias, never the "Other programs: ssh" text before it.
    "long-name-"
        .repeat(12)
        .clone_into(&mut harness.state_mut().profile.fields.name);
    harness.run_steps(STEPS);
    let prefix = harness.get_by_label_contains("Other programs: ssh").rect();
    assert!(
        prefix.width() > 100.0,
        "the prefix was cut to {}",
        prefix.width()
    );
}
