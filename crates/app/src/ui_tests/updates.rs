// Design screens: 1.1k, 1.1l, 1.1m, 1.1n, 1.1o, 1.5c, 1.5d, 1.12 to 1.12e (the updater).

//! UI tests of the updater: the Help line, the banners, the Updates dialog's buttons and keys and
//! the question before the restart.

use penssh_core::update::pending::StartBanner;
use penssh_core::update::release::Version;
use penssh_core::update::updater::{
    FailedStep, Unavailable, UpdateBanner, UpdateCommand, UpdateFailure, UpdateState, UpdateView,
    Updater,
};

use super::*;
use crate::main_window::quit::OpenWork;

fn new_version() -> Version {
    Version::parse("9.8.7").expect("a version")
}

fn view(state: UpdateState) -> UpdateView {
    UpdateView {
        state,
        daily_check: true,
        ..UpdateView::not_available(Unavailable::ThisBuild)
    }
}

fn newer() -> UpdateState {
    UpdateState::Newer {
        version: new_version(),
        size: 1000,
    }
}

fn downloading() -> UpdateState {
    UpdateState::Downloading {
        version: new_version(),
        received: 1,
        size: 1000,
    }
}

fn ready() -> UpdateState {
    UpdateState::Ready {
        version: new_version(),
    }
}

fn failed(step: FailedStep) -> UpdateState {
    UpdateState::Failed(UpdateFailure {
        step,
        version: Some(new_version()),
        reason: "A reason.".to_owned(),
    })
}

fn window_with(view: UpdateView) -> Harness<'static, MainWindow> {
    let mut harness = main_window();
    harness.state_mut().updates = Updater::fixed(view);
    harness.run_steps(STEPS);
    harness
}

fn dialog_in(state: UpdateState) -> Harness<'static, MainWindow> {
    let mut harness = window_with(view(state));
    harness.state_mut().open_dialog(MainDialog::Updates);
    harness.run_steps(STEPS);
    harness
}

fn click(harness: &mut Harness<'_, MainWindow>, label: &str) {
    harness.get_by_label(label).click();
    harness.run_steps(STEPS);
}

fn press(harness: &mut Harness<'_, MainWindow>, key: Key) {
    harness.key_press(key);
    harness.run_steps(STEPS);
}

#[test]
fn the_help_line_opens_updates_and_checks_at_once() {
    let mut harness = window_with(view(UpdateState::NothingNewer));
    click(&mut harness, "Help");
    click(&mut harness, "Check for updates…");
    assert_eq!(harness.state().dialog, Some(MainDialog::Updates));
    assert_eq!(harness.state().updates.sent(), [UpdateCommand::Check]);
}

#[test]
fn a_button_of_a_state_sends_its_command_and_the_dialog_stays() {
    let cases = [
        (UpdateState::NothingNewer, "Check now", UpdateCommand::Check),
        (newer(), "Download", UpdateCommand::Download),
        (downloading(), "Cancel", UpdateCommand::Cancel),
        (
            UpdateState::Verifying {
                version: new_version(),
            },
            "Cancel",
            UpdateCommand::Cancel,
        ),
        (failed(FailedStep::Check), "Try again", UpdateCommand::Check),
        (
            failed(FailedStep::Download),
            "Try again",
            UpdateCommand::Download,
        ),
    ];
    for (state, label, command) in cases {
        let mut harness = dialog_in(state);
        click(&mut harness, label);
        assert_eq!(harness.state().updates.sent(), [command], "{label}");
        assert_eq!(harness.state().dialog, Some(MainDialog::Updates), "{label}");
    }
}

#[test]
fn close_later_and_hide_close_the_dialog_and_send_nothing() {
    let cases = [
        (UpdateState::NothingNewer, "Close"),
        (newer(), "Later"),
        (downloading(), "Hide"),
        (ready(), "Later"),
        (failed(FailedStep::Download), "Close"),
        (UpdateState::NotAvailable(Unavailable::NotFromZip), "Close"),
    ];
    for (state, label) in cases {
        let mut harness = dialog_in(state);
        click(&mut harness, label);
        assert_eq!(harness.state().dialog, None, "{label}");
        assert_eq!(harness.state().updates.sent(), [], "{label}");
    }
}

#[test]
fn restart_now_and_the_retry_of_an_install_leave_the_install_to_the_app() {
    for (state, label) in [
        (ready(), "Restart now"),
        (failed(FailedStep::Install), "Try again"),
    ] {
        let mut harness = dialog_in(state);
        click(&mut harness, label);
        assert!(harness.state().restart.clicked, "{label}");
        assert_eq!(harness.state().updates.sent(), [], "{label}");
    }
}

#[test]
fn nothing_can_be_pressed_while_the_files_are_replaced() {
    let mut harness = dialog_in(UpdateState::Installing {
        version: new_version(),
    });
    click(&mut harness, "Installing…");
    click(&mut harness, "Later");
    press(&mut harness, Key::Escape);
    press(&mut harness, Key::Enter);
    assert_eq!(harness.state().dialog, Some(MainDialog::Updates));
    assert!(!harness.state().restart.clicked);
    assert_eq!(harness.state().updates.sent(), []);
}

#[test]
fn enter_takes_the_default_button_and_escape_closes() {
    let mut harness = dialog_in(newer());
    press(&mut harness, Key::Enter);
    assert_eq!(harness.state().updates.sent(), [UpdateCommand::Download]);
    press(&mut harness, Key::Escape);
    assert_eq!(harness.state().dialog, None);

    let mut harness = dialog_in(ready());
    press(&mut harness, Key::Enter);
    assert!(harness.state().restart.clicked);
}

// The harness moves the clock by a quarter of a second for each frame unless it gets the time.
fn step_after(harness: &mut Harness<'_, MainWindow>, seconds: f64, events: Vec<Event>) {
    let now = harness.ctx.input(|input| input.time);
    harness.input_mut().time = Some(now + seconds);
    harness.input_mut().events.extend(events);
    harness.step();
}

fn change_by_itself(harness: &mut Harness<'_, MainWindow>, state: UpdateState) {
    harness.state_mut().updates = Updater::fixed(view(state));
    step_after(harness, 0.01, Vec::new());
}

fn click_events(harness: &Harness<'_, MainWindow>, label: &str) -> Vec<Event> {
    let pos = harness.get_by_label(label).rect().center();
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    vec![Event::PointerMoved(pos), button(true), button(false)]
}

fn enter_events() -> Vec<Event> {
    vec![Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

#[test]
fn a_press_on_hide_does_not_restart_when_the_download_ended_a_moment_before() {
    for by_mouse in [true, false] {
        let mut harness = dialog_in(UpdateState::Verifying {
            version: new_version(),
        });
        change_by_itself(&mut harness, ready());
        // The dialog has another height now and takes its place in the next frame.
        step_after(&mut harness, 0.01, Vec::new());
        let events = if by_mouse {
            click_events(&harness, "Restart now")
        } else {
            enter_events()
        };
        step_after(&mut harness, 0.4, events.clone());
        assert!(!harness.state().restart.clicked);
        assert_eq!(harness.state().dialog, Some(MainDialog::Updates));
        step_after(&mut harness, 0.2, events);
        assert!(harness.state().restart.clicked, "by mouse: {by_mouse}");
    }
}

#[test]
fn a_press_on_close_does_not_download_when_the_check_ended_a_moment_before() {
    for by_mouse in [true, false] {
        let mut harness = dialog_in(UpdateState::Checking);
        change_by_itself(&mut harness, newer());
        // The dialog has another height now and takes its place in the next frame.
        step_after(&mut harness, 0.01, Vec::new());
        let events = if by_mouse {
            click_events(&harness, "Download")
        } else {
            enter_events()
        };
        step_after(&mut harness, 0.4, events.clone());
        assert_eq!(harness.state().updates.sent(), []);
        step_after(&mut harness, 0.2, events);
        assert_eq!(harness.state().updates.sent(), [UpdateCommand::Download]);
    }
}

#[test]
fn escape_closes_the_dialog_also_right_after_a_change() {
    let mut harness = dialog_in(downloading());
    change_by_itself(&mut harness, ready());
    press(&mut harness, Key::Escape);
    assert_eq!(harness.state().dialog, None);
}

#[test]
fn the_enter_that_opens_the_dialog_does_not_download_too() {
    let mut harness = window_with(UpdateView {
        banner: Some(UpdateBanner::Available(new_version())),
        ..view(newer())
    });
    harness.get_by_label("Update…").focus();
    harness.run_steps(STEPS);
    press(&mut harness, Key::Enter);
    assert_eq!(harness.state().dialog, Some(MainDialog::Updates));
    assert_eq!(harness.state().updates.sent(), []);
}

#[test]
fn the_banner_of_a_newer_version_checks_first_when_nothing_was_checked() {
    let mut harness = window_with(UpdateView {
        banner: Some(UpdateBanner::Available(new_version())),
        ..view(UpdateState::Idle)
    });
    click(&mut harness, "Update…");
    assert_eq!(harness.state().dialog, Some(MainDialog::Updates));
    assert_eq!(harness.state().updates.sent(), [UpdateCommand::Check]);
}

#[test]
fn the_banner_of_a_downloaded_update_opens_the_dialog_without_a_check() {
    let mut harness = window_with(UpdateView {
        banner: Some(UpdateBanner::Ready(new_version())),
        ..view(ready())
    });
    click(&mut harness, "Restart…");
    assert_eq!(harness.state().dialog, Some(MainDialog::Updates));
    assert_eq!(harness.state().updates.sent(), []);
    assert!(!harness.state().restart.clicked);
}

#[test]
fn the_x_of_the_update_banner_hides_it() {
    let mut harness = window_with(UpdateView {
        banner: Some(UpdateBanner::Available(new_version())),
        ..view(UpdateState::Idle)
    });
    click(&mut harness, "Dismiss");
    assert_eq!(harness.state().updates.sent(), [UpdateCommand::HideBanner]);
}

#[test]
fn files_an_earlier_undo_left_have_a_banner_of_their_own() {
    let undone = UpdateBanner::LastUpdate(StartBanner::Interrupted {
        from: Version::parse("9.8.0").expect("a version"),
        to: new_version(),
    });
    let cases = [
        (None, 1),
        (Some(UpdateBanner::Available(new_version())), 2),
        (Some(UpdateBanner::Ready(new_version())), 2),
        (Some(undone), 1),
    ];
    for (banner, banners) in cases {
        let is_about_the_last_update = matches!(banner, Some(UpdateBanner::LastUpdate(_)));
        let mut harness = window_with(UpdateView {
            banner,
            stuck: vec!["Could not put LICENSE back.".to_owned()],
            ..view(UpdateState::Idle)
        });
        assert_eq!(harness.get_all_by_label("Dismiss").count(), banners);
        let first = harness.get_all_by_label("Dismiss").next();
        first.expect("a banner").click();
        harness.run_steps(STEPS);
        let hidden = if is_about_the_last_update {
            UpdateCommand::HideBanner
        } else {
            UpdateCommand::HideStuck
        };
        assert_eq!(harness.state().updates.sent(), [hidden]);
    }
}

#[test]
fn the_links_open_the_release_page_of_the_version() {
    let release =
        OpenTarget::Url("https://github.com/pencodio/penssh/releases/tag/v9.8.7".to_owned());
    let undone = StartBanner::Undone {
        from: Version::parse("9.8.0").expect("a version"),
        to: new_version(),
        reason: "A reason.".to_owned(),
    };
    let banners = [
        (StartBanner::Updated { to: new_version() }, "What's new"),
        (undone, "Release page"),
    ];
    for (banner, label) in banners {
        let mut harness = window_with(UpdateView {
            banner: Some(UpdateBanner::LastUpdate(banner)),
            ..view(UpdateState::Idle)
        });
        click(&mut harness, label);
        assert_eq!(
            harness.state().update_links.recorded,
            std::slice::from_ref(&release)
        );
    }
    for (state, label) in [
        (newer(), "What's new on GitHub"),
        (failed(FailedStep::Download), "Release page"),
    ] {
        let mut harness = dialog_in(state);
        click(&mut harness, label);
        assert_eq!(
            harness.state().update_links.recorded,
            std::slice::from_ref(&release)
        );
    }
}

#[test]
fn the_daily_check_box_is_saved_at_once() {
    let mut harness = dialog_in(UpdateState::NothingNewer);
    click(&mut harness, "Check for updates once a day");
    assert_eq!(
        harness.state().updates.sent(),
        [UpdateCommand::SetDaily(false)]
    );
}

#[test]
fn cancel_of_the_restart_question_keeps_the_download_and_restart_confirms() {
    let work = OpenWork::Idle(vec!["web-01".to_owned()]);
    for key_or_button in [Some(Key::Enter), Some(Key::Escape), None] {
        let mut harness = dialog_in(ready());
        harness.state_mut().restart.question = Some(work.clone());
        harness.run_steps(STEPS);
        match key_or_button {
            Some(key) => press(&mut harness, key),
            None => click(&mut harness, "Cancel"),
        }
        assert_eq!(harness.state().restart.question, None);
        assert!(!harness.state().restart.confirmed);
        assert_eq!(harness.state().dialog, Some(MainDialog::Updates));
        assert_eq!(harness.state().updates.sent(), []);
    }
    let mut harness = dialog_in(ready());
    harness.state_mut().restart.question = Some(work);
    harness.run_steps(STEPS);
    click(&mut harness, "Restart");
    assert!(harness.state().restart.confirmed);
}
