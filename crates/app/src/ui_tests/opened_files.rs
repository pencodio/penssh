// Design screens: 2.1f, 2.2b, 1.1d, 1.1e, 1.1f, 1.1g (opened files and the missing ssh banner).

//! UI tests of opened files (edit and stop, the changed-on-the-server question) and the missing ssh
//! banner with its install button.

use super::main_window::{sftp_screen, terminal_request};
use super::sftp_panes::REMOTE_FILE_ROW;
use super::*;

// ---------------------------------------------------------------- opened files (2.1f, 2.2b)

#[test]
fn enter_on_a_remote_file_opens_it_for_editing_and_stop_ends_it() {
    let mut harness = sftp_window();
    harness.run_steps(STEPS);
    click_at(&mut harness, REMOTE_FILE_ROW, PointerButton::Primary);
    assert_eq!(
        selected(harness.state(), Side::Remote),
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
        BottomTab::Queue,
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
pub(super) fn ssh_window(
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
pub(super) fn run_until(harness: &mut Harness<'_, MainWindow>, done: impl Fn(&MainWindow) -> bool) {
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
