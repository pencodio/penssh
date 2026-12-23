//! Unit tests of the app: quitting, window positions and what the SFTP windows hand back.

use super::*;
use crate::main_window::MainDialog;
use penssh_core::update::UpdatePlaces;
use penssh_core::update::pending::Pending;
use penssh_core::update::release::Version;
use penssh_core::update::updater::{Unavailable, UpdateView};
use penssh_core::window_layout::WindowLayout;

#[test]
fn the_fixture_app_saves_no_window_positions() {
    let mut app = PensshApp::with_fixtures();
    assert!(!app.places.saves());
    assert!(app.main_place.is_none());
    // An SFTP window of the fixtures opens where Windows puts it: no monitors are read.
    app.open_sftp(&HostRef::Profile("no-such-profile".to_owned()));
    let opened = app.sftp_windows.first().expect("the window opened");
    assert_eq!(opened.with_place(|place| place.placement().position), None);
    assert_eq!(opened.builder().position, None);
    // Closing everything stores nothing and writes nothing.
    app.store_layouts_on_close();
    assert_eq!(app.places.layout(), WindowLayout::default());
    assert!(app.places.take_save_error().is_none());
}

#[test]
fn a_finished_drag_of_a_column_handle_hands_one_whole_layout_to_save() {
    let mut harness = egui_kittest::Harness::builder()
        .with_size([900.0, 600.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, app: &mut PensshApp| {
                app.main.show(ui);
                app.store_host_columns();
            },
            PensshApp::with_fixtures(),
        );
    harness.run_steps(4);
    // The Name handle of the Profiles card, in the test window.
    let from = egui::pos2(173.0, 148.5);
    let to = egui::pos2(213.0, 148.5);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    harness.event(egui::Event::PointerMoved(from));
    harness.run_steps(1);
    harness.event(button(from, true));
    harness.run_steps(1);
    harness.event(egui::Event::PointerMoved(to));
    harness.run_steps(1);
    assert!(
        harness.state().places.saved_layouts().is_empty(),
        "not while dragging"
    );
    harness.event(button(to, false));
    harness.run_steps(4);
    let places = &harness.state().places;
    assert!(!places.saves(), "the fixture app has no file");
    let saved = places.saved_layouts();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].hosts.name_width, 176.0);
    assert_eq!(saved[0].hosts.login_width, 124.0);
    assert_eq!(saved[0], places.layout());
}

/// A fixture app with one SFTP window per id.
///
/// @param ids the viewports of the windows.
/// @return the app.
fn app_with_windows(ids: &[egui::ViewportId]) -> PensshApp {
    let mut app = PensshApp::with_fixtures();
    for id in ids {
        let place = PlacedWindow::new(app.places.place_sftp(None));
        app.sftp_windows.push(SftpViewport::new(
            *id,
            SftpWindow::with_fixtures("web-01"),
            egui::ViewportBuilder::default(),
            place,
        ));
    }
    app
}

/// The text of the last Log line of an app's SFTP window.
///
/// @param app the app.
/// @param id the window's viewport.
/// @return the text, or None without a line.
fn last_log_line(app: &PensshApp, id: egui::ViewportId) -> Option<String> {
    let open = app.sftp_windows.iter().find(|open| open.id() == id)?;
    open.with_window(|window| {
        window.sync(0.0);
        window.snapshot().log.last().map(|line| line.text.clone())
    })
    .flatten()
}

#[test]
fn a_terminal_report_reaches_only_the_window_that_asked_and_is_dropped_for_a_closed_one() {
    use crate::main_window::folder_terminal::TerminalOrigin;
    use penssh_core::sftp::{Folder, Side};

    let asking = egui::ViewportId::from_hash_of("sftp-asking");
    let other = egui::ViewportId::from_hash_of("sftp-other");
    let closed = egui::ViewportId::from_hash_of("sftp-closed");
    let mut app = app_with_windows(&[asking, other]);
    let before = last_log_line(&app, other);
    let origin = |window| TerminalOrigin {
        window,
        side: Side::Local,
        folder: Folder::local("D:", vec!["Photos".to_owned()]),
        remote_command: None,
    };
    app.main.local_terminal(origin(asking));
    app.deliver_terminal_reports();
    assert_eq!(
        last_log_line(&app, asking).as_deref(),
        Some("Opened a terminal in D:\\Photos")
    );
    assert_eq!(last_log_line(&app, other), before, "the other window");

    // A window that closed meanwhile: its report is dropped, and nothing waits for it.
    app.main.local_terminal(origin(closed));
    app.deliver_terminal_reports();
    assert!(app.main.take_terminal_reports().is_empty());
    assert_eq!(last_log_line(&app, other), before);
}
#[test]
fn quitting_reads_what_a_window_without_frames_still_has_to_do() {
    let mut app = PensshApp::with_fixtures();
    let id = egui::ViewportId::from_hash_of("sftp-quit-test");
    let place = PlacedWindow::new(app.places.place_sftp(None));
    app.sftp_windows.push(SftpViewport::new(
        id,
        SftpWindow::with_fixtures("web-01"),
        egui::ViewportBuilder::default(),
        place,
    ));
    let change_in_core = |app: &PensshApp, running: usize| {
        for open in &app.sftp_windows {
            open.with_window(|window| {
                window.change_core_snapshot(|snapshot| snapshot.busy.running = running);
            });
        }
    };
    // A transfer started while the window was minimized (no frames of its own).
    change_in_core(&app, 1);
    assert_eq!(app.busy_windows(0.0).len(), 1, "the Quit dialog lists it");
    // It finished while the window was minimized.
    change_in_core(&app, 0);
    assert!(
        app.busy_windows(0.0).is_empty(),
        "nothing is left to ask about"
    );
}

/// Runs one frame in which the user chooses File > Quit.
///
/// @param app the app.
/// @return the viewport commands the frame sent to the main window.
fn quit_frame(app: &mut PensshApp) -> Vec<egui::ViewportCommand> {
    let ctx = egui::Context::default();
    let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| app.quit(ctx));
    output.textures_delta.clear();
    output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|viewport| viewport.commands.clone())
        .unwrap_or_default()
}

#[test]
fn quitting_without_sftp_windows_closes_at_once() {
    let mut app = PensshApp::with_fixtures();
    let commands = quit_frame(&mut app);
    assert!(commands.contains(&egui::ViewportCommand::Close));
    assert_eq!(app.main.dialog, None);
    assert!(app.quit_confirmed);
}

#[test]
fn quitting_with_an_sftp_window_open_asks_first() {
    let id = egui::ViewportId::from_hash_of("sftp-open");
    let mut app = app_with_windows(&[id]);
    let commands = quit_frame(&mut app);
    assert!(!commands.contains(&egui::ViewportCommand::Close));
    assert_eq!(app.main.dialog, Some(MainDialog::QuitOpen));
    assert!(!app.quit_confirmed);
    assert_eq!(app.open_window_titles(), vec!["web-01".to_owned()]);

    // With work left, the 1.5 dialog asks instead.
    let mut app = app_with_windows(&[id]);
    for open in &app.sftp_windows {
        open.with_window(|window| {
            window.change_core_snapshot(|snapshot| snapshot.busy.running = 1);
        });
    }
    let commands = quit_frame(&mut app);
    assert!(!commands.contains(&egui::ViewportCommand::Close));
    assert_eq!(app.main.dialog, Some(MainDialog::QuitBusy));
}

fn update_view(state: UpdateState) -> UpdateView {
    UpdateView {
        state,
        ..UpdateView::not_available(Unavailable::ThisBuild)
    }
}

fn new_version() -> Version {
    Version::parse("9.8.7").expect("a version")
}

fn plan() -> RestartPlan {
    let folder = std::path::PathBuf::from(r"C:\no such folder");
    RestartPlan {
        places: UpdatePlaces {
            exe: folder.join("penssh.exe"),
            pending: folder.join("pending.json"),
            check: folder.join("check.json"),
            lock: String::new(),
        },
        pending: Pending {
            from: Version::parse("9.8.0").expect("a version"),
            to: new_version(),
            app_dir: folder,
            watcher_pid: 1,
            failed: None,
            shown: false,
        },
    }
}

fn whole_frame(app: &mut PensshApp, close_requested: bool) -> Vec<egui::ViewportCommand> {
    let ctx = egui::Context::default();
    crate::ui::fonts::install(&ctx);
    let mut input = egui::RawInput::default();
    if close_requested {
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
    }
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| {
        eframe::App::logic(app, ui.ctx(), &mut frame);
        eframe::App::ui(app, ui, &mut frame);
    });
    output.textures_delta.clear();
    output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|viewport| viewport.commands.clone())
        .unwrap_or_default()
}

#[test]
fn closing_is_ignored_while_the_files_are_replaced() {
    let id = egui::ViewportId::from_hash_of("sftp-installing");
    let mut app = app_with_windows(&[id]);
    app.main.updates = Updater::fixed(update_view(UpdateState::Installing {
        version: new_version(),
    }));
    let commands = whole_frame(&mut app, true);
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert_eq!(app.main.dialog, None, "nothing is asked either");
    assert!(!quit_frame(&mut app).contains(&egui::ViewportCommand::Close));
    assert_eq!(app.main.dialog, None);
    app.quit_now(&egui::Context::default());
    assert!(!app.quit_confirmed);
    assert_eq!(app.sftp_windows.len(), 1);
}

#[test]
fn no_sftp_window_opens_once_the_restart_has_nothing_left_to_ask() {
    let target = HostRef::Profile("no-such-profile".to_owned());
    let states = [
        (
            UpdateState::Ready {
                version: new_version(),
            },
            1,
        ),
        (
            UpdateState::Installing {
                version: new_version(),
            },
            0,
        ),
        (UpdateState::Installed(plan()), 0),
    ];
    for (state, windows) in states {
        let mut app = PensshApp::with_fixtures();
        app.main.updates = Updater::fixed(update_view(state.clone()));
        app.open_sftp(&target);
        assert_eq!(app.sftp_windows.len(), windows, "{state:?}");
    }
}

#[test]
fn no_unlocked_key_is_left_for_the_time_main_watches_the_new_version() {
    let engine = Engine::start().expect("an engine");
    let pipe = format!(
        r"\\.\pipe\penssh-test-keys-{}",
        penssh_core::profiles::new_id(&[])
    );
    let mut agent = KeyAgent::start_with_pipe(
        &engine,
        penssh_core::agent::list::LockAfter::default(),
        &pipe,
        None,
        Arc::new(|| {}),
    );
    let key_file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core/src/agent/test_keys/ed25519_plain");
    agent.send(penssh_core::agent::AgentCommand::AddAndUnlock(key_file));
    let held_by_a_leak = agent.keys();
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while held_by_a_leak.unlocked().is_empty() {
        assert!(Instant::now() < deadline, "the key did not unlock");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut app = PensshApp::with_fixtures();
    app.main.agent = agent;
    app._engine = Some(engine);
    eframe::App::on_exit(&mut app, None);
    assert!(app._engine.is_none(), "nothing can unlock a key any more");
    assert!(held_by_a_leak.unlocked().is_empty());
    assert!(matches!(
        app.main.access_sent().as_slice(),
        [penssh_core::other_programs::access::AccessCommand::EndGrants]
    ));
}

#[test]
fn an_installed_update_quits_as_quit_does_and_leaves_the_plan_for_main() {
    let id = egui::ViewportId::from_hash_of("sftp-installed");
    let mut app = app_with_windows(&[id]);
    let slot = app.restart_slot.clone();
    app.main.updates = Updater::fixed(update_view(UpdateState::Ready {
        version: new_version(),
    }));
    assert!(!whole_frame(&mut app, false).contains(&egui::ViewportCommand::Close));
    assert!(!app.quit_confirmed, "a ready update waits for the user");

    app.main.updates = Updater::fixed(update_view(UpdateState::Installed(plan())));
    assert!(whole_frame(&mut app, false).contains(&egui::ViewportCommand::Close));
    assert!(app.quit_confirmed);
    assert!(app.sftp_windows.is_empty());
    assert_eq!(app.main.dialog, None);
    let commands = whole_frame(&mut app, true);
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    drop(app);
    assert_eq!(slot.take(), Some(plan()));
}

#[test]
fn restart_now_asks_first_only_when_sftp_windows_are_open() {
    let restart = |app: &mut PensshApp| {
        app.main.restart.clicked = true;
        whole_frame(app, false);
    };
    let ready = || {
        Updater::fixed(update_view(UpdateState::Ready {
            version: new_version(),
        }))
    };
    let mut app = PensshApp::with_fixtures();
    app.main.updates = ready();
    whole_frame(&mut app, false);
    assert_eq!(app.main.updates.sent(), []);
    restart(&mut app);
    assert_eq!(app.main.updates.sent(), [UpdateCommand::Install]);

    let id = egui::ViewportId::from_hash_of("sftp-restart");
    let mut app = app_with_windows(&[id]);
    app.main.updates = ready();
    restart(&mut app);
    assert_eq!(
        app.main.restart.question,
        Some(OpenWork::Idle(vec!["web-01".to_owned()]))
    );
    assert_eq!(app.main.updates.sent(), []);
    app.main.restart.question = None;
    app.main.restart.confirmed = true;
    whole_frame(&mut app, false);
    assert_eq!(app.main.updates.sent(), [], "the question was cancelled");

    for open in &app.sftp_windows {
        open.with_window(|window| {
            window.change_core_snapshot(|snapshot| snapshot.busy.running = 1);
        });
    }
    restart(&mut app);
    assert!(matches!(app.main.restart.question, Some(OpenWork::Busy(_))));
    app.main.restart.confirmed = true;
    whole_frame(&mut app, false);
    assert_eq!(app.main.updates.sent(), [UpdateCommand::Install]);
    assert_eq!(app.main.restart.question, None);
}

/// Runs one frame of the start and front logic.
///
/// @param app the app.
/// @param ctx the egui context.
/// @return the viewport commands the frame sent to the main window.
fn start_frame(app: &mut PensshApp, ctx: &egui::Context) -> Vec<egui::ViewportCommand> {
    let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| {
        app.follow_start_and_front_requests(ctx);
    });
    // No painter here: the font textures are not uploaded.
    output.textures_delta.clear();
    output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|viewport| viewport.commands.clone())
        .unwrap_or_default()
}

#[test]
fn a_minimized_start_minimizes_in_the_second_frame_unless_penssh_open_came_first() {
    let minimized = egui::ViewportCommand::Minimized(true);

    let mut app = PensshApp::with_fixtures();
    app.minimize_at_start = true;
    let ctx = egui::Context::default();
    assert!(!start_frame(&mut app, &ctx).contains(&minimized));
    assert!(start_frame(&mut app, &ctx).contains(&minimized));
    // Once only.
    assert!(!start_frame(&mut app, &ctx).contains(&minimized));

    // `penssh open` in the first frame: the window is not minimized after it.
    let mut app = PensshApp::with_fixtures();
    app.minimize_at_start = true;
    let ctx = egui::Context::default();
    assert!(!start_frame(&mut app, &ctx).contains(&minimized));
    app.main.front_requested = true;
    assert!(!start_frame(&mut app, &ctx).contains(&minimized));
    assert!(!app.minimize_at_start);
}

#[test]
fn a_window_position_error_waits_for_a_free_banner() {
    let mut app = PensshApp::with_fixtures();
    let profiles = Banner {
        title: "Your profiles could not be read.".to_owned(),
        detail: "profiles.toml: broken.".to_owned(),
    };
    app.main.banner = Some(profiles.clone());
    app.layout_banners
        .push(crate::window_layout::read_error_banner(
            "windows.toml: broken.",
        ));
    app.show_layout_errors();
    assert_eq!(app.main.banner, Some(profiles));
    app.main.banner = None;
    app.show_layout_errors();
    assert_eq!(
        app.main.banner.map(|banner| banner.title),
        Some("Window positions could not be read.".to_owned())
    );
    assert!(app.layout_banners.is_empty());
}
