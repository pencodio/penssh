// Design screens: 2.2, 2.2b, 2.10, 1.5, 1.5b (the file-exists, changed-on-server, close and quit dialogs).

//! UI tests of the file-exists dialog, the changed-on-the-server dialog and the close and quit
//! dialogs.

use super::main_window::sftp_screen;
use super::permissions::row_y;
use super::sftp_panes::queue_ids;
use super::*;

// ---------------------------------------------------------------- the file-exists dialog (2.2)

/// A file-exists question with a number of other clashes.
///
/// @param direction upload or download.
/// @param others the other clashes of the row.
/// @return the question.
pub(super) fn question(direction: Direction, others: usize) -> FileExistsQuestion {
    let mut question = fixtures::file_exists_question(direction);
    question.others = others;
    question
}

/// The file-exists dialog on its own: the question, the chosen option with the "same for the
/// others" box, and the answer.
pub(super) type FileExistsState = Asking<FileExistsQuestion, (ClashAnswer, bool), FileExistsAnswer>;

/// The file-exists dialog drawn on its own, as the window draws it.
///
/// @param question what it asks about.
/// @return the harness.
pub(super) fn file_exists_harness(
    question: FileExistsQuestion,
) -> Harness<'static, FileExistsState> {
    let state = Asking {
        choice: (question.suggested, question.others > 0),
        info: question,
        answer: None,
    };
    let mut harness = Harness::builder()
        .with_size([1100.0, 640.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut FileExistsState| {
                let id = crate::ui::pen::id("test-file-exists");
                let (choice, same) = &mut state.choice;
                let answer = transfer_dialogs::file_exists_dialog(
                    ui.ctx(),
                    id,
                    &state.info,
                    false,
                    choice,
                    same,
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
fn the_upload_dialog_starts_on_overwrite_if_newer_and_enter_continues() {
    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    assert_eq!(
        harness.state().choice,
        (ClashAnswer::OverwriteIfNewer, true)
    );
    assert_eq!(harness.state().answer, None);
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::Continue));
    assert_eq!(
        harness.state().choice,
        (ClashAnswer::OverwriteIfNewer, true)
    );
}

#[test]
fn escape_and_cancel_upload_cancel_the_row_but_continue_does_not() {
    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::CancelRow));

    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness.get_by_label("Cancel upload").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::CancelRow));

    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::Continue));
}

#[test]
fn the_options_and_the_box_change_what_continue_gives() {
    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness.get_by_label("Skip").click();
    harness.run_steps(STEPS);
    harness
        .get_by_label("Do the same for the other 6 files that already exist")
        .click();
    harness.run_steps(STEPS);
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().choice, (ClashAnswer::Skip, false));
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::Continue));

    let mut harness = file_exists_harness(question(Direction::Upload, 6));
    harness
        .get_by_label("Keep both (upload as IMG_20261124_181744 (1).jpg)")
        .click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().choice.0, ClashAnswer::KeepBoth);
}

#[test]
fn the_download_dialog_says_download() {
    let mut harness = file_exists_harness(question(Direction::Download, 2));
    assert!(harness.query_by_label("Cancel upload").is_none());
    assert!(
        harness
            .query_by_label("Keep both (download as IMG_20261124_181744 (1).jpg)")
            .is_some()
    );
    harness.get_by_label("Cancel download").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::CancelRow));

    let mut harness = file_exists_harness(question(Direction::Download, 2));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().answer, Some(FileExistsAnswer::Continue));
}

#[test]
fn the_box_is_hidden_without_other_clashes_and_singular_for_one() {
    let harness = file_exists_harness(question(Direction::Upload, 0));
    assert!(harness.query_by_label_contains("Do the same").is_none());

    let harness = file_exists_harness(question(Direction::Upload, 1));
    assert!(
        harness
            .query_by_label("Do the same for the other file that already exists")
            .is_some()
    );

    let harness = file_exists_harness(question(Direction::Upload, 6));
    assert!(
        harness
            .query_by_label("Do the same for the other 6 files that already exist")
            .is_some()
    );
}

#[test]
fn the_window_opens_the_dialog_for_the_open_question_with_its_defaults() {
    let harness = sftp_screen("2.2");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
    assert_eq!(
        harness.state().conflict_answer(),
        (ClashAnswer::OverwriteIfNewer, true)
    );
}

#[test]
fn continue_and_enter_answer_the_question_and_keep_the_row() {
    let mut harness = sftp_screen("2.2");
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().file_exists.is_none());
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 4, 5]);

    let mut harness = sftp_screen("2.2");
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(harness.state().snapshot().file_exists.is_none());
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 4, 5]);
}

#[test]
fn escape_and_cancel_upload_cancel_the_row_in_the_queue() {
    let mut harness = sftp_screen("2.2");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    // The question belongs to row 4.
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 5]);

    let mut harness = sftp_screen("2.2");
    harness.get_by_label("Cancel upload").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 5]);
}

#[test]
fn a_download_question_shows_the_download_dialog_in_the_window() {
    let mut harness = sftp_screen("2.1b");
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Download));
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
    assert!(harness.query_by_label("Cancel download").is_some());
    harness.get_by_label("Cancel download").click();
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), [1, 2, 3, 5]);
}

#[test]
fn an_answered_question_that_core_still_shows_does_not_open_the_dialog_again() {
    let mut harness = sftp_screen("2.2");
    harness.get_by_label("Continue").click();
    harness.run_steps(STEPS);
    // Core has not caught up yet: the same question is still in the snapshot.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Upload));
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    // The next question has another serial and opens it.
    harness.state_mut().change_snapshot(|snapshot| {
        let mut next = fixtures::file_exists_question(Direction::Upload);
        next.serial = 2;
        snapshot.file_exists = Some(next);
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
}

// ---------------------------------------------------------------- 2.2b, 2.10 and 1.5

/// The state of a dialog drawn on its own: what it asks about, the option picked and the answer
/// it gave.
pub(super) struct Asking<Info, Choice, Answer> {
    info: Info,
    choice: Choice,
    answer: Option<Answer>,
}

/// Fixture values of screen 2.2b.
///
/// @param deleted true when the file is gone from the server.
/// @return the info.
pub(super) fn changed_info(deleted: bool) -> EditChangedInfo {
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
pub(super) fn edit_changed_harness(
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
pub(super) fn close_busy_harness(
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
pub(super) fn busy_info() -> CloseBusyInfo {
    CloseBusyInfo {
        title: "web-01".to_owned(),
        running: 2,
        waiting: 1,
        editing: vec!["config.php".to_owned()],
        archives: 0,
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
        archives: 0,
    };
    let harness = close_busy_harness(info);
    assert!(harness.query_by_label("Close window").is_some());
}

/// The quit dialog on its own.
///
/// @return the harness.
pub(super) fn quit_harness() -> Harness<'static, Asking<Vec<BusyWindow>, (), QuitAnswer>> {
    let windows = vec![
        BusyWindow {
            title: "web-01".to_owned(),
            transfers: 3,
            editing: 1,
            archives: 0,
        },
        BusyWindow {
            title: "storage".to_owned(),
            transfers: 1,
            editing: 0,
            archives: 0,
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
fn the_open_windows_quit_dialog_makes_cancel_the_default_and_quit_quits() {
    let titles = || vec!["web-01".to_owned(), "storage".to_owned()];
    let mut harness = main_run();
    harness.state_mut().window.ask_quit_open(titles());
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, Some(MainDialog::QuitOpen));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, None);
    assert_eq!(harness.state().action, None);

    harness.state_mut().window.ask_quit_open(titles());
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, None);
    assert_eq!(harness.state().action, None);

    harness.state_mut().window.ask_quit_open(titles());
    harness.run_steps(STEPS);
    harness.get_by_label("Cancel").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, None);
    assert_eq!(harness.state().action, None);

    harness.state_mut().window.ask_quit_open(titles());
    harness.run_steps(STEPS);
    harness.get_by_label("Quit").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, None);
    assert_eq!(harness.state().action, Some(MainAction::QuitNow));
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

// ---------------------------------------------------------------- 2.10 and 1.5 wired

#[test]
fn closing_the_window_with_work_left_opens_the_dialog_instead_of_closing() {
    let mut harness = sftp_window();
    let ctx = harness.ctx.clone();
    // Nothing left: the window closes at once.
    assert!(harness.state_mut().allow_close(&ctx));
    assert_eq!(harness.state().dialog(), None);

    harness.state_mut().show_screen(&ctx, "2.1b");
    harness.run_steps(STEPS);
    assert!(!harness.state_mut().allow_close(&ctx));
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::CloseBusy));
    assert!(!harness.state().close_confirmed());
}

#[test]
fn the_close_dialog_in_the_window_makes_cancel_the_default() {
    let mut harness = sftp_screen("2.10");
    assert_eq!(harness.state().dialog(), Some(SftpDialog::CloseBusy));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(!harness.state().close_confirmed());

    let mut harness = sftp_screen("2.10");
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(!harness.state().close_confirmed());

    let mut harness = sftp_screen("2.10");
    harness.get_all_by_label("Cancel").last().unwrap().click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), None);
    assert!(!harness.state().close_confirmed());
}

#[test]
fn close_window_lets_the_next_close_request_through() {
    let mut harness = sftp_screen("2.10");
    harness.get_by_label("Close window").click();
    harness.run_steps(STEPS);
    assert!(harness.state().close_confirmed());
    assert_eq!(harness.state().dialog(), None);
    let ctx = harness.ctx.clone();
    assert!(harness.state_mut().allow_close(&ctx));
}

#[test]
fn a_dialog_that_opens_during_a_drag_ends_the_drag_without_a_drop() {
    let mut harness = sftp_screen("2.1b");
    let before = queue_ids(harness.state());
    harness.drag_at(Pos2::new(150.0, row_y(4)));
    harness.run_steps(1);
    for step in 1..=10_u8 {
        harness.hover_at(Pos2::new(150.0 + f32::from(step) * 65.0, 323.0));
        harness.run_steps(1);
    }
    assert!(harness.state().drag_active());
    // A file-exists question arrives while the rows are still held over the remote pane.
    harness.state_mut().change_snapshot(|snapshot| {
        snapshot.file_exists = Some(fixtures::file_exists_question(Direction::Upload));
    });
    harness.run_steps(STEPS);
    assert_eq!(harness.state().dialog(), Some(SftpDialog::FileExists));
    assert!(!harness.state().drag_active());
    harness.drop_at(Pos2::new(800.0, row_y(4)));
    harness.run_steps(STEPS);
    assert_eq!(queue_ids(harness.state()), before);
}

#[test]
fn the_window_reports_its_work_for_the_quit_dialog() {
    let mut harness = sftp_window();
    assert!(harness.state().busy_window().is_none());
    let ctx = harness.ctx.clone();
    harness.state_mut().show_screen(&ctx, "2.1f");
    harness.run_steps(STEPS);
    let busy = harness.state().busy_window().expect("work is left");
    assert_eq!(busy.title, "web-01");
    // Two running, one checking; the opened file is not a transfer.
    assert_eq!(busy.transfers, 3);
    assert_eq!(busy.editing, 1);
}

/// The main window and the last action it asked the app for.
pub(super) struct MainRun {
    pub(super) window: MainWindow,
    pub(super) action: Option<MainAction>,
}

/// The main window with the fixtures, keeping what it asks the app to do.
///
/// @return the harness.
pub(super) fn main_run() -> Harness<'static, MainRun> {
    Harness::builder()
        .with_size([900.0, 600.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, state: &mut MainRun| {
                if let Some(action) = state.window.show(ui) {
                    state.action = Some(action);
                }
            },
            MainRun {
                window: MainWindow::with_fixtures(),
                action: None,
            },
        )
}

/// What the app tells the Quit dialog about busy windows.
///
/// @return two windows with work left.
pub(super) fn busy_windows() -> Vec<BusyWindow> {
    vec![
        BusyWindow {
            title: "web-01".to_owned(),
            transfers: 2,
            editing: 1,
            archives: 0,
        },
        BusyWindow {
            title: "storage".to_owned(),
            transfers: 1,
            editing: 0,
            archives: 0,
        },
    ]
}

#[test]
fn the_quit_dialog_asked_by_the_app_makes_cancel_the_default() {
    let mut harness = main_run();
    harness.state_mut().window.ask_quit(busy_windows());
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, Some(MainDialog::QuitBusy));
    harness.key_press(Key::Enter);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, None);
    assert_eq!(harness.state().action, None);

    harness.state_mut().window.ask_quit(busy_windows());
    harness.run_steps(STEPS);
    harness.key_press(Key::Escape);
    harness.run_steps(STEPS);
    assert_eq!(harness.state().window.dialog, None);
    assert_eq!(harness.state().action, None);
}

#[test]
fn quit_in_the_dialog_quits_for_good_and_file_quit_only_asks() {
    let mut harness = main_run();
    harness.state_mut().window.ask_quit(busy_windows());
    harness.run_steps(STEPS);
    harness.get_by_label("Quit").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().action, Some(MainAction::QuitNow));

    // File > Quit asks the app, which decides whether to show the dialog.
    let mut harness = main_run();
    harness.run_steps(STEPS);
    click_at(&mut harness, Pos2::new(24.0, 14.0), PointerButton::Primary);
    harness.get_by_label("Quit").click();
    harness.run_steps(STEPS);
    assert_eq!(harness.state().action, Some(MainAction::Quit));
}
