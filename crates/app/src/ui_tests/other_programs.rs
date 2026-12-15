// Design screens: 1.7c, 1.7d, 1.7e, 1.7f, 1.7g, 1.8, 1.8b, 1.8c, 1.8d, 1.8e, 1.8f, 1.8g, 1.9, 1.11, 1.11b (other programs).

//! UI tests of the programs that use PenSSH: the generated ssh config, the Access requests dialog
//! and its cards.

use super::main_window::{choose_in_file_menu, is_main_off};
use super::opened_files::run_until;
use super::*;

/// Where other programs' files go in a test: a temporary folder with its own pipes.
///
/// @param folder the temporary folder, used as the user folder too.
/// @param config_file the generated config's path.
/// @return the setup.
pub(super) fn other_programs_setup(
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
        copy_folder: None,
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
pub(super) fn access_window(screen: &str) -> Harness<'static, MainWindow> {
    let mut harness = main_window();
    assert!(harness.state_mut().show_screen(screen), "{screen}");
    harness.run_steps(STEPS);
    harness
}

/// Replaces what access control shows, as if core had changed it.
///
/// @param harness the window.
/// @param view the new state.
pub(super) fn set_access_view(harness: &mut Harness<'_, MainWindow>, view: AccessView) {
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
pub(super) fn text_box_copies(ctx: &eframe::egui::Context, id: eframe::egui::Id) -> Vec<String> {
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
pub(super) fn password_window(screen: &str, text: &str) -> Harness<'static, MainWindow> {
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
/// @param screen the screen number: 1.7, 1.7c, 1.7d, 1.7e, 1.7f or 1.7g.
/// @return the harness.
pub(super) fn settings_screen(screen: &str) -> Harness<'static, MainWindow> {
    let mut harness = main_window();
    harness.state_mut().show_screen(screen);
    harness.run_steps(STEPS);
    harness
}

/// Changes what the fixed rows of an open Settings dialog show.
///
/// @param harness the main window.
/// @param change what to change in the rows now shown.
pub(super) fn change_rows(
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
    for screen in ["1.7", "1.7c", "1.7d", "1.7e", "1.7f", "1.7g"] {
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
fn a_path_row_that_is_not_available_has_a_reason_and_no_button() {
    use penssh_core::other_programs::settings_rows::{PathRow, PathUnavailable};
    let mut harness = settings_screen("1.7f");
    for (unavailable, text) in [
        (
            PathUnavailable::Missing("penssh-askpass.exe"),
            "penssh-askpass.exe is missing next to penssh.exe",
        ),
        (
            PathUnavailable::NoDataFolder,
            "Not available: LOCALAPPDATA is not set",
        ),
    ] {
        change_rows(&mut harness, |view| {
            view.path = PathRow::NotAvailable(unavailable);
        });
        assert!(harness.query_by_label(text).is_some(), "{text}");
        assert!(harness.query_by_label("Add to PATH…").is_none());
        assert!(harness.query_by_label("Remove from PATH").is_none());
    }
}

#[test]
fn the_command_line_shows_under_an_on_path_row_that_can_still_be_removed() {
    use penssh_core::other_programs::settings_rows::RowsCommand;
    let mut harness = settings_screen("1.7g");
    let text = "penssh-cli.exe is missing next to penssh.exe, so the copy on PATH is old.";
    assert_eq!(harness.query_all_by_label(text).count(), 1);
    harness.get_by_label("Remove from PATH").click();
    harness.run_steps(STEPS);
    assert_eq!(
        harness.state().settings_rows_sent(),
        &[RowsCommand::RemoveFromPath]
    );
    change_rows(&mut harness, |view| view.command_problem = None);
    assert!(harness.query_by_label(text).is_none());
}

#[test]
fn the_path_confirmation_leaves_the_command_line_to_settings() {
    let mut harness = settings_screen("1.7e");
    change_rows(&mut harness, |view| {
        view.command_problem = Some("The copy on PATH could not be updated: busy.".to_owned());
    });
    assert!(
        harness
            .query_by_label("The copy on PATH could not be updated: busy.")
            .is_none()
    );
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
                "PATH still has the folder of an older PenSSH: D:\\Old\\PenSSH\\cli, E:\\Other\\cli"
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
            .query_all_by_label(
                "PATH still has the folder of an older PenSSH: C:\\Users\\dev\\Apps\\PenSSH\\cli"
            )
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
        .get_by_label("PATH still has the folder of an older PenSSH: D:\\Old\\PenSSH\\cli")
        .rect()
        .top();
    assert!(error_top < line_top, "{error_top} < {line_top}");
}
