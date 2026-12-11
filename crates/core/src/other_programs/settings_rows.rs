//! The two rows of Settings › Other programs (docs/spec.md, Milestone 11, "Add to
//! ~/.ssh/config", "Add to PATH", "Settings dialog"): whether `~/.ssh/config` includes the
//! generated config and whether the `penssh` command's folder is on the user's PATH, and the
//! edits behind their buttons.
//!
//! The checks and edits run on a thread of their own, one at a time; the UI reads
//! [`SettingsRows::view`] every frame and sends [`RowsCommand`]s. A fixed handle shows a given
//! state and keeps what it gets (the design preview and UI tests).

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use super::include::{self, IncludeAdded};
use super::user_path::{self, UserEnvironment};
use crate::agent::Notify;

/// The row "ssh <host> with the ssh of Windows".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncludeRow {
    /// Not checked yet: send [`RowsCommand::Check`] when Settings opens.
    Checking,
    /// `~/.ssh/config` does not include the generated config (also when it cannot be read).
    /// `file_exists` picks the confirmation's first line: "PenSSH adds these two lines at the
    /// top of …" or "PenSSH creates … with these two lines:".
    NotSetUp { file_exists: bool },
    /// "~/.ssh/config includes PenSSH's hosts".
    SetUp,
    /// The user folder or `LOCALAPPDATA` is unknown, so there is nothing to include.
    Unavailable,
}

/// The row "The penssh command on PATH".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRow {
    /// Not checked yet.
    Checking,
    /// "Not on PATH" (also when the value cannot be read).
    NotOnPath,
    /// "On PATH".
    OnPath,
    /// A build from source: no `cli` folder next to `penssh.exe` (screen 1.7f).
    NotAvailable,
}

/// The button whose edit runs or failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    /// "Add" in "Add PenSSH's hosts to ~/.ssh/config?" (screen 1.7d).
    AddInclude,
    /// "Add to PATH" in "Add the penssh command to PATH?" (screen 1.7e).
    AddToPath,
    /// "Remove from PATH" in the row (no confirmation).
    RemoveFromPath,
    /// "Remove old folder" in the note about the folder of a PenSSH that moved.
    RemoveOldFromPath,
    /// Not a button: after Add to PATH the folder is on PATH, but its record in settings.toml
    /// could not be saved. The confirmation closes; the error shows under the PATH row.
    RecordPathFolder,
}

/// The start of the error when the folder is on PATH but could not be recorded; the message of
/// settings.toml follows.
pub const RECORD_FAILED_START: &str =
    "The folder is on PATH, but PenSSH could not note it to offer its removal after a move: ";

/// An edit that failed, until the next command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowError {
    /// The edit.
    pub action: RowAction,
    /// The red text: "~/.ssh/config could not be changed: <reason>." or "PATH could not be
    /// changed: <reason>."
    pub text: String,
}

/// What the rows and their confirmations show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowsView {
    pub include: IncludeRow,
    pub path: PathRow,
    /// The edit that runs now: its button and the dialog's buttons are off meanwhile.
    pub busy: Option<RowAction>,
    /// The last edit's error.
    pub error: Option<RowError>,
    /// `~/.ssh/config` as a full Windows path, for 1.7d's first line
    /// (`C:\Users\dev\.ssh\config`); None when the user folder is unknown.
    pub ssh_config_file: Option<PathBuf>,
    /// The two lines of 1.7d's code block; None when they cannot be made (the error comes on
    /// Add).
    pub include_lines: Option<[String; 2]>,
    /// The `cli` folder for 1.7e's code block; None in a build from source.
    pub cli_folder: Option<PathBuf>,
    /// `~/.ssh/config.penssh-old` is left by a change that did not finish: shown in red under
    /// the ssh row ([`include::old_copy_left_reason`] as a sentence); Add refuses until the
    /// user deleted it.
    pub old_copy_left: bool,
    /// `cli` folders that PenSSH itself added to the user's PATH earlier, that are not this
    /// PenSSH's folder and are still on PATH (PenSSH was moved): `penssh` may run the old
    /// copy. Shown as a note under the PATH row with "Remove old folder"
    /// ([`RowsCommand::RemoveOldFromPath`]); empty when there is none.
    pub old_path_folders: Vec<PathBuf>,
}

impl RowsView {
    /// Both rows unavailable, nothing to show in the confirmations (fixtures, and a handle
    /// whose thread could not start).
    ///
    /// @return the view.
    pub fn unavailable() -> RowsView {
        RowsView {
            include: IncludeRow::Unavailable,
            path: PathRow::NotAvailable,
            busy: None,
            error: None,
            ssh_config_file: None,
            include_lines: None,
            cli_folder: None,
            old_copy_left: false,
            old_path_folders: Vec::new(),
        }
    }
}

/// What the UI sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowsCommand {
    /// Checks both rows again (when Settings opens).
    Check,
    /// Adds the two lines to `~/.ssh/config`.
    AddInclude,
    /// Adds the `cli` folder to the user's PATH.
    AddToPath,
    /// Takes the `cli` folder out of the user's PATH.
    RemoveFromPath,
    /// Takes the old folders of [`RowsView::old_path_folders`] out of the user's PATH.
    RemoveOldFromPath,
    /// Forgets the last error (a confirmation opened again or cancelled).
    ClearError,
}

/// Where the rows look and write.
#[derive(Clone)]
pub struct RowsPlaces {
    /// The user folder; `~/.ssh/config` is under it.
    pub home: Option<PathBuf>,
    /// The generated ssh config.
    pub generated: Option<PathBuf>,
    /// The `cli` folder next to `penssh.exe`; None in a build from source.
    pub cli_folder: Option<PathBuf>,
    /// The user's PATH: the registry, or memory in tests.
    pub environment: Arc<dyn UserEnvironment>,
    /// `settings.toml`, where the folders PenSSH added to PATH are recorded; None records
    /// nothing.
    pub settings_file: Option<PathBuf>,
}

impl RowsPlaces {
    /// The real places of this Windows user and this `penssh.exe`.
    ///
    /// @return the places.
    pub fn from_environment() -> RowsPlaces {
        RowsPlaces {
            home: crate::paths::home_dir(),
            generated: super::generated_config_file(),
            cli_folder: user_path::cli_folder(),
            environment: Arc::new(user_path::RegistryEnvironment::user()),
            settings_file: crate::paths::settings_file(),
        }
    }

    /// `~/.ssh/config`.
    ///
    /// @return the file, or None when the user folder is unknown.
    fn ssh_config_file(&self) -> Option<PathBuf> {
        self.home
            .as_ref()
            .map(|home| home.join(".ssh").join("config"))
    }

    /// The view before any check.
    ///
    /// @return the view.
    fn first_view(&self) -> RowsView {
        let include_lines = match (&self.generated, &self.home) {
            (Some(generated), Some(home)) => include::include_lines(generated, home).ok(),
            _ => None,
        };
        RowsView {
            include: if self.generated.is_some() && self.home.is_some() {
                IncludeRow::Checking
            } else {
                IncludeRow::Unavailable
            },
            path: if self.cli_folder.is_some() {
                PathRow::Checking
            } else {
                PathRow::NotAvailable
            },
            busy: None,
            error: None,
            ssh_config_file: self.ssh_config_file(),
            include_lines,
            cli_folder: self.cli_folder.clone(),
            old_copy_left: false,
            old_path_folders: Vec::new(),
        }
    }
}

/// Locks the view, also after a panic elsewhere.
///
/// @param view the view.
/// @return the guard.
fn lock(view: &Mutex<RowsView>) -> std::sync::MutexGuard<'_, RowsView> {
    match view.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The live worker or a fixed state.
enum RowsLink {
    Live {
        view: Arc<Mutex<RowsView>>,
        commands: Sender<RowsCommand>,
    },
    Fixed {
        view: RowsView,
        sent: Vec<RowsCommand>,
    },
}

/// The app's handle on the two rows.
pub struct SettingsRows {
    link: RowsLink,
}

impl SettingsRows {
    /// Starts the rows' thread. Nothing is checked until [`RowsCommand::Check`].
    ///
    /// @param places where to look and write.
    /// @param notify wakes the UI after each check or edit.
    /// @return the handle; a fixed "not available" one when the thread cannot start.
    pub fn start(places: RowsPlaces, notify: Notify) -> SettingsRows {
        let view = Arc::new(Mutex::new(places.first_view()));
        let (commands, received) = mpsc::channel();
        let shared = view.clone();
        let started = std::thread::Builder::new()
            .name("penssh-settings-rows".to_owned())
            .spawn(move || run(&places, &shared, &received, &notify));
        match started {
            Ok(_) => SettingsRows {
                link: RowsLink::Live { view, commands },
            },
            Err(_) => SettingsRows::fixed(RowsView::unavailable()),
        }
    }

    /// A handle that shows a fixed state and keeps the commands it gets (fixtures, the design
    /// preview and UI tests).
    ///
    /// @param view the state to show.
    /// @return the handle.
    pub fn fixed(view: RowsView) -> SettingsRows {
        SettingsRows {
            link: RowsLink::Fixed {
                view,
                sent: Vec::new(),
            },
        }
    }

    /// What the rows show now (a copy under a lock, cheap enough for every frame).
    ///
    /// @return the view.
    pub fn view(&self) -> RowsView {
        match &self.link {
            RowsLink::Live { view, .. } => lock(view).clone(),
            RowsLink::Fixed { view, .. } => view.clone(),
        }
    }

    /// Sends a command. An edit sent while another runs waits for it.
    ///
    /// @param command the command.
    pub fn send(&mut self, command: RowsCommand) {
        match &mut self.link {
            RowsLink::Live { view, commands } => {
                {
                    let mut shown = lock(view);
                    shown.error = None;
                    shown.busy = action_of(command).or(shown.busy);
                }
                // The thread ends only with the handle.
                let _ = commands.send(command);
            }
            RowsLink::Fixed { sent, .. } => sent.push(command),
        }
    }

    /// The commands a fixed handle got (UI tests).
    ///
    /// @return the commands in order; empty for a live handle.
    pub fn sent(&self) -> &[RowsCommand] {
        match &self.link {
            RowsLink::Live { .. } => &[],
            RowsLink::Fixed { sent, .. } => sent,
        }
    }
}

/// The edit a command makes.
///
/// @param command the command.
/// @return the edit, or None for Check and ClearError.
fn action_of(command: RowsCommand) -> Option<RowAction> {
    match command {
        RowsCommand::AddInclude => Some(RowAction::AddInclude),
        RowsCommand::AddToPath => Some(RowAction::AddToPath),
        RowsCommand::RemoveFromPath => Some(RowAction::RemoveFromPath),
        RowsCommand::RemoveOldFromPath => Some(RowAction::RemoveOldFromPath),
        RowsCommand::Check | RowsCommand::ClearError => None,
    }
}

/// The rows' thread: runs each command in turn until the handle is dropped.
///
/// @param places where to look and write.
/// @param view the shared view.
/// @param commands the commands.
/// @param notify wakes the UI.
fn run(
    places: &RowsPlaces,
    view: &Mutex<RowsView>,
    commands: &Receiver<RowsCommand>,
    notify: &Notify,
) {
    while let Ok(command) = commands.recv() {
        let failure = match command {
            RowsCommand::ClearError => None,
            RowsCommand::Check => None,
            RowsCommand::AddInclude => add_include(places)
                .err()
                .map(|text| (RowAction::AddInclude, text)),
            RowsCommand::AddToPath => match &places.cli_folder {
                Some(folder) => match user_path::add_folder(places.environment.as_ref(), folder) {
                    // On PATH now: the confirmation closes, and a record that could not be
                    // saved shows under the PATH row.
                    Ok(()) => record_folder(places, folder).err().map(|message| {
                        (
                            RowAction::RecordPathFolder,
                            format!("{RECORD_FAILED_START}{message}"),
                        )
                    }),
                    Err(text) => Some((RowAction::AddToPath, text)),
                },
                None => None,
            },
            RowsCommand::RemoveFromPath => match &places.cli_folder {
                Some(folder) => user_path::remove_folder(places.environment.as_ref(), folder)
                    .err()
                    .map(|text| (RowAction::RemoveFromPath, text)),
                None => None,
            },
            RowsCommand::RemoveOldFromPath => {
                let old = old_path_folders(places, &recorded_on_path(places));
                user_path::remove_folders(places.environment.as_ref(), &old)
                    .err()
                    .map(|text| (RowAction::RemoveOldFromPath, text))
            }
        };
        let include = include_row(places);
        let path = path_row(places);
        // Records whose entry is gone (removed here or by hand) are forgotten.
        let recorded = recorded_on_path(places);
        let old_path_folders = old_path_folders(places, &recorded);
        let old_copy_left = places
            .ssh_config_file()
            .is_some_and(|config| include::old_copy_left(&config));
        {
            let mut shown = lock(view);
            shown.include = include;
            shown.path = path;
            shown.old_copy_left = old_copy_left;
            shown.old_path_folders = old_path_folders;
            if shown.busy == action_of(command) {
                shown.busy = None;
            }
            if let Some((action, text)) = failure {
                shown.error = Some(RowError { action, text });
            }
        }
        notify();
    }
}

/// Adds the two lines to `~/.ssh/config`.
///
/// @param places where to write.
/// @return what was done, or the error text.
fn add_include(places: &RowsPlaces) -> Result<IncludeAdded, String> {
    match (&places.home, &places.generated, places.ssh_config_file()) {
        (Some(home), Some(generated), Some(config)) => {
            include::add_include(&config, generated, home)
        }
        _ => Err(format!(
            "{}the user folder or LOCALAPPDATA is not known.",
            include::ADD_FAILED_START
        )),
    }
}

/// Records the folder PenSSH just put on PATH in `settings.toml`, next to the ones recorded
/// before that are still on PATH.
///
/// @param places where to look and write.
/// @param folder this PenSSH's `cli` folder.
/// @return the message when `settings.toml` could not be written.
fn record_folder(places: &RowsPlaces, folder: &std::path::Path) -> Result<(), String> {
    let Some(settings_file) = &places.settings_file else {
        return Ok(());
    };
    let mut folders = recorded_on_path(places);
    if !folders
        .iter()
        .any(|recorded| user_path::same_folder(recorded, folder))
    {
        folders.push(folder.to_path_buf());
        crate::settings::save_path_folders(settings_file, &folders)?;
    }
    Ok(())
}

/// The recorded folders that are still on PATH. Records whose entry is gone are taken out of
/// `settings.toml`; when the PATH cannot be read, nothing is taken out.
///
/// @param places where to look and write.
/// @return the recorded folders still on PATH.
fn recorded_on_path(places: &RowsPlaces) -> Vec<PathBuf> {
    let Some(settings_file) = &places.settings_file else {
        return Vec::new();
    };
    let recorded = crate::settings::read_path_folders(settings_file);
    if recorded.is_empty() {
        return recorded;
    }
    let Ok(value) = places.environment.read_path() else {
        return recorded;
    };
    let environment = places.environment.as_ref();
    let variable = |name: &str| environment.variable(name);
    let kept: Vec<PathBuf> = recorded
        .iter()
        .filter(|folder| user_path::has_folder(value.as_ref(), folder, &variable))
        .cloned()
        .collect();
    if kept.len() != recorded.len() {
        // Best effort: a record left over is checked again next time.
        let _ = crate::settings::save_path_folders(settings_file, &kept);
    }
    kept
}

/// The recorded folders on PATH that are not this PenSSH's own.
///
/// @param places where this PenSSH's folder is.
/// @param recorded the recorded folders still on PATH.
/// @return the old folders; none in a build from source, which has no folder of its own on
///   PATH and must never offer to remove the folder of an installed PenSSH.
fn old_path_folders(places: &RowsPlaces, recorded: &[PathBuf]) -> Vec<PathBuf> {
    let Some(current) = &places.cli_folder else {
        return Vec::new();
    };
    recorded
        .iter()
        .filter(|folder| !user_path::same_folder(folder, current))
        .cloned()
        .collect()
}

/// Checks the ssh row.
///
/// @param places where to look.
/// @return the row's state.
fn include_row(places: &RowsPlaces) -> IncludeRow {
    let (Some(home), Some(generated), Some(config)) =
        (&places.home, &places.generated, places.ssh_config_file())
    else {
        return IncludeRow::Unavailable;
    };
    match include::included(generated, home) {
        Some(true) => IncludeRow::SetUp,
        Some(false) | None => IncludeRow::NotSetUp {
            file_exists: config.exists(),
        },
    }
}

/// Checks the PATH row.
///
/// @param places where to look.
/// @return the row's state.
fn path_row(places: &RowsPlaces) -> PathRow {
    match &places.cli_folder {
        Some(folder) if user_path::folder_on_path(places.environment.as_ref(), folder) => {
            PathRow::OnPath
        }
        Some(_) => PathRow::NotOnPath,
        None => PathRow::NotAvailable,
    }
}

#[cfg(test)]
mod tests {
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
        crate::settings::save_path_folders(&settings_file, std::slice::from_ref(&installed))
            .unwrap();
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
}
