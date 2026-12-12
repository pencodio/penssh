//! Unit tests of this module.

use super::{IncludeRow, PathRow, RowAction, RowError, RowsCommand, RowsPlaces, SettingsRows};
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

fn folder() -> Folder {
    let path =
        std::env::temp_dir().join(format!("penssh-test-rows-{}", crate::profiles::new_id(&[])));
    std::fs::create_dir_all(&path).unwrap();
    Folder(path)
}

fn places(home: &Folder, environment: Arc<MemoryEnvironment>) -> RowsPlaces {
    RowsPlaces {
        home: Some(home.0.clone()),
        generated: Some(
            home.0
                .join("AppData")
                .join("Local")
                .join("penssh")
                .join("ssh_config"),
        ),
        cli_folder: Some(home.0.join("Apps").join("PenSSH").join("cli")),
        environment,
        settings_file: Some(home.0.join("settings.toml")),
    }
}

/// Sends a command and waits until the thread has handled it.
fn send_and_wait(rows: &mut SettingsRows, wakes: &AtomicU32, command: RowsCommand) {
    let before = wakes.load(Ordering::SeqCst);
    rows.send(command);
    let deadline = Instant::now() + Duration::from_secs(10);
    while wakes.load(Ordering::SeqCst) == before {
        assert!(Instant::now() < deadline, "{command:?} was not handled");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_rows_check_add_and_remove() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::with_path(Some(PathValue {
        text: r"C:\Tools".to_owned(),
        expand: true,
    })));
    let places = places(&home, environment.clone());
    let cli = places.cli_folder.clone().unwrap();
    let wakes = Arc::new(AtomicU32::new(0));
    let counter = wakes.clone();
    let mut rows = SettingsRows::start(
        places,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let view = rows.view();
    assert_eq!(view.include, IncludeRow::Checking);
    assert_eq!(view.path, PathRow::Checking);
    assert_eq!(
        view.ssh_config_file,
        Some(home.0.join(".ssh").join("config"))
    );
    assert_eq!(
        view.include_lines.unwrap()[1],
        "Include \"~/AppData/Local/penssh/ssh_config\""
    );
    assert_eq!(view.cli_folder, Some(cli.clone()));

    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    let view = rows.view();
    assert_eq!(view.include, IncludeRow::NotSetUp { file_exists: false });
    assert_eq!(view.path, PathRow::NotOnPath);
    assert!(!view.old_copy_left);

    send_and_wait(&mut rows, &wakes, RowsCommand::AddInclude);
    let view = rows.view();
    assert_eq!(view.include, IncludeRow::SetUp);
    assert_eq!(view.busy, None);
    assert_eq!(view.error, None);

    // A copy left by a change that did not finish shows on Check.
    let copy = home.0.join(".ssh").join("config.penssh-old");
    std::fs::write(&copy, "Host web\n").unwrap();
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    assert!(rows.view().old_copy_left);
    std::fs::remove_file(&copy).unwrap();
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    assert!(!rows.view().old_copy_left);

    send_and_wait(&mut rows, &wakes, RowsCommand::AddToPath);
    assert_eq!(rows.view().path, PathRow::OnPath);
    assert_eq!(
        environment.path_now().unwrap().text,
        format!(r"C:\Tools;{}", cli.display())
    );
    send_and_wait(&mut rows, &wakes, RowsCommand::RemoveFromPath);
    assert_eq!(rows.view().path, PathRow::NotOnPath);
    assert_eq!(environment.path_now().unwrap().text, r"C:\Tools");
    assert_eq!(environment.announced_now(), 2);
}

#[test]
fn a_failed_edit_shows_its_text_until_the_next_command() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment {
        write_error: Some("access is denied".to_owned()),
        ..MemoryEnvironment::default()
    });
    let wakes = Arc::new(AtomicU32::new(0));
    let counter = wakes.clone();
    let mut rows = SettingsRows::start(
        places(&home, environment),
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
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
    send_and_wait(&mut rows, &wakes, RowsCommand::ClearError);
    assert_eq!(rows.view().error, None);
}

#[test]
fn a_build_from_source_has_no_path_row_and_no_home_no_ssh_row() {
    let rows = SettingsRows::start(
        RowsPlaces {
            home: None,
            generated: None,
            cli_folder: None,
            environment: Arc::new(MemoryEnvironment::default()),
            settings_file: None,
        },
        Arc::new(|| {}),
    );
    let view = rows.view();
    assert_eq!(view.include, IncludeRow::Unavailable);
    assert_eq!(view.path, PathRow::NotAvailable);
    assert_eq!(view.include_lines, None);
}

#[test]
fn a_fixed_handle_keeps_the_commands() {
    let mut rows = SettingsRows::fixed(super::RowsView {
        include: IncludeRow::SetUp,
        path: PathRow::OnPath,
        busy: None,
        error: None,
        ssh_config_file: None,
        include_lines: None,
        cli_folder: None,
        old_copy_left: false,
        old_path_folders: Vec::new(),
    });
    rows.send(RowsCommand::RemoveFromPath);
    assert_eq!(rows.sent(), [RowsCommand::RemoveFromPath]);
    assert_eq!(rows.view().path, PathRow::OnPath);
}

/// Starts live rows and counts their wake-ups.
fn live(places: RowsPlaces) -> (SettingsRows, Arc<AtomicU32>) {
    let wakes = Arc::new(AtomicU32::new(0));
    let counter = wakes.clone();
    let rows = SettingsRows::start(
        places,
        Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    (rows, wakes)
}

#[test]
fn the_folder_of_a_penssh_that_moved_is_offered_and_removed() {
    let home = folder();
    let old = PathBuf::from(r"D:\Old\PenSSH\cli");
    let manual = PathBuf::from(r"E:\Other\PenSSH\cli");
    let environment = Arc::new(MemoryEnvironment::with_path(Some(PathValue {
        text: format!(r"C:\Tools;{};{}", old.display(), manual.display()),
        expand: true,
    })));
    let places = places(&home, environment.clone());
    let settings_file = places.settings_file.clone().unwrap();
    let cli = places.cli_folder.clone().unwrap();
    // The old folder was recorded when the earlier PenSSH added it; the other one was put on
    // PATH by hand and is never offered.
    std::fs::write(&settings_file, "[keys]\nlock_after = \"1h\"\n").unwrap();
    crate::settings::save_path_folders(&settings_file, std::slice::from_ref(&old)).unwrap();
    let (mut rows, wakes) = live(places);

    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    let view = rows.view();
    assert_eq!(view.path, PathRow::NotOnPath);
    assert_eq!(view.old_path_folders, std::slice::from_ref(&old));

    // Adding this PenSSH's folder records it next to the old one, which is still offered.
    send_and_wait(&mut rows, &wakes, RowsCommand::AddToPath);
    let view = rows.view();
    assert_eq!(view.path, PathRow::OnPath);
    assert_eq!(view.old_path_folders, std::slice::from_ref(&old));
    assert_eq!(
        crate::settings::read_path_folders(&settings_file),
        [old, cli.clone()]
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
        format!(r"C:\Tools;{};{}", manual.display(), cli.display())
    );
    assert_eq!(environment.announced_now(), announced + 1);
    assert_eq!(crate::settings::read_path_folders(&settings_file), [cli]);

    // Removing this PenSSH's own entry clears the record; other settings stay.
    send_and_wait(&mut rows, &wakes, RowsCommand::RemoveFromPath);
    assert!(crate::settings::read_path_folders(&settings_file).is_empty());
    let text = std::fs::read_to_string(&settings_file).unwrap();
    assert!(text.contains("lock_after"), "{text}");
}

#[test]
fn a_recorded_folder_taken_off_path_by_hand_is_forgotten_on_check() {
    let home = folder();
    let old = PathBuf::from(r"D:\Old\PenSSH\cli");
    let environment = Arc::new(MemoryEnvironment::with_path(Some(PathValue {
        text: r"C:\Tools".to_owned(),
        expand: true,
    })));
    let places = places(&home, environment);
    let settings_file = places.settings_file.clone().unwrap();
    crate::settings::save_path_folders(&settings_file, std::slice::from_ref(&old)).unwrap();
    let (mut rows, wakes) = live(places);
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    assert!(rows.view().old_path_folders.is_empty());
    assert!(crate::settings::read_path_folders(&settings_file).is_empty());
}

#[test]
fn a_build_from_source_offers_no_old_folder_and_removes_none() {
    let home = folder();
    let installed = PathBuf::from(r"C:\Users\dev\Apps\PenSSH\cli");
    let path_text = format!(r"C:\Tools;{}", installed.display());
    let environment = Arc::new(MemoryEnvironment::with_path(Some(PathValue {
        text: path_text.clone(),
        expand: true,
    })));
    let mut places = places(&home, environment.clone());
    places.cli_folder = None;
    let settings_file = places.settings_file.clone().unwrap();
    // The installed PenSSH recorded its folder in the shared settings.toml.
    crate::settings::save_path_folders(&settings_file, std::slice::from_ref(&installed)).unwrap();
    let (mut rows, wakes) = live(places);
    send_and_wait(&mut rows, &wakes, RowsCommand::Check);
    assert!(rows.view().old_path_folders.is_empty());
    send_and_wait(&mut rows, &wakes, RowsCommand::RemoveOldFromPath);
    assert_eq!(environment.path_now().unwrap().text, path_text);
    assert_eq!(
        crate::settings::read_path_folders(&settings_file),
        [installed]
    );
}

#[test]
fn a_folder_on_path_that_could_not_be_recorded_is_its_own_error() {
    let home = folder();
    let environment = Arc::new(MemoryEnvironment::with_path(Some(PathValue {
        text: r"C:\Tools".to_owned(),
        expand: true,
    })));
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
