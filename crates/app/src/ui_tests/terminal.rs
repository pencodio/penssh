// Design screens: 2.1, 2.1d, 2.5, 2.5b, 2.6, 2.6b, 2.6d (the pane terminal buttons and the Open in
// terminal menu line), 1.1c (the error banner of a terminal that did not start).

//! UI tests of milestone 14: the SFTP window without a toolbar terminal button, each pane's
//! terminal button and the menu line with the folder they send, the main window starting those
//! terminals, and the Log lines.

use super::main_window::terminal_request;
use super::opened_files::run_until;
use super::permissions::row_y;
use super::*;
use penssh_core::sftp::Side;
use penssh_core::ssh::LogLevel;
use penssh_core::ssh::plan::HostRef;
use penssh_core::terminal::TerminalKind;

use crate::main_window::folder_terminal::{TerminalOrigin, TerminalReport};
use crate::sftp::window::SftpAction;

/// An SFTP window and the actions it handed to the app, as `PensshApp` takes them.
struct Driven {
    window: SftpWindow,
    actions: Vec<SftpAction>,
}

/// The tooltips of the two pane buttons.
const LOCAL_TIP: &str = "Open Windows Terminal in this folder";
const REMOTE_TIP: &str = "Open an SSH terminal in this folder";

/// An SFTP window with the fixtures that records its actions.
///
/// @param window the window.
/// @return the harness, after a few frames.
fn driven(window: SftpWindow) -> Harness<'static, Driven> {
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut Driven| {
                let action = state.window.show(ui);
                state.actions.extend(action);
            },
            Driven {
                window,
                actions: Vec::new(),
            },
        );
    harness.run_steps(STEPS);
    harness
}

/// The fixture window as on screen 2.1.
///
/// @return the harness.
fn fixture_window() -> Harness<'static, Driven> {
    driven(SftpWindow::with_fixtures("web-01"))
}

/// A window whose panes have not listed yet.
///
/// @return the harness.
fn window_before_listing() -> Harness<'static, Driven> {
    driven(SftpWindow::with_fixtures_changed("web-01", |snapshot| {
        for side in [Side::Local, Side::Remote] {
            let pane = snapshot.pane_mut(side);
            pane.listing = None;
            pane.loading = true;
        }
    }))
}

/// The two terminal buttons, local first.
///
/// @param harness the window.
/// @return the buttons.
fn terminal_buttons<'a>(harness: &'a Harness<'static, Driven>) -> Vec<egui_kittest::Node<'a>> {
    harness.get_all_by_label("Open terminal here").collect()
}

/// Tells whether a pane's terminal button is off.
///
/// @param harness the window.
/// @param side the pane.
/// @return true when it is greyed out.
fn button_is_off(harness: &Harness<'static, Driven>, side: Side) -> bool {
    let index = usize::from(side == Side::Remote);
    terminal_buttons(harness)[index]
        .accesskit_node()
        .is_disabled()
}

/// Hovers a pane's terminal button and tells whether a tooltip with this text shows.
///
/// @param harness the window.
/// @param side the pane.
/// @param tooltip the text.
/// @return true when it shows.
fn shows_tooltip(harness: &mut Harness<'static, Driven>, side: Side, tooltip: &str) -> bool {
    let index = usize::from(side == Side::Remote);
    terminal_buttons(harness)[index].hover();
    harness.run_steps(STEPS * 4);
    harness.query_by_label(tooltip).is_some()
}

/// Clicks a pane's terminal button.
///
/// @param harness the window.
/// @param side the pane.
fn click_terminal_button(harness: &mut Harness<'static, Driven>, side: Side) {
    let index = usize::from(side == Side::Remote);
    terminal_buttons(harness)[index].click();
    harness.run_steps(STEPS);
}

/// The centre of a pane row by name.
///
/// @param harness the window.
/// @param side the pane.
/// @param name the row's name.
/// @return the point to click.
fn row_pos(harness: &Harness<'static, Driven>, side: Side, name: &str) -> Pos2 {
    let index = harness
        .state()
        .window
        .pane_state(side)
        .rows()
        .position(|row| row.name == name)
        .unwrap();
    let x = if side.is_local() { 150.0 } else { 700.0 };
    Pos2::new(x, row_y(u16::try_from(index).unwrap()))
}

/// Right-clicks a row and chooses Open in terminal.
///
/// @param harness the window.
/// @param side the pane.
/// @param name the row's name.
fn choose_on_row(harness: &mut Harness<'static, Driven>, side: Side, name: &str) {
    let pos = row_pos(harness, side, name);
    click_at(harness, pos, PointerButton::Secondary);
    harness.get_by_label("Open in terminal").click();
    harness.run_steps(STEPS);
}

/// The folder a pane shows.
///
/// @param harness the window.
/// @param side the pane.
/// @return the folder.
fn pane_folder(harness: &Harness<'static, Driven>, side: Side) -> Folder {
    harness.state().window.pane_state(side).folder()
}

/// The folder of a row of a pane, as opening it would list it.
///
/// @param harness the window.
/// @param side the pane.
/// @param name the row's name.
/// @return the pane's folder with the name after it.
fn child_folder(harness: &Harness<'static, Driven>, side: Side, name: &str) -> Folder {
    let mut folder = pane_folder(harness, side);
    folder.parts.push(name.to_owned());
    folder
}

/// The remote action the window should send for a folder, with the fixture's login folder.
///
/// @param folder the folder.
/// @return the action.
fn remote_action(folder: Folder) -> SftpAction {
    let remote_command = penssh_core::terminal::remote_command(
        &folder,
        Some(&Folder::from_remote_path("/home/deploy")),
    );
    SftpAction::OpenTerminal {
        target: HostRef::Profile("web-01".to_owned()),
        folder,
        remote_command,
    }
}

#[test]
fn the_window_has_no_open_terminal_button_and_each_pane_has_its_own() {
    let harness = fixture_window();
    assert!(harness.query_by_label("Open terminal").is_none());
    assert_eq!(terminal_buttons(&harness).len(), 2);
}

#[test]
fn the_pane_buttons_have_their_tooltips() {
    let mut harness = fixture_window();
    assert!(shows_tooltip(&mut harness, Side::Local, LOCAL_TIP));
    let mut harness = fixture_window();
    assert!(shows_tooltip(&mut harness, Side::Remote, REMOTE_TIP));
    // The local tooltip names the default terminal of Settings.
    let mut window = SftpWindow::with_fixtures("web-01");
    window.set_terminal(TerminalKind::Pwsh);
    let mut harness = driven(window);
    assert!(shows_tooltip(
        &mut harness,
        Side::Local,
        "Open PowerShell 7 (pwsh) in this folder"
    ));
}

#[test]
fn the_buttons_are_off_before_the_first_listing_with_their_reasons() {
    let mut harness = window_before_listing();
    assert!(button_is_off(&harness, Side::Local));
    assert!(button_is_off(&harness, Side::Remote));
    assert!(shows_tooltip(
        &mut harness,
        Side::Local,
        "The folder is still loading."
    ));
    let mut harness = window_before_listing();
    assert!(shows_tooltip(
        &mut harness,
        Side::Remote,
        "The server folder is still loading."
    ));
    // A click on an off button sends nothing.
    click_terminal_button(&mut harness, Side::Remote);
    assert!(harness.state().actions.is_empty());
}

#[test]
fn a_window_without_a_server_has_the_remote_button_off() {
    let mut window = SftpWindow::with_fixtures("web-01");
    window.forget_target();
    let mut harness = driven(window);
    assert!(!button_is_off(&harness, Side::Local));
    assert!(button_is_off(&harness, Side::Remote));
    click_terminal_button(&mut harness, Side::Remote);
    assert!(harness.state().actions.is_empty());
}

#[test]
fn the_local_button_opens_the_folder_the_pane_shows() {
    let mut harness = fixture_window();
    assert!(!button_is_off(&harness, Side::Local));
    click_terminal_button(&mut harness, Side::Local);
    let folder = pane_folder(&harness, Side::Local);
    assert_eq!(
        harness.state().actions,
        [SftpAction::OpenLocalTerminal { folder }]
    );
}

#[test]
fn the_remote_button_sends_the_target_the_folder_and_the_server_command() {
    let mut harness = fixture_window();
    click_terminal_button(&mut harness, Side::Remote);
    let folder = pane_folder(&harness, Side::Remote);
    assert_eq!(folder.text(), "/var/www/shop");
    let SftpAction::OpenTerminal {
        remote_command,
        folder: sent,
        ..
    } = &harness.state().actions[0]
    else {
        panic!("a remote terminal action expected");
    };
    assert_eq!(sent, &folder);
    assert_eq!(
        remote_command.as_deref(),
        Some("cd '/var/www/shop'; exec $SHELL -l")
    );
    assert_eq!(harness.state().actions.len(), 1);
}

#[test]
fn the_login_folder_gets_no_server_command() {
    let mut harness = fixture_window();
    harness.state_mut().window.change_snapshot(|snapshot| {
        snapshot.remote.home = Some(Folder::from_remote_path("/var/www/shop"));
    });
    harness.run_steps(STEPS);
    click_terminal_button(&mut harness, Side::Remote);
    let SftpAction::OpenTerminal { remote_command, .. } = &harness.state().actions[0] else {
        panic!("a remote terminal action expected");
    };
    assert_eq!(remote_command, &None);
}

#[test]
fn the_remote_button_stays_on_while_disconnected_after_a_listing() {
    for lost in [
        ConnectionState::Disconnected {
            lost_at: "12:41".to_owned(),
            reason: "The connection was reset.".to_owned(),
            attempts: 5,
        },
        ConnectionState::Reconnecting {
            lost_at: "12:41".to_owned(),
            reason: "The connection was reset.".to_owned(),
            attempt: 2,
            attempts: 5,
            next_attempt_at: None,
        },
    ] {
        let mut harness = fixture_window();
        harness
            .state_mut()
            .window
            .change_snapshot(move |snapshot| snapshot.connection = lost);
        harness.run_steps(STEPS);
        assert!(!button_is_off(&harness, Side::Remote));
        click_terminal_button(&mut harness, Side::Remote);
        let folder = pane_folder(&harness, Side::Remote);
        assert_eq!(harness.state().actions, [remote_action(folder)]);
    }
}

#[test]
fn the_menu_line_opens_a_folder_row_a_link_to_a_folder_and_otherwise_the_pane_folder() {
    // A folder row of each pane.
    let mut harness = fixture_window();
    choose_on_row(&mut harness, Side::Local, "Holiday");
    let holiday = child_folder(&harness, Side::Local, "Holiday");
    assert_eq!(
        harness.state().actions,
        [SftpAction::OpenLocalTerminal { folder: holiday }]
    );
    let mut harness = fixture_window();
    choose_on_row(&mut harness, Side::Remote, "html");
    let html = child_folder(&harness, Side::Remote, "html");
    assert_eq!(harness.state().actions, [remote_action(html)]);
    // A link to a folder is opened by its own path.
    let mut harness = fixture_window();
    choose_on_row(&mut harness, Side::Remote, "current");
    let current = child_folder(&harness, Side::Remote, "current");
    assert_eq!(harness.state().actions, [remote_action(current)]);
    // A file row opens the pane's folder.
    let mut harness = fixture_window();
    choose_on_row(&mut harness, Side::Remote, "index.php");
    let shop = pane_folder(&harness, Side::Remote);
    assert_eq!(harness.state().actions, [remote_action(shop)]);
}

/// A point of the remote pane below its rows, once `few_rows` shortened the list.
const EMPTY_SPACE: Pos2 = Pos2::new(700.0, 370.0);

/// Cuts the remote listing to three rows, so the pane has empty space under them.
///
/// @param harness the window.
fn few_rows(harness: &mut Harness<'static, Driven>) {
    harness.state_mut().window.change_snapshot(|snapshot| {
        let Some(listing) = snapshot.remote.listing.as_mut() else {
            return;
        };
        let entries: Vec<_> = listing.entries.iter().take(3).cloned().collect();
        listing.entries = std::sync::Arc::new(entries);
        listing.serial += 1;
    });
    harness.run_steps(STEPS);
}

#[test]
fn the_menu_line_opens_the_pane_folder_for_several_rows_and_empty_space() {
    // Two folders selected: no single folder, so the pane's folder.
    let mut harness = fixture_window();
    let holiday = row_pos(&harness, Side::Local, "Holiday");
    let screenshots = row_pos(&harness, Side::Local, "Screenshots");
    click_at(&mut harness, holiday, PointerButton::Primary);
    harness.event(Event::ModifiersChanged(Modifiers::COMMAND));
    click_at(&mut harness, screenshots, PointerButton::Primary);
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    click_at(&mut harness, holiday, PointerButton::Secondary);
    harness.get_by_label("Open in terminal").click();
    harness.run_steps(STEPS);
    let folder = pane_folder(&harness, Side::Local);
    assert_eq!(
        harness.state().actions,
        [SftpAction::OpenLocalTerminal { folder }]
    );

    // Empty space below the rows of the remote pane (screen 2.6b).
    let mut harness = fixture_window();
    few_rows(&mut harness);
    click_at(&mut harness, EMPTY_SPACE, PointerButton::Secondary);
    harness.get_by_label("Open in terminal").click();
    harness.run_steps(STEPS);
    let shop = pane_folder(&harness, Side::Remote);
    assert_eq!(harness.state().actions, [remote_action(shop)]);
}

#[test]
fn the_menu_line_is_off_with_the_tooltip_of_the_button() {
    let mut window = SftpWindow::with_fixtures("web-01");
    window.forget_target();
    let mut harness = driven(window);
    few_rows(&mut harness);
    click_at(&mut harness, EMPTY_SPACE, PointerButton::Secondary);
    let line = harness.get_by_label("Open in terminal");
    assert!(line.accesskit_node().is_disabled());
    line.hover();
    harness.run_steps(STEPS * 4);
    assert!(
        harness
            .query_by_label("This window has no server to open a terminal for.")
            .is_some()
    );
    harness.get_by_label("Open in terminal").click();
    harness.run_steps(STEPS);
    assert!(harness.state().actions.is_empty());
}

#[test]
fn the_window_writes_the_log_line_of_a_terminal() {
    let origin = |side: Side, folder: Folder| TerminalOrigin {
        window: ViewportId::ROOT,
        side,
        folder,
        remote_command: None,
    };
    let mut harness = fixture_window();
    let reports = [
        (
            Side::Remote,
            Folder::from_remote_path("/var/www/shop"),
            Ok(()),
            LogLevel::Info,
            "Opened an SSH terminal in /var/www/shop",
        ),
        (
            Side::Local,
            Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()]),
            Ok(()),
            LogLevel::Info,
            "Opened a terminal in D:\\Photos\\2026",
        ),
        (
            Side::Local,
            Folder::local("D:", Vec::new()),
            Err(
                "Windows Terminal (wt.exe) was not found. Pick another terminal in Settings."
                    .to_owned(),
            ),
            LogLevel::Error,
            "Could not open a terminal: Windows Terminal (wt.exe) was not found. Pick another terminal in Settings.",
        ),
    ];
    for (side, folder, result, level, text) in reports {
        let report = TerminalReport {
            origin: origin(side, folder),
            result,
        };
        harness.state_mut().window.log_terminal(&report);
        harness.run_steps(STEPS);
        let line = harness
            .state()
            .window
            .snapshot()
            .log
            .last()
            .cloned()
            .unwrap();
        assert_eq!((line.level, line.text.as_str()), (level, text));
    }
}

// ------------------------------------------------------------------ the main window

/// The origin of a remote terminal of the fixture window.
///
/// @return the origin, for `/var/www/shop`.
fn remote_origin() -> TerminalOrigin {
    let folder = Folder::from_remote_path("/var/www/shop");
    TerminalOrigin {
        window: ViewportId::from_hash_of("sftp-terminal-test"),
        side: Side::Remote,
        remote_command: penssh_core::terminal::remote_command(&folder, None),
        folder,
    }
}

/// The id of the first profile of the fixtures.
///
/// @param harness the main window.
/// @return the profile id.
fn first_profile(harness: &Harness<'static, MainWindow>) -> HostRef {
    HostRef::Profile(harness.state().store.profiles()[0].id.clone())
}

#[test]
fn the_remote_terminal_starts_in_the_folder_after_the_passphrase() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let target = first_profile(&harness);
    let origin = remote_origin();
    harness.state_mut().terminal_for(&target, origin.clone());
    harness.run_steps(STEPS);
    // The key is made ready first and nothing starts yet; the folder waits with the request.
    assert!(harness.state().launched.is_empty());
    assert!(harness.state_mut().take_terminal_reports().is_empty());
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
    let args = &harness.state().launched[0].args;
    // The default terminal is Windows Terminal, which reads `;` as its own separator: escaped.
    let command = "cd '/var/www/shop'\\; exec $SHELL -l".to_owned();
    // `-t`, the destination and the command, as one argument each, at the end.
    assert_eq!(
        args[args.len() - 3..],
        ["-t", "deploy@web-01.example.com", command.as_str()]
    );
    let reports = harness.state_mut().take_terminal_reports();
    assert_eq!(
        reports,
        [TerminalReport {
            origin,
            result: Ok(())
        }]
    );
}

#[test]
fn a_cancelled_passphrase_opens_nothing_and_a_failed_key_reports_the_reason() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let target = first_profile(&harness);
    harness.state_mut().terminal_for(&target, remote_origin());
    harness.run_steps(STEPS);
    let id = terminal_request(&harness, "web-01");
    harness
        .state()
        .agent
        .end_fixed_request(id, TerminalOutcome::Cancelled);
    harness.run_steps(STEPS);
    assert!(harness.state().launched.is_empty());
    assert!(harness.state_mut().take_terminal_reports().is_empty());

    let mut harness = main_window();
    harness.run_steps(STEPS);
    let target = first_profile(&harness);
    harness.state_mut().terminal_for(&target, remote_origin());
    harness.run_steps(STEPS);
    let id = terminal_request(&harness, "web-01");
    harness.state().agent.end_fixed_request(
        id,
        TerminalOutcome::Failed("The key file is gone.".to_owned()),
    );
    harness.run_steps(STEPS);
    let reports = harness.state_mut().take_terminal_reports();
    let [report] = reports.as_slice() else {
        panic!("one report expected");
    };
    let reason = report.result.as_ref().unwrap_err();
    assert!(reason.contains("The key file is gone"), "{reason}");
    assert!(harness.state().banner.is_some());
}

#[test]
fn a_config_host_terminal_starts_in_the_folder_too() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let name = harness.state().config.hosts[0].name.clone();
    let origin = remote_origin();
    harness
        .state_mut()
        .terminal_for(&HostRef::ConfigHost(name.clone()), origin);
    run_until(&mut harness, |window| !window.launched.is_empty());
    let args = &harness.state().launched[0].args;
    assert_eq!(
        args[args.len() - 3..],
        ["-t", name.as_str(), "cd '/var/www/shop'\\; exec $SHELL -l"]
    );
    assert_eq!(harness.state_mut().take_terminal_reports().len(), 1);
}

/// A main window whose first config host has the alias of the profile web-01.
///
/// @param includes_profiles whether `~/.ssh/config` includes PenSSH's generated config.
/// @return the harness, after its terminal was asked for.
fn terminal_of_a_host_named_like_a_profile(
    includes_profiles: bool,
) -> Harness<'static, MainWindow> {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let window = harness.state_mut();
    window.config.hosts[0].name = "web-01".to_owned();
    window.config.includes_profiles = includes_profiles;
    window.terminal_for(&HostRef::ConfigHost("web-01".to_owned()), remote_origin());
    harness.run_steps(STEPS);
    harness
}

/// Checks that the one terminal started is `ssh web-01` in the pane's folder.
///
/// @param harness the main window.
fn assert_config_terminal_started(harness: &mut Harness<'static, MainWindow>) {
    run_until(harness, |window| !window.launched.is_empty());
    let args = &harness.state().launched[0].args;
    assert_eq!(
        args[args.len() - 3..],
        ["-t", "web-01", "cd '/var/www/shop'\\; exec $SHELL -l"]
    );
    assert!(!args.contains(&"-i".to_owned()), "{args:?}");
    assert_eq!(
        harness.state_mut().take_terminal_reports(),
        [TerminalReport {
            origin: remote_origin(),
            result: Ok(())
        }]
    );
}

#[test]
fn a_config_host_named_like_a_profile_unlocks_its_key_so_ssh_does_not_load_the_public_file() {
    let mut harness = terminal_of_a_host_named_like_a_profile(true);
    assert!(harness.state().launched.is_empty());
    let id = terminal_request(&harness, "web-01");
    harness.state().agent.end_fixed_request(
        id,
        TerminalOutcome::Ready {
            identity_file: PathBuf::from(r"C:\penssh\public\k.pub"),
        },
    );
    assert_config_terminal_started(&mut harness);
}

#[test]
fn a_config_host_still_opens_when_the_key_of_its_profile_is_gone_as_it_may_have_its_own() {
    let mut harness = terminal_of_a_host_named_like_a_profile(true);
    let id = terminal_request(&harness, "web-01");
    harness.state().agent.end_fixed_request(
        id,
        TerminalOutcome::Failed("The key file is gone.".to_owned()),
    );
    assert_config_terminal_started(&mut harness);
    assert!(harness.state().banner.is_none());
}

#[test]
fn a_cancelled_passphrase_opens_no_terminal_for_a_config_host() {
    let mut harness = terminal_of_a_host_named_like_a_profile(true);
    let id = terminal_request(&harness, "web-01");
    harness
        .state()
        .agent
        .end_fixed_request(id, TerminalOutcome::Cancelled);
    harness.run_steps(STEPS);
    assert!(harness.state().launched.is_empty());
    assert!(harness.state_mut().take_terminal_reports().is_empty());
}

#[test]
fn a_config_without_penssh_hosts_asks_for_no_key_as_ssh_never_sees_the_profile() {
    let mut harness = terminal_of_a_host_named_like_a_profile(false);
    assert_config_terminal_started(&mut harness);
    let asked = harness
        .state()
        .agent
        .sent()
        .iter()
        .any(|command| matches!(command, AgentCommand::UnlockForTerminal(_)));
    assert!(!asked);
}

#[test]
fn the_login_folder_terminal_is_the_plain_terminal_of_the_hosts_page() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let name = harness.state().config.hosts[0].name.clone();
    let mut origin = remote_origin();
    origin.remote_command = None;
    harness
        .state_mut()
        .terminal_for(&HostRef::ConfigHost(name.clone()), origin);
    run_until(&mut harness, |window| !window.launched.is_empty());
    let args = &harness.state().launched[0].args;
    assert!(!args.contains(&"-t".to_owned()), "{args:?}");
    assert_eq!(args.last(), Some(&name));
}

#[test]
fn the_local_terminal_opens_the_default_terminal_in_the_folder() {
    let mut harness = main_window();
    harness.run_steps(STEPS);
    let folder = Folder::local("D:", vec!["Photos".to_owned(), "2026".to_owned()]);
    let origin = TerminalOrigin {
        window: ViewportId::from_hash_of("sftp-terminal-test"),
        side: Side::Local,
        folder,
        remote_command: None,
    };
    harness.state_mut().local_terminal(origin.clone());
    harness.run_steps(STEPS);
    let launched = &harness.state().launched;
    assert_eq!(launched.len(), 1);
    let default = harness.state().default_terminal();
    assert_eq!(launched[0].program, default.program());
    let text = launched[0].args.join(" ");
    assert!(text.contains(r"D:\Photos\2026"), "{text}");
    assert!(text.contains("2026"), "{text}");
    assert_eq!(
        harness.state_mut().take_terminal_reports(),
        [TerminalReport {
            origin,
            result: Ok(())
        }]
    );
}
