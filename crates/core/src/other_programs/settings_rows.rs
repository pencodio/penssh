//! The two rows of Settings › Other programs (docs/spec.md, Milestone 11, "Add to
//! ~/.ssh/config", "Add to PATH", "Settings dialog", and Milestone 17): whether `~/.ssh/config`
//! includes the generated config and whether the copy folder of the `penssh` command is on the
//! user's PATH, and the edits behind their buttons.
//!
//! The checks and edits run on a thread of their own, one at a time. When it starts, the thread
//! swaps a PenSSH 0.1.0 `cli` folder on PATH for the copy folder and brings the copy up to date
//! (the start work); then it waits for commands. The UI reads [`SettingsRows::view`] every frame
//! and sends [`RowsCommand`]s. A fixed handle shows a given state and keeps what it gets (the
//! design preview and UI tests).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use super::command_copy::{self, CopySources};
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
    /// The copy folder is not on the user PATH: "Not on PATH" (also when the value cannot be
    /// read).
    NotOnPath,
    /// The copy folder is on the user PATH: "On PATH", also when the files next to the app are
    /// missing ([`RowsView::command_problem`] says so then).
    OnPath,
    /// No button.
    NotAvailable(PathUnavailable),
}

/// Why the PATH row has no button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathUnavailable {
    /// A debug build never copies: "Not available in this build" (screen 1.7f).
    DebugBuild,
    /// The copy folder is not on PATH and this file is not next to `penssh.exe`
    /// (`penssh-cli.exe` first, then `penssh-askpass.exe`): "<file> is missing next to
    /// penssh.exe".
    Missing(&'static str),
    /// "Not available: LOCALAPPDATA is not set".
    NoDataFolder,
}

/// The button whose edit runs or failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    /// "Add" in "Add PenSSH's hosts to ~/.ssh/config?" (screen 1.7d).
    AddInclude,
    /// "Add to PATH" in "Add the penssh command to PATH?" (screen 1.7e).
    AddToPath,
    /// "Remove from PATH" in the row (no confirmation); also when PATH was changed but the copy
    /// could not be removed ([`REMOVE_COPY_FAILED_START`]).
    RemoveFromPath,
    /// "Remove old folder" in the note about the folder of an older PenSSH.
    RemoveOldFromPath,
    /// Not a button: after Add to PATH the folder is on PATH, but its record in settings.toml
    /// could not be saved. The confirmation closes; the error shows under the PATH row.
    RecordPathFolder,
}

/// The start of the error when the folder is on PATH but could not be recorded; the message of
/// settings.toml follows.
pub const RECORD_FAILED_START: &str =
    "The folder is on PATH, but PenSSH could not note it to offer its removal after a move: ";

/// The start of the error when Add to PATH could not make the copy (PATH is not touched); the
/// reason and a full stop follow.
pub const COPY_FAILED_START: &str =
    "PATH could not be changed: the penssh command could not be copied: ";

/// The start of the error when Remove from PATH took the folder out of PATH but could not remove
/// the copy; the reason and a full stop follow.
pub const REMOVE_COPY_FAILED_START: &str = "PATH was changed, but the copy could not be removed: ";

/// The start of [`RowsView::command_problem`] when the copy on PATH could not be updated; the
/// reason and a full stop follow.
pub const UPDATE_FAILED_START: &str = "The copy on PATH could not be updated: ";

/// The start of [`RowsView::command_problem`] when the first start after PenSSH 0.1.0 could not
/// move the command; the reason and a full stop follow.
pub const MIGRATION_FAILED_START: &str =
    "The penssh command could not be moved to PenSSH's data folder: ";

/// The command line when a file next to the app is missing while the copy folder is on PATH.
///
/// @param file the missing file's name.
/// @return "<file> is missing next to penssh.exe, so the copy on PATH is old."
pub fn source_missing_text(file: &str) -> String {
    format!("{file} is missing next to penssh.exe, so the copy on PATH is old.")
}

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
    /// The copy folder for 1.7e's code block (`%LOCALAPPDATA%\penssh\cli`); None in a debug
    /// build or without `LOCALAPPDATA`.
    pub copy_folder: Option<PathBuf>,
    /// The amber line under the PATH row (screen 1.7g): the copy on PATH is old or could not be
    /// updated, or the first start after PenSSH 0.1.0 could not move the command. Set by the
    /// start work and by every Check, cleared when the next of them finds nothing wrong; other
    /// commands leave it.
    pub command_problem: Option<String>,
    /// `~/.ssh/config.penssh-old` is left by a change that did not finish: shown in red under
    /// the ssh row ([`include::old_copy_left_reason`] as a sentence); Add refuses until the
    /// user deleted it.
    pub old_copy_left: bool,
    /// Folders that PenSSH itself added to the user's PATH earlier, that are not the copy
    /// folder and are still on PATH (the `cli` folder of PenSSH 0.1.0): `penssh` may run an
    /// old command. Shown as a note under the PATH row with "Remove old folder"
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
            path: PathRow::NotAvailable(PathUnavailable::DebugBuild),
            busy: None,
            error: None,
            ssh_config_file: None,
            include_lines: None,
            copy_folder: None,
            command_problem: None,
            old_copy_left: false,
            old_path_folders: Vec::new(),
        }
    }
}

/// What the UI sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowsCommand {
    /// Checks both rows again and brings the copy on PATH up to date (when Settings opens).
    Check,
    /// Adds the two lines to `~/.ssh/config`.
    AddInclude,
    /// Makes the copy and adds the copy folder to the user's PATH.
    AddToPath,
    /// Takes the copy folder out of the user's PATH and removes the copy.
    RemoveFromPath,
    /// Takes the old folders of [`RowsView::old_path_folders`] out of the user's PATH.
    RemoveOldFromPath,
    /// Forgets the last error (a confirmation opened again or cancelled).
    ClearError,
}

/// Where the `penssh` command comes from and goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPlaces {
    /// The running `penssh.exe`: the sources are next to it, and the note names it.
    pub app_exe: PathBuf,
    /// The copy folder, `%LOCALAPPDATA%\penssh\cli`; None when `LOCALAPPDATA` is not set.
    pub copy_folder: Option<PathBuf>,
}

impl CommandPlaces {
    /// The places of this `penssh.exe`.
    ///
    /// @return the places; None in a debug build, which never copies (so `cargo run` never
    ///   replaces the user's command), or when the exe's path is unknown.
    pub fn from_environment() -> Option<CommandPlaces> {
        if cfg!(debug_assertions) {
            return None;
        }
        Some(CommandPlaces {
            app_exe: std::env::current_exe().ok()?,
            copy_folder: command_copy::copy_folder(),
        })
    }

    /// The files the copy is made from.
    ///
    /// @return the sources next to the app.
    fn sources(&self) -> CopySources {
        CopySources::next_to(&self.app_exe)
    }
}

/// Where the rows look and write.
#[derive(Clone)]
pub struct RowsPlaces {
    /// The user folder; `~/.ssh/config` is under it.
    pub home: Option<PathBuf>,
    /// The generated ssh config.
    pub generated: Option<PathBuf>,
    /// The `penssh` command's places; None in a debug build.
    pub command: Option<CommandPlaces>,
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
            command: CommandPlaces::from_environment(),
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

    /// The command's places and the copy folder, when this build copies and `LOCALAPPDATA` is
    /// set.
    ///
    /// @return them.
    fn copying(&self) -> Option<(&CommandPlaces, &Path)> {
        let command = self.command.as_ref()?;
        Some((command, command.copy_folder.as_deref()?))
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
            path: match &self.command {
                None => PathRow::NotAvailable(PathUnavailable::DebugBuild),
                Some(command) if command.copy_folder.is_none() => {
                    PathRow::NotAvailable(PathUnavailable::NoDataFolder)
                }
                Some(_) => PathRow::Checking,
            },
            busy: None,
            error: None,
            ssh_config_file: self.ssh_config_file(),
            include_lines,
            copy_folder: self.copying().map(|(_, folder)| folder.to_path_buf()),
            command_problem: None,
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
        view: Box<RowsView>,
        sent: Vec<RowsCommand>,
    },
}

/// The app's handle on the two rows.
pub struct SettingsRows {
    link: RowsLink,
}

impl SettingsRows {
    /// Starts the rows' thread. It does the start work (the move from PenSSH 0.1.0, the copy
    /// brought up to date, both rows checked) and then waits for commands; a debug build does no
    /// start work and checks nothing until [`RowsCommand::Check`].
    ///
    /// @param places where to look and write.
    /// @param notify wakes the UI after the start work and after each check or edit.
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
                view: Box::new(view),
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
            RowsLink::Fixed { view, .. } => view.as_ref().clone(),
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

/// The rows' thread: the start work, then each command in turn until the handle is dropped.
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
    if places.command.is_some() {
        let problem = start_work(places);
        show(places, view, None, None, Some(problem));
        notify();
    }
    while let Ok(command) = commands.recv() {
        let mut problem = None;
        let failure = match command {
            RowsCommand::ClearError => None,
            RowsCommand::Check => {
                problem = Some(refresh_copy(places));
                None
            }
            RowsCommand::AddInclude => add_include(places)
                .err()
                .map(|text| (RowAction::AddInclude, text)),
            RowsCommand::AddToPath => add_to_path(places),
            RowsCommand::RemoveFromPath => remove_from_path(places),
            RowsCommand::RemoveOldFromPath => {
                user_path::remove_folders(places.environment.as_ref(), &old_path_folders(places))
                    .err()
                    .map(|text| (RowAction::RemoveOldFromPath, text))
            }
        };
        show(places, view, Some(command), failure, problem);
        notify();
    }
}

/// Checks both rows and puts the result in the view.
///
/// @param places where to look.
/// @param view the shared view.
/// @param handled the command just handled, or None after the start work.
/// @param failure the failed edit's action and text, if any.
/// @param problem the new [`RowsView::command_problem`], or None to keep it.
fn show(
    places: &RowsPlaces,
    view: &Mutex<RowsView>,
    handled: Option<RowsCommand>,
    failure: Option<(RowAction, String)>,
    problem: Option<Option<String>>,
) {
    let include = include_row(places);
    let path = path_row(places);
    // Records whose entry is gone (removed here or by hand) are forgotten.
    let old_path_folders = old_path_folders(places);
    let old_copy_left = places
        .ssh_config_file()
        .is_some_and(|config| include::old_copy_left(&config));
    let mut shown = lock(view);
    shown.include = include;
    shown.path = path;
    shown.old_copy_left = old_copy_left;
    shown.old_path_folders = old_path_folders;
    if let Some(problem) = problem {
        shown.command_problem = problem;
    }
    if let Some(command) = handled
        && shown.busy == action_of(command)
    {
        shown.busy = None;
    }
    if let Some((action, text)) = failure {
        shown.error = Some(RowError { action, text });
    }
}

/// The start work: the move from PenSSH 0.1.0, then the copy on PATH brought up to date; a copy
/// folder off PATH only loses its `.old` and `.new` leftovers, and itself when empty.
///
/// @param places where to look and write.
/// @return the command line to show, or None.
fn start_work(places: &RowsPlaces) -> Option<String> {
    let moved = migrate(places);
    let refreshed = refresh_copy(places);
    if let Some((_, copy_folder)) = places.copying()
        && !user_path::folder_on_path(places.environment.as_ref(), copy_folder)
    {
        command_copy::clean_leftovers(copy_folder);
    }
    moved.or(refreshed)
}

/// The first start after PenSSH 0.1.0: when recorded folders other than the copy folder are
/// still on PATH and both sources are there, makes the copy, swaps the old folders for the copy
/// folder in one PATH write and records only the copy folder.
///
/// @param places where to look and write.
/// @return the command line when something failed.
fn migrate(places: &RowsPlaces) -> Option<String> {
    let (command, copy_folder) = places.copying()?;
    let old = old_path_folders(places);
    let sources = command.sources();
    if old.is_empty() || sources.missing().is_some() {
        return None;
    }
    let environment = places.environment.as_ref();
    let was_on_path = user_path::folder_on_path(environment, copy_folder);
    if let Err(reason) = command_copy::install(&sources, copy_folder, &command.app_exe) {
        return Some(format!("{MIGRATION_FAILED_START}{reason}."));
    }
    if let Err(text) = user_path::replace_folders(environment, copy_folder, &old) {
        if !was_on_path {
            // Best effort: a copy left over is used again by the next try.
            let _ = command_copy::remove(copy_folder);
        }
        return Some(format!("{MIGRATION_FAILED_START}{}.", path_reason(&text)));
    }
    let settings_file = places.settings_file.as_ref()?;
    crate::settings::save_path_folders(settings_file, &[copy_folder.to_path_buf()])
        .err()
        .map(|message| format!("{RECORD_FAILED_START}{message}"))
}

/// The reason inside a PATH error text.
///
/// @param text "PATH could not be changed: <reason>."
/// @return "<reason>".
fn path_reason(text: &str) -> &str {
    let reason = text
        .strip_prefix(user_path::CHANGE_FAILED_START)
        .unwrap_or(text);
    reason.strip_suffix('.').unwrap_or(reason)
}

/// Brings the copy up to date when the copy folder is on PATH; when it is not, nothing is
/// created or changed.
///
/// @param places where to look and write.
/// @return the command line when a source is missing or the copy failed, or None.
fn refresh_copy(places: &RowsPlaces) -> Option<String> {
    let (command, copy_folder) = places.copying()?;
    if !user_path::folder_on_path(places.environment.as_ref(), copy_folder) {
        return None;
    }
    let sources = command.sources();
    if let Some(file) = sources.missing() {
        return Some(source_missing_text(file));
    }
    command_copy::install(&sources, copy_folder, &command.app_exe)
        .err()
        .map(|reason| format!("{UPDATE_FAILED_START}{reason}."))
}

/// Add to PATH: makes the copy, adds the copy folder to PATH and records it.
///
/// @param places where to look and write.
/// @return the failed edit's action and text, or None.
fn add_to_path(places: &RowsPlaces) -> Option<(RowAction, String)> {
    let (command, copy_folder) = places.copying()?;
    if let Err(reason) = command_copy::install(&command.sources(), copy_folder, &command.app_exe) {
        return Some((
            RowAction::AddToPath,
            format!("{COPY_FAILED_START}{reason}."),
        ));
    }
    if let Err(text) = user_path::add_folder(places.environment.as_ref(), copy_folder) {
        // Best effort: a copy left over is used again by the next Add.
        let _ = command_copy::remove(copy_folder);
        return Some((RowAction::AddToPath, text));
    }
    // On PATH now: the confirmation closes, and a record that could not be saved shows under
    // the PATH row.
    record_folder(places, copy_folder).err().map(|message| {
        (
            RowAction::RecordPathFolder,
            format!("{RECORD_FAILED_START}{message}"),
        )
    })
}

/// Remove from PATH: takes the copy folder out of PATH, then removes the copy. The record is
/// forgotten when the rows are checked after it.
///
/// @param places where to look and write.
/// @return the failed edit's action and text, or None.
fn remove_from_path(places: &RowsPlaces) -> Option<(RowAction, String)> {
    let (_, copy_folder) = places.copying()?;
    if let Err(text) = user_path::remove_folder(places.environment.as_ref(), copy_folder) {
        return Some((RowAction::RemoveFromPath, text));
    }
    command_copy::remove(copy_folder).err().map(|reason| {
        (
            RowAction::RemoveFromPath,
            format!("{REMOVE_COPY_FAILED_START}{reason}."),
        )
    })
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
/// @param folder the copy folder.
/// @return the message when `settings.toml` could not be written.
fn record_folder(places: &RowsPlaces, folder: &Path) -> Result<(), String> {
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

/// The recorded folders on PATH that are not the copy folder.
///
/// @param places where the copy folder is.
/// @return the old folders; none in a debug build or without `LOCALAPPDATA`, which have no
///   folder of their own and change nothing (the records are not even read then).
fn old_path_folders(places: &RowsPlaces) -> Vec<PathBuf> {
    let Some((_, current)) = places.copying() else {
        return Vec::new();
    };
    recorded_on_path(places)
        .into_iter()
        .filter(|folder| !user_path::same_folder(folder, current))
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
    let Some(command) = &places.command else {
        return PathRow::NotAvailable(PathUnavailable::DebugBuild);
    };
    let Some(copy_folder) = &command.copy_folder else {
        return PathRow::NotAvailable(PathUnavailable::NoDataFolder);
    };
    if user_path::folder_on_path(places.environment.as_ref(), copy_folder) {
        return PathRow::OnPath;
    }
    match command.sources().missing() {
        Some(file) => PathRow::NotAvailable(PathUnavailable::Missing(file)),
        None => PathRow::NotOnPath,
    }
}

#[cfg(test)]
mod tests;
