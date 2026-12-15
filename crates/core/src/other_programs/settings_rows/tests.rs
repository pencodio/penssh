//! Unit tests of this module.

use super::{
    CommandPlaces, IncludeRow, PathRow, PathUnavailable, RowAction, RowError, RowsCommand,
    RowsPlaces, SettingsRows,
};
use crate::other_programs::command_copy::{APP_NOTE, ASKPASS, COPY_COMMAND, SOURCE_COMMAND};
use crate::other_programs::user_path::{MemoryEnvironment, PathValue};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A temp user folder with a PenSSH folder (`Apps\PenSSH`) that has the app and both sources.
fn folder() -> Folder {
    let path =
        std::env::temp_dir().join(format!("penssh-test-rows-{}", crate::profiles::new_id(&[])));
    let app_folder = path.join("Apps").join("PenSSH");
    std::fs::create_dir_all(&app_folder).unwrap();
    std::fs::write(app_folder.join("penssh.exe"), b"app").unwrap();
    std::fs::write(app_folder.join(SOURCE_COMMAND), b"command").unwrap();
    std::fs::write(app_folder.join(ASKPASS), b"askpass").unwrap();
    Folder(path)
}

fn app_folder(home: &Folder) -> PathBuf {
    home.0.join("Apps").join("PenSSH")
}

fn places(home: &Folder, environment: Arc<MemoryEnvironment>) -> RowsPlaces {
    let local = home.0.join("AppData").join("Local").join("penssh");
    RowsPlaces {
        home: Some(home.0.clone()),
        generated: Some(local.join("ssh_config")),
        command: Some(CommandPlaces {
            app_exe: app_folder(home).join("penssh.exe"),
            copy_folder: Some(local.join("cli")),
        }),
        environment,
        settings_file: Some(home.0.join("settings.toml")),
    }
}

fn copy_folder(places: &RowsPlaces) -> PathBuf {
    places
        .command
        .as_ref()
        .and_then(|command| command.copy_folder.clone())
        .unwrap()
}

fn path_value(text: &str) -> Option<PathValue> {
    Some(PathValue {
        text: text.to_owned(),
        expand: true,
    })
}

/// Sends a command and waits until the thread has handled it.
fn send_and_wait(rows: &mut SettingsRows, wakes: &AtomicU32, command: RowsCommand) {
    let before = wakes.load(Ordering::SeqCst);
    rows.send(command);
    wait_for_wake(wakes, before, &format!("{command:?}"));
}

fn wait_for_wake(wakes: &AtomicU32, before: u32, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while wakes.load(Ordering::SeqCst) == before {
        assert!(Instant::now() < deadline, "{what} was not handled");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Starts live rows, counts their wake-ups and waits for the start work when there is one.
fn live(places: RowsPlaces) -> (SettingsRows, Arc<AtomicU32>) {
    let start_work = places.command.is_some();
    let wakes = Arc::new(AtomicU32::new(0));
    let counter = wakes.clone();
    let rows = SettingsRows::start(
        places,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    if start_work {
        wait_for_wake(&wakes, 0, "the start work");
    }
    (rows, wakes)
}

#[test]
fn the_rows_check_add_and_remove() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(r"C:\Tools")));
    let places = places(&home, environment.clone());
    let copy = copy_folder(&places);
    let settings_file = places.settings_file.clone().unwrap();
    let (mut rows, wakes) = live(places);
    let view = rows.view();
    assert_eq!(
        view.ssh_config_file,
        Some(home.0.join(".ssh").join("config"))
    );
    assert_eq!(
        view.include_lines.unwrap()[1],
        "Include \"~/AppData/Local/penssh/ssh_config\""
    );
    assert_eq!(view.copy_folder, Some(copy.clone()));
    // The start work checked both rows and, the folder not being on PATH, made nothing.
    assert_eq!(view.include, IncludeRow::NotSetUp { file_exists: false });
    assert_eq!(view.path, PathRow::NotOnPath);
    assert_eq!(view.command_problem, None);
    assert!(!copy.exists());

    send_and_wait(&mut rows, &wakes, RowsCommand::AddInclude);
    let view = rows.view();
    assert_eq!(view.include, IncludeRow::SetUp);
    assert_eq!(view.busy, None);
    assert_eq!(view.error, None);

    // A copy left by a change that did not finish shows on Check.
    let config_copy = home.0.join(".ssh").join("config.penssh-old");
    std::fs::write(&config_copy, "Host web\n").unwrap();
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    assert!(rows.view().old_copy_left);
    std::fs::remove_file(&config_copy).unwrap();
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    assert!(!rows.view().old_copy_left);

    // Add to PATH copies, adds and records.
    send_and_wait(&mut rows, &wakes, RowsCommand::AddToPath);
    let view = rows.view();
    assert_eq!(view.error, None);
    assert_eq!(view.path, PathRow::OnPath);
    assert_eq!(
        environment.path_now().unwrap().text,
        format!(r"C:\Tools;{}", copy.display())
    );
    assert_eq!(std::fs::read(copy.join(COPY_COMMAND)).unwrap(), b"command");
    assert_eq!(std::fs::read(copy.join(ASKPASS)).unwrap(), b"askpass");
    assert!(copy.join(APP_NOTE).is_file());
    assert_eq!(
        crate::settings::read_path_folders(&settings_file),
        std::slice::from_ref(&copy)
    );

    // Remove from PATH removes the entry, the files and the record.
    send_and_wait(&mut rows, &wakes, RowsCommand::RemoveFromPath);
    let view = rows.view();
    assert_eq!(view.error, None);
    assert_eq!(view.path, PathRow::NotOnPath);
    assert_eq!(environment.path_now().unwrap().text, r"C:\Tools");
    assert_eq!(environment.announced_now(), 2);
    assert!(!copy.exists());
    assert!(crate::settings::read_path_folders(&settings_file).is_empty());
}

#[test]
fn a_failed_edit_shows_its_text_until_the_next_command() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment {
        write_error: Some("access is denied".to_owned()),
        ..MemoryEnvironment::default()
    });
    let places = places(&home, environment);
    let copy = copy_folder(&places);
    let (mut rows, wakes) = live(places);
    send_and_wait(&mut rows, &wakes, RowsCommand::AddToPath);
    let view = rows.view();
    assert_eq!(view.path, PathRow::NotOnPath);
    assert_eq!(
        view.error,
        Some(RowError {
            action: RowAction::AddToPath,
            text: "PATH could not be changed: access is denied.".to_owned(),
        })
    );
    // The copy is removed again.
    assert!(!copy.exists());
    send_and_wait(&mut rows, &wakes, RowsCommand::ClearError);
    assert_eq!(rows.view().error, None);
}

#[test]
fn add_fails_with_the_copy_text_when_the_copy_folder_cannot_be_made() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(r"C:\Tools")));
    let places = places(&home, environment.clone());
    let copy = copy_folder(&places);
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, b"a file in its place").unwrap();
    let (mut rows, wakes) = live(places);
    send_and_wait(&mut rows, &wakes, RowsCommand::AddToPath);
    let error = rows.view().error.unwrap();
    assert_eq!(error.action, RowAction::AddToPath);
    assert!(
        error.text.starts_with(super::COPY_FAILED_START),
        "{}",
        error.text
    );
    assert!(error.text.ends_with('.'), "{}", error.text);
    assert_eq!(environment.path_now().unwrap().text, r"C:\Tools");
    assert_eq!(environment.announced_now(), 0);
}

#[test]
fn the_start_work_refreshes_an_outdated_copy_on_path() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::default());
    let places = places(&home, environment.clone());
    let copy = copy_folder(&places);
    *environment.path.lock().unwrap() = path_value(&format!(r"C:\Tools;{}", copy.display()));
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::write(copy.join(COPY_COMMAND), b"older command, longer").unwrap();
    let (rows, _wakes) = live(places);
    let view = rows.view();
    assert_eq!(view.path, PathRow::OnPath);
    assert_eq!(view.command_problem, None);
    assert_eq!(std::fs::read(copy.join(COPY_COMMAND)).unwrap(), b"command");
    assert_eq!(std::fs::read(copy.join(ASKPASS)).unwrap(), b"askpass");
    assert!(copy.join(APP_NOTE).is_file());
    assert_eq!(environment.announced_now(), 0);
}

#[test]
fn a_missing_source_with_the_folder_on_path_is_on_path_with_the_missing_text() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::default());
    let places = places(&home, environment.clone());
    let copy = copy_folder(&places);
    *environment.path.lock().unwrap() = path_value(&copy.display().to_string());
    std::fs::remove_file(app_folder(&home).join(SOURCE_COMMAND)).unwrap();
    let (mut rows, wakes) = live(places);
    let view = rows.view();
    assert_eq!(view.path, PathRow::OnPath);
    assert_eq!(
        view.command_problem.as_deref(),
        Some("penssh-cli.exe is missing next to penssh.exe, so the copy on PATH is old.")
    );
    assert!(!copy.exists());

    // Other commands keep the line; the next Check that finds nothing wrong clears it.
    send_and_wait(&mut rows, &wakes, RowsCommand::ClearError);
    assert!(rows.view().command_problem.is_some());
    std::fs::write(app_folder(&home).join(SOURCE_COMMAND), b"command").unwrap();
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    assert_eq!(rows.view().command_problem, None);
    assert!(copy.join(COPY_COMMAND).is_file());

    // Off PATH, a missing source takes the button away.
    *environment.path.lock().unwrap() = path_value(r"C:\Tools");
    std::fs::remove_file(app_folder(&home).join(ASKPASS)).unwrap();
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    let view = rows.view();
    assert_eq!(
        view.path,
        PathRow::NotAvailable(PathUnavailable::Missing(ASKPASS))
    );
    assert_eq!(view.command_problem, None);
}

#[test]
fn the_start_work_with_the_folder_not_on_path_creates_nothing() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(r"C:\Tools")));
    let places = places(&home, environment.clone());
    let copy = copy_folder(&places);
    let (rows, _wakes) = live(places);
    assert_eq!(rows.view().path, PathRow::NotOnPath);
    assert!(!copy.parent().unwrap().exists());
    assert_eq!(environment.announced_now(), 0);
}

#[test]
fn the_start_work_clears_leftovers_of_a_copy_folder_off_path() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(r"C:\Tools")));
    let places = places(&home, environment.clone());
    let copy = copy_folder(&places);
    // Left by a copy that ran while Remove from PATH took the folder away.
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::write(copy.join("penssh.exe.old"), b"old").unwrap();
    std::fs::write(copy.join("penssh-askpass.exe.1.old"), b"old").unwrap();
    let (rows, _wakes) = live(places.clone());
    assert_eq!(rows.view().path, PathRow::NotOnPath);
    assert!(!copy.exists());
    drop(rows);

    // Another file keeps the folder; nothing is added to it.
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::write(copy.join("penssh.exe.new"), b"new").unwrap();
    std::fs::write(copy.join("notes.txt"), b"mine").unwrap();
    let (_rows, _wakes) = live(places);
    let names: Vec<String> = std::fs::read_dir(&copy)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["notes.txt"]);
    assert_eq!(environment.announced_now(), 0);
}

#[test]
fn the_first_start_after_0_1_0_swaps_the_recorded_cli_folder_for_the_copy_folder() {
    let home = folder();
    let old = PathBuf::from(r"D:\Old\PenSSH\cli");
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(&format!(
        r"C:\Tools;{};E:\Other",
        old.display()
    ))));
    let places = places(&home, environment.clone());
    let copy = copy_folder(&places);
    let settings_file = places.settings_file.clone().unwrap();
    crate::settings::save_path_folders(&settings_file, std::slice::from_ref(&old)).unwrap();
    let (rows, _wakes) = live(places);
    let view = rows.view();
    assert_eq!(view.path, PathRow::OnPath);
    assert!(view.old_path_folders.is_empty());
    assert_eq!(view.command_problem, None);
    assert_eq!(
        environment.path_now().unwrap().text,
        format!(r"C:\Tools;E:\Other;{}", copy.display())
    );
    assert_eq!(environment.announced_now(), 1, "one PATH write");
    assert_eq!(
        crate::settings::read_path_folders(&settings_file),
        std::slice::from_ref(&copy)
    );
    assert_eq!(std::fs::read(copy.join(COPY_COMMAND)).unwrap(), b"command");
}

#[test]
fn a_failed_path_write_in_the_move_keeps_the_old_entry_and_removes_the_copy() {
    let home = folder();
    let old = PathBuf::from(r"D:\Old\PenSSH\cli");
    let text = format!(r"C:\Tools;{}", old.display());
    let environment = Arc::new(MemoryEnvironment {
        path: std::sync::Mutex::new(path_value(&text)),
        write_error: Some("access is denied".to_owned()),
        ..MemoryEnvironment::default()
    });
    let places = places(&home, environment.clone());
    let copy = copy_folder(&places);
    let settings_file = places.settings_file.clone().unwrap();
    crate::settings::save_path_folders(&settings_file, std::slice::from_ref(&old)).unwrap();
    let (rows, _wakes) = live(places);
    let view = rows.view();
    assert_eq!(
        view.command_problem.as_deref(),
        Some("The penssh command could not be moved to PenSSH's data folder: access is denied.")
    );
    assert_eq!(view.path, PathRow::NotOnPath);
    assert_eq!(view.old_path_folders, std::slice::from_ref(&old));
    assert_eq!(environment.path_now().unwrap().text, text);
    assert!(!copy.exists());
    assert_eq!(
        crate::settings::read_path_folders(&settings_file),
        std::slice::from_ref(&old)
    );
}

#[test]
fn a_debug_build_shows_not_available_and_writes_nothing() {
    let home = folder();
    let old = PathBuf::from(r"D:\Old\PenSSH\cli");
    let text = format!(r"C:\Tools;{}", old.display());
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(&text)));
    let mut places = places(&home, environment.clone());
    places.command = None;
    let settings_file = places.settings_file.clone().unwrap();
    // A release PenSSH recorded its folder in the shared settings.toml; one record is stale.
    crate::settings::save_path_folders(&settings_file, &[old, PathBuf::from(r"F:\Gone")]).unwrap();
    let settings_before = std::fs::read_to_string(&settings_file).unwrap();
    let (mut rows, wakes) = live(places);
    let view = rows.view();
    assert_eq!(
        view.path,
        PathRow::NotAvailable(PathUnavailable::DebugBuild)
    );
    assert_eq!(view.copy_folder, None);
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    send_and_wait(&mut rows, &wakes, RowsCommand::AddToPath);
    send_and_wait(&mut rows, &wakes, RowsCommand::RemoveOldFromPath);
    let view = rows.view();
    assert_eq!(
        view.path,
        PathRow::NotAvailable(PathUnavailable::DebugBuild)
    );
    assert!(view.old_path_folders.is_empty());
    assert_eq!(view.error, None);
    assert_eq!(environment.path_now().unwrap().text, text);
    assert_eq!(environment.announced_now(), 0);
    assert_eq!(
        std::fs::read_to_string(&settings_file).unwrap(),
        settings_before
    );
    assert!(!home.0.join("AppData").exists());
}

#[test]
fn no_local_app_data_has_no_path_row_and_no_home_no_ssh_row() {
    let rows = SettingsRows::start(
        RowsPlaces {
            home: None,
            generated: None,
            command: Some(CommandPlaces {
                app_exe: PathBuf::from(r"C:\Apps\PenSSH\penssh.exe"),
                copy_folder: None,
            }),
            environment: Arc::new(MemoryEnvironment::default()),
            settings_file: None,
        },
        Arc::new(|| {}),
    );
    let view = rows.view();
    assert_eq!(view.include, IncludeRow::Unavailable);
    assert_eq!(
        view.path,
        PathRow::NotAvailable(PathUnavailable::NoDataFolder)
    );
    assert_eq!(view.include_lines, None);
}

#[test]
fn a_fixed_handle_keeps_the_commands() {
    let mut rows = SettingsRows::fixed(super::RowsView {
        include: IncludeRow::SetUp,
        path: PathRow::OnPath,
        ..super::RowsView::unavailable()
    });
    rows.send(RowsCommand::RemoveFromPath);
    assert_eq!(rows.sent(), [RowsCommand::RemoveFromPath]);
    assert_eq!(rows.view().path, PathRow::OnPath);
}

#[test]
fn an_old_folder_is_offered_and_removed() {
    let home = folder();
    let old = PathBuf::from(r"D:\Old\PenSSH\cli");
    let manual = PathBuf::from(r"E:\Other\PenSSH\cli");
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(&format!(
        r"C:\Tools;{};{}",
        old.display(),
        manual.display()
    ))));
    let places = places(&home, environment.clone());
    let settings_file = places.settings_file.clone().unwrap();
    let copy = copy_folder(&places);
    // The old folder was recorded when the earlier PenSSH added it; the other one was put on
    // PATH by hand and is never offered. A missing source stops the move at start.
    std::fs::write(&settings_file, "[keys]\nlock_after = \"1h\"\n").unwrap();
    crate::settings::save_path_folders(&settings_file, std::slice::from_ref(&old)).unwrap();
    std::fs::remove_file(app_folder(&home).join(ASKPASS)).unwrap();
    let (mut rows, wakes) = live(places);
    let view = rows.view();
    assert_eq!(
        view.path,
        PathRow::NotAvailable(PathUnavailable::Missing(ASKPASS))
    );
    assert_eq!(view.old_path_folders, std::slice::from_ref(&old));

    // Adding the copy folder records it next to the old one, which is still offered.
    std::fs::write(app_folder(&home).join(ASKPASS), b"askpass").unwrap();
    send_and_wait(&mut rows, &wakes, RowsCommand::AddToPath);
    let view = rows.view();
    assert_eq!(view.path, PathRow::OnPath);
    assert_eq!(view.old_path_folders, std::slice::from_ref(&old));
    assert_eq!(
        crate::settings::read_path_folders(&settings_file),
        [old, copy.clone()]
    );

    // Removing the old folder takes out exactly that entry and forgets it.
    let announced = environment.announced_now();
    send_and_wait(&mut rows, &wakes, RowsCommand::RemoveOldFromPath);
    let view = rows.view();
    assert_eq!(view.error, None);
    assert!(view.old_path_folders.is_empty());
    assert_eq!(view.path, PathRow::OnPath);
    assert_eq!(
        environment.path_now().unwrap().text,
        format!(r"C:\Tools;{};{}", manual.display(), copy.display())
    );
    assert_eq!(environment.announced_now(), announced + 1);
    assert_eq!(crate::settings::read_path_folders(&settings_file), [copy]);

    // Removing the copy folder clears the record; other settings stay.
    send_and_wait(&mut rows, &wakes, RowsCommand::RemoveFromPath);
    assert!(crate::settings::read_path_folders(&settings_file).is_empty());
    let text = std::fs::read_to_string(&settings_file).unwrap();
    assert!(text.contains("lock_after"), "{text}");
}

#[test]
fn a_recorded_folder_taken_off_path_by_hand_is_forgotten_on_check() {
    let home = folder();
    let old = PathBuf::from(r"D:\Old\PenSSH\cli");
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(r"C:\Tools")));
    let places = places(&home, environment);
    let settings_file = places.settings_file.clone().unwrap();
    crate::settings::save_path_folders(&settings_file, std::slice::from_ref(&old)).unwrap();
    let (mut rows, wakes) = live(places);
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    assert!(rows.view().old_path_folders.is_empty());
    assert!(crate::settings::read_path_folders(&settings_file).is_empty());
}

#[test]
fn a_folder_on_path_that_could_not_be_recorded_is_its_own_error() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::with_path(path_value(r"C:\Tools")));
    let places = places(&home, environment);
    // A settings.toml that cannot be read is never overwritten, so the record fails.
    std::fs::write(places.settings_file.as_ref().unwrap(), "= broken").unwrap();
    let (mut rows, wakes) = live(places);
    send_and_wait(&mut rows, &wakes, RowsCommand::AddToPath);
    let view = rows.view();
    assert_eq!(view.path, PathRow::OnPath);
    let error = view.error.unwrap();
    assert_eq!(error.action, RowAction::RecordPathFolder);
    assert!(
        error.text.starts_with(super::RECORD_FAILED_START),
        "{}",
        error.text
    );
    assert!(error.text.contains("could not be read"), "{}", error.text);
}
