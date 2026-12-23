// Design screens: 1.1, 1.1b, 1.1c, 1.1d, 1.1e, 1.1f, 1.1g, 1.1h (menu bar, window layout and status
// bar, with the programs part of 1.8g and 1.9), 1.2, 1.2b, 1.2c (dialogs), 1.4, 1.4b, 1.5, 1.6, 1.6b,
// 1.7, 1.7b (status bar; 1.7c to 1.7f are in settings.rs), 1.1l, 1.5c, 1.5d, 1.12 (opened here,
// drawn in updates.rs); its drop-down lists look like 2.6c.

//! The main window: the menu bar, the Hosts page at the full width of the window, the status bar
//! with the unlocked keys, and the dialogs over them. The Hosts page and the profile dialogs are
//! in `hosts.rs`, the Key field of the profile dialog in `key_field.rs`, the Settings dialog in
//! `settings.rs`, the passphrase dialog in `unlock.rs` and the prompts of other programs (access
//! requests, host keys, the Program access log) in `access.rs`.
//!
//! The Hosts page shows the profile store and `~/.ssh/config` from `penssh_core`; the status bar
//! shows the built-in agent's snapshot.

pub mod about;
mod access;
mod config_open;
pub mod folder_terminal;
mod hosts;
mod key_field;
mod menus;
#[cfg(any(test, feature = "design-preview"))]
mod preview;
pub mod quit;
mod settings;
mod settings_programs;
mod ssh_setup;
mod status_bar;
mod unfinished;
mod unlock;
mod updates;

pub use status_bar::*;

use std::path::PathBuf;

use eframe::egui::{self, Key, Pos2, Rect, Sense, Ui, Vec2};
use penssh_core::agent::{AgentCommand, AgentSnapshot, AgentStatus, KeyAgent, LockAfter};
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::fixtures;
use penssh_core::openssh::OpenSshTools;
use penssh_core::other_programs::OtherPrograms;
use penssh_core::places::{Places, PlacesData};
use penssh_core::profiles::ssh_config::SshConfig;
use penssh_core::profiles::store::{KeySources, ProfileStore};
use penssh_core::profiles::watch::{CHECK_INTERVAL, ConfigToWatch, FileChange, FileWatcher};
use penssh_core::profiles::{FieldErrors, ProfileFields};
use penssh_core::ssh::plan::HostRef;
use penssh_core::terminal::{TerminalCommand, TerminalKind};
use penssh_core::update::updater::{Unavailable, UpdateView, Updater};
use penssh_core::window_layout::HostColumns;

use crate::main_window::config_open::ConfigOpen;
use crate::main_window::folder_terminal::{TerminalReport, TerminalWait};
use crate::main_window::key_field::KeyBox;
use crate::main_window::quit::{BusyWindow, QuitAnswer, RestartRequest};
use crate::main_window::settings::{SettingsDialog, SettingsSaver};
use crate::main_window::ssh_setup::SshSetup;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, MenuOutcome};
use crate::ui::pen::{self, Button, ButtonSize};
use crate::ui::theme::theme;

/// The dialog open over the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainDialog {
    /// New profile or Edit profile (screens 1.2 and 1.2b).
    Profile,
    /// Delete profile confirmation (screen 1.2c), over Edit profile.
    DeleteProfile,
    About,
    /// Quit with work left in SFTP windows (screen 1.5).
    QuitBusy,
    /// Quit with SFTP windows open that have nothing left to do (screen 1.5b).
    QuitOpen,
    /// Lock time and default terminal (screen 1.7).
    Settings,
    /// The Program access log (screen 1.9).
    ProgramAccess,
    /// Screens 1.12 to 1.12e, and 1.5c and 1.5d over them.
    Updates,
}

/// Which list or menu is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenList {
    File,
    Help,
    /// The lock time list of the Settings dialog.
    LockAfter,
    /// The default terminal list of the Settings dialog.
    SettingsTerminal,
    /// The right-click menu of a profile row (screen 1.1j); `profile_menu` says what it does.
    ProfileRow,
}

/// The File menu lines, in order.
mod file_menu {
    pub const NEW_PROFILE: usize = 0;
    pub const OPEN_SSH_CONFIG: usize = 1;
    pub const SETTINGS: usize = 2;
    pub const PROGRAM_ACCESS: usize = 3;
    pub const QUIT: usize = 5;
}

mod help_menu {
    pub const CHECK_FOR_UPDATES: usize = 0;
}

/// What the window asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainAction {
    /// Open an SFTP window for a profile or a host of `~/.ssh/config`.
    OpenSftp(HostRef),
    /// File > Quit: the app closes, or asks first when SFTP windows have work left.
    Quit,
    /// The user answered Quit in the 1.5 dialog: close the app now.
    QuitNow,
}

/// Where the window's data comes from.
#[derive(Debug, Clone)]
enum Source {
    /// The fixtures of the design screens: nothing is read, written or started.
    #[cfg_attr(
        not(any(test, feature = "design-preview")),
        expect(
            dead_code,
            reason = "only the design preview and the tests show fixtures"
        )
    )]
    Fixtures,
    /// The real files of the user.
    Files {
        /// `~/.ssh/config`, or None when the user folder is unknown.
        config_file: Option<PathBuf>,
    },
}

/// The `ssh.exe` tools of the fixture window: ssh is there, and the install never runs.
///
/// @return the tools.
#[cfg(any(test, feature = "design-preview"))]
fn fixture_ssh_tools() -> OpenSshTools {
    OpenSshTools::new(
        std::sync::Arc::new(|| {
            Some(penssh_core::terminal::SshFound {
                path: PathBuf::from("ssh.exe"),
                on_path: true,
            })
        }),
        std::sync::Arc::new(|_owner| penssh_core::openssh::LaunchResult::Exited(0)),
    )
}

/// An error shown in the banner of the Hosts page (screen 1.1c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    /// The bold first sentence.
    pub title: String,
    /// The rest.
    pub detail: String,
}

/// The state of the profile dialog.
#[derive(Debug, Clone, Default)]
pub struct ProfileDialog {
    /// The id of the profile being edited, or None for a new profile.
    pub editing: Option<String>,
    pub fields: ProfileFields,
    /// The messages from the last Save.
    pub errors: FieldErrors,
    /// Why the last Save could not write the file.
    pub save_error: Option<String>,
    /// The profile's password is saved in Credential Manager (screen 1.2d).
    pub password_saved: bool,
    /// Delete… of a row's menu opened the Delete profile confirmation without Edit profile
    /// under it: Cancel closes the dialog.
    pub delete_only: bool,
}

/// Everything the main window shows.
pub struct MainWindow {
    pub dialog: Option<MainDialog>,
    source: Source,
    pub store: ProfileStore,
    pub config: SshConfig,
    /// The built-in agent, and what it showed at the start of this frame.
    pub agent: KeyAgent,
    agent_view: std::sync::Arc<AgentSnapshot>,
    /// The Unlock key dialog's passphrase field; wiped when the dialog closes.
    passphrase: String,
    /// The text box of the passphrase, to drop its state with the passphrase.
    passphrase_id: egui::Id,
    pub remember_passphrase: bool,
    focus_passphrase: bool,
    /// The main window was restored for a terminal's passphrase dialog or `penssh open`; focus it
    /// next frame.
    focus_main_window: bool,
    /// `penssh open` has asked for the main window at least once; a `--minimized` start then
    /// leaves the window up.
    pub front_requested: bool,
    /// The dialog seen last frame (key and wrong), to notice it opening and closing.
    prompt_seen: Option<(String, bool)>,
    /// The terminal of every terminal PenSSH opens (Settings).
    default_terminal: TerminalKind,
    /// The selected profile, by id.
    pub selected: Option<String>,
    pub search: String,
    /// The column widths of the two host lists, the handles that change them and the widths
    /// waiting to be saved.
    host_columns: hosts::ColumnState,
    pub profile: ProfileDialog,
    pub banner: Option<Banner>,
    /// The last agent message that went to the banner, so it shows once.
    agent_message_seen: Option<String>,
    /// The answer of the thread saving the profile dialog, while it runs.
    profile_save: Option<std::sync::mpsc::Receiver<hosts::SaveAnswer>>,
    /// Credential Manager's answer to whether the edited profile's password is saved, with the
    /// profile's id, while it is asked.
    password_check: Option<(String, std::sync::mpsc::Receiver<bool>)>,
    /// `ssh.exe` missing: its banner, the install button and the note after the install.
    ssh: SshSetup,
    /// The open list or menu, and where.
    menu: Option<(OpenList, Menu)>,
    /// The profile and the lines of the open profile row menu (`OpenList::ProfileRow`).
    profile_menu: Option<hosts::ProfileMenu>,
    /// Put the keyboard in the search box next frame.
    pub focus_search: bool,
    /// The dialog's first field gets the keyboard when the dialog opens.
    focus_dialog: bool,
    /// The SFTP windows with work left that the Quit dialog lists.
    busy_windows: Vec<BusyWindow>,
    /// The titles of the open SFTP windows that the 1.5b Quit dialog lists.
    open_windows: Vec<String>,
    /// Watches the profile store and `~/.ssh/config` on a core thread; watches nothing for the
    /// fixtures.
    file_watcher: FileWatcher,
    /// Terminals asked for while showing fixtures, which start nothing (for tests).
    pub launched: Vec<TerminalCommand>,
    /// The About dialog's links: the note under them and, for fixtures, what they opened.
    pub about: about::AboutLinks,
    /// Saves `settings.toml` off the UI thread; writes nothing for fixtures.
    settings: SettingsSaver,
    /// The Settings dialog's values.
    settings_dialog: SettingsDialog,
    /// The default terminal comes from `settings.toml` (true), or was found on PATH (false).
    terminal_saved: bool,
    /// What the Key field of the profile dialog knows about the profile's key file.
    key_box: KeyBox,
    /// Opens `~/.ssh/config` in the user's editor.
    config_open: ConfigOpen,
    /// The hosts with transfers that did not finish last time (screen 1.1h).
    unfinished: unfinished::Unfinished,
    /// Terminals waiting for their key in the agent.
    terminal_requests: Vec<TerminalWait>,
    /// How the terminals asked for by SFTP windows ended, until the app hands them to the windows.
    terminal_reports: Vec<TerminalReport>,
    /// The last terminal request id used.
    next_terminal_request: u64,
    /// The last folders and bookmarks: the app's one store, handed to every SFTP window; one in
    /// memory for the fixtures.
    pub places: Places,
    /// The control pipe and the generated ssh config for other programs; inactive for the
    /// fixtures.
    programs: OtherPrograms,
    /// What the prompts of other programs show and what the user is typing in them.
    access: access::AccessState,
    /// PenSSH's own updates (docs/spec.md, Milestone 19); not available for the fixtures.
    pub updates: Updater,
    pub restart: RestartRequest,
    pub shown_update: updates::ShownState,
    /// Opens the release pages of the banners and the Updates dialog.
    pub update_links: about::AboutLinks,
}

impl MainWindow {
    /// The main window with the fixture data, as on screen 1.1.
    ///
    /// @return the window state.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn with_fixtures() -> MainWindow {
        let store = ProfileStore::in_memory(fixtures::profiles());
        let config = SshConfig::from_hosts(fixtures::config_hosts());
        let selected = store.profiles().first().map(|profile| profile.id.clone());
        MainWindow::new(
            Source::Fixtures,
            store,
            config,
            KeyAgent::fixed(fixtures::agent_snapshot()),
            TerminalKind::WindowsTerminal,
            selected,
            fixture_ssh_tools(),
        )
    }

    /// The fixture window with other `ssh.exe` tools, to test the missing-ssh flow.
    ///
    /// @param tools the look-up and the install launcher.
    /// @return the window state.
    #[cfg(test)]
    pub fn with_fixtures_and_ssh(tools: OpenSshTools) -> MainWindow {
        let mut window = MainWindow::with_fixtures();
        window.ssh = SshSetup::new(tools);
        window
    }

    /// The main window with the user's profiles and `~/.ssh/config`.
    ///
    /// @param agent the built-in agent, started on the engine thread.
    /// @param saved_terminal the default terminal saved in `settings.toml`, if any.
    /// @param notify redraws the window, after a settings save or a change of the profile store
    ///   or `~/.ssh/config` on disk.
    /// @param places the app's store of last folders and bookmarks.
    /// @return the window state; problems reading the files show in the banner.
    pub fn load(
        agent: KeyAgent,
        saved_terminal: Option<TerminalKind>,
        notify: std::sync::Arc<dyn Fn() + Send + Sync>,
        places: Places,
    ) -> MainWindow {
        let home = penssh_core::paths::home_dir();
        let ssh_dir = penssh_core::paths::ssh_dir().unwrap_or_default();
        let config_file = penssh_core::paths::ssh_config_file();
        let store = match penssh_core::paths::profiles_file() {
            Some(path) => ProfileStore::open(path, KeySources::from_environment()),
            None => ProfileStore::in_memory(Vec::new()),
        };
        let config = match config_file.as_deref() {
            Some(path) => SshConfig::load(path, &ssh_dir, home.as_deref()),
            None => SshConfig::default(),
        };
        let config_to_watch = config_file.clone().map(|path| ConfigToWatch {
            path,
            ssh_dir,
            home,
            files: config.files(),
        });
        let file_watcher = FileWatcher::start(
            store.watch_target(),
            config_to_watch,
            CHECK_INTERVAL,
            std::sync::Arc::clone(&notify),
        );
        let source = Source::Files { config_file };
        let terminal = saved_terminal.unwrap_or_else(penssh_core::terminal::default_terminal);
        let mut window = MainWindow::new(
            source,
            store,
            config,
            agent,
            terminal,
            None,
            OpenSshTools::real(),
        );
        window.ssh.start_check();
        window.file_watcher = file_watcher;
        window.terminal_saved = saved_terminal.is_some();
        window.places = places;
        if let Some(path) = penssh_core::paths::settings_file() {
            window.settings = SettingsSaver::start(path, notify);
        }
        window.show_file_errors();
        window
    }

    /// Builds the window state.
    ///
    /// @param source where the data comes from.
    /// @param store the profiles.
    /// @param config the hosts of `~/.ssh/config`.
    /// @param agent the built-in agent.
    /// @param default_terminal the terminal of every terminal PenSSH opens (Settings).
    /// @param selected the selected profile id.
    /// @param ssh_tools the look-up for `ssh.exe` and the install launcher.
    /// @return the window state.
    fn new(
        source: Source,
        store: ProfileStore,
        config: SshConfig,
        agent: KeyAgent,
        default_terminal: TerminalKind,
        selected: Option<String>,
        ssh_tools: OpenSshTools,
    ) -> MainWindow {
        let agent_view = agent.snapshot();
        let record_links = matches!(source, Source::Fixtures);
        let settings_dialog = SettingsDialog::new(agent_view.lock_after, default_terminal);
        MainWindow {
            dialog: None,
            source,
            store,
            config,
            agent,
            agent_view,
            passphrase: String::new(),
            passphrase_id: egui::Id::NULL,
            remember_passphrase: false,
            focus_passphrase: false,
            focus_main_window: false,
            front_requested: false,
            prompt_seen: None,
            default_terminal,
            selected,
            search: String::new(),
            host_columns: hosts::ColumnState::default(),
            profile: ProfileDialog::default(),
            banner: None,
            agent_message_seen: None,
            profile_save: None,
            password_check: None,
            ssh: SshSetup::new(ssh_tools),
            menu: None,
            profile_menu: None,
            focus_search: false,
            focus_dialog: false,
            busy_windows: Vec::new(),
            open_windows: Vec::new(),
            file_watcher: FileWatcher::none(),
            launched: Vec::new(),
            about: about::AboutLinks::new(record_links),
            settings: SettingsSaver::none(),
            settings_dialog,
            terminal_saved: false,
            key_box: KeyBox::new(!record_links),
            config_open: ConfigOpen::new(record_links),
            unfinished: unfinished::Unfinished::default(),
            terminal_requests: Vec::new(),
            terminal_reports: Vec::new(),
            next_terminal_request: 0,
            places: Places::in_memory(PlacesData::default()),
            programs: OtherPrograms::inactive(),
            access: access::AccessState::default(),
            updates: Updater::fixed(UpdateView::not_available(Unavailable::ThisBuild)),
            restart: RestartRequest::default(),
            shown_update: updates::ShownState::default(),
            update_links: about::AboutLinks::new(record_links),
        }
    }

    /// Opens a dialog.
    ///
    /// @param dialog the dialog.
    pub fn open_dialog(&mut self, dialog: MainDialog) {
        self.dialog = Some(dialog);
        self.focus_dialog = true;
    }

    /// Opens the "Quit PenSSH?" dialog (screen 1.5).
    ///
    /// @param windows the SFTP windows with work left, one line each.
    pub fn ask_quit(&mut self, windows: Vec<BusyWindow>) {
        self.busy_windows = windows;
        self.open_dialog(MainDialog::QuitBusy);
    }

    /// Opens the "Quit PenSSH?" dialog for SFTP windows with nothing left to do (screen 1.5b).
    ///
    /// @param titles the open SFTP windows' titles, one line each.
    pub fn ask_quit_open(&mut self, titles: Vec<String>) {
        self.open_windows = titles;
        self.open_dialog(MainDialog::QuitOpen);
    }

    /// Draws the window and handles its input.
    ///
    /// @param ui the whole window.
    /// @return what the app has to do, if anything.
    pub fn show(&mut self, ui: &mut Ui) -> Option<MainAction> {
        let theme = theme();
        let whole = ui.max_rect();
        ui.painter().rect_filled(whole, 0.0, theme.paper);
        let mut action = None;
        self.take_file_changes();
        self.follow_other_programs();
        self.follow_access(ui.ctx());
        // A prompt of another program takes the window over; the dialog under it comes back when
        // it is answered or hidden.
        let access_open = self.access_dialog_shows();
        if access_open {
            self.menu = None;
        }
        self.poll_ssh(ui.ctx());
        self.agent_view = self.agent.snapshot();
        self.follow_prompt(ui.ctx());
        // After the prompt's focus: a window restored now is focused next frame.
        self.follow_front_request(ui.ctx());
        self.follow_key_box(ui.ctx());
        self.follow_config_open(ui.ctx());
        self.follow_update_links(ui.ctx());
        self.follow_profile_save(ui.ctx());
        self.follow_password_check(ui.ctx());
        self.follow_agent_message();
        self.take_terminal_outcomes();

        if self.dialog.is_none() && self.menu.is_none() && !access_open {
            let (find, escape) = ui.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::COMMAND, Key::F),
                    input.key_pressed(Key::Escape),
                )
            });
            if find {
                self.focus_search = true;
            }
            if escape && !self.search.is_empty() {
                self.search.clear();
            }
        }

        let menubar = Rect::from_min_size(whole.min, Vec2::new(whole.width(), 28.0));
        self.menu_bar(ui, menubar);
        let status = self.status_bar_state();
        let mut main = Rect::from_min_max(Pos2::new(whole.left(), menubar.bottom()), whole.max);
        if status != StatusBar::Hidden {
            let bar = Rect::from_min_max(
                Pos2::new(whole.left(), whole.bottom() - theme.pane_footer),
                whole.max,
            );
            main.max.y = bar.top();
            let clicks = draw_status_bar(ui, bar, &status, &self.programs_bar());
            if clicks.lock_all {
                self.agent.send(AgentCommand::LockAll);
                // Lock all also ends every grant of other programs (docs/spec.md, Milestone 11).
                self.programs
                    .send_access(penssh_core::other_programs::access::AccessCommand::EndGrants);
            }
            if clicks.open_requests {
                self.programs
                    .send_access(penssh_core::other_programs::access::AccessCommand::Show);
            }
            if clicks.activity {
                self.open_dialog(MainDialog::ProgramAccess);
            }
        }
        if let Some(open) = self.hosts_page(ui, main) {
            action = Some(open);
        }

        if access_open {
            self.show_access_dialog(ui.ctx());
        } else {
            match self.dialog {
                Some(MainDialog::Profile) => self.profile_dialog(ui.ctx()),
                Some(MainDialog::DeleteProfile) => self.delete_profile_dialog(ui.ctx()),
                Some(MainDialog::About) => self.about_dialog(ui.ctx()),
                Some(MainDialog::Settings) => self.settings_dialog(ui.ctx()),
                Some(MainDialog::ProgramAccess) => self.program_access_dialog(ui.ctx()),
                Some(MainDialog::Updates) => self.updates_dialog(ui.ctx()),
                Some(dialog @ (MainDialog::QuitBusy | MainDialog::QuitOpen)) => {
                    let answer = if dialog == MainDialog::QuitBusy {
                        let id = pen::id("quit-busy-dialog");
                        quit::quit_busy_dialog(ui.ctx(), id, &self.busy_windows)
                    } else {
                        let id = pen::id("quit-open-dialog");
                        quit::quit_open_dialog(ui.ctx(), id, &self.open_windows)
                    };
                    match answer {
                        Some(QuitAnswer::Quit) => {
                            self.dialog = None;
                            action = Some(MainAction::QuitNow);
                        }
                        Some(QuitAnswer::Cancel) => self.dialog = None,
                        None => {}
                    }
                }
                None => {
                    if let Some(prompt) = self.agent_view.prompt.clone() {
                        self.unlock_dialog(ui.ctx(), &prompt);
                    }
                }
            }
        }
        if let Some(menu_action) = self.show_menu(ui.ctx()) {
            action = Some(menu_action);
        }
        action
    }

    /// Opens the ssh config file in the user's editor, off the UI thread (the Open
    /// ~/.ssh/config button and File > Open SSH config…). Nothing happens when the file does
    /// not exist: both are off then, and PenSSH never creates the file.
    pub fn open_ssh_config(&mut self) {
        if !self.config.exists {
            return;
        }
        let path = match &self.source {
            Source::Files { config_file, .. } => config_file.clone(),
            Source::Fixtures => Some(PathBuf::from(r"C:\Users\dev\.ssh\config")),
        };
        if let Some(path) = path {
            self.config_open.open(path);
        }
    }

    /// Shows a new message of the agent (a Credential Manager or public key file problem) in the
    /// error banner. The same message is shown once; a message that goes away and comes back shows
    /// again.
    fn follow_agent_message(&mut self) {
        let message = self.agent_view.message.clone();
        if message == self.agent_message_seen {
            return;
        }
        if let Some(text) = message.as_ref() {
            self.banner = Some(Banner {
                title: "The key agent reported a problem.".to_owned(),
                detail: text.clone(),
            });
        }
        self.agent_message_seen = message;
    }

    /// Takes the answer of the open call: a failure shows in the error banner.
    ///
    /// @param ctx the egui context, redrawn while the call runs.
    fn follow_config_open(&mut self, ctx: &egui::Context) {
        let poll = self.config_open.poll();
        if let Some(reason) = poll.failure {
            self.banner = Some(Banner {
                title: "Could not open ~/.ssh/config.".to_owned(),
                detail: reason,
            });
        }
        if poll.running {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Takes the answers of the `ssh.exe` check and install, and keeps the page redrawing while
    /// they are on the way or the green note shows.
    ///
    /// @param ctx the egui context.
    fn poll_ssh(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|input| input.time);
        if self.ssh.poll(now) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        for terminal in self.ssh.take_ready_terminals() {
            self.run_terminal(&terminal.name, terminal.command, terminal.origin);
        }
    }

    /// Takes the profile store and `~/.ssh/config` read again by the core watcher after they
    /// changed on disk. The watcher redraws the window when it has something; nothing is checked
    /// here.
    fn take_file_changes(&mut self) {
        let mut changed = false;
        for change in self.file_watcher.take() {
            match change {
                FileChange::Profiles(read) => changed |= self.store.take_read(read),
                FileChange::Config(config) => {
                    self.take_config(config);
                    changed = true;
                }
            }
        }
        if changed {
            self.show_file_errors();
        }
    }

    /// Uses the control pipe and the config writer for other programs (the app starts them on
    /// the engine thread).
    ///
    /// @param programs the started handle.
    pub fn set_other_programs(&mut self, programs: OtherPrograms) {
        self.programs = programs;
    }

    /// Wipes the unlocked keys and the kept passwords and ends the grants of other programs. Call
    /// it when the engine has stopped.
    pub fn wipe_secrets(&mut self) {
        self.agent.wipe_keys();
        self.programs
            .send_access(penssh_core::other_programs::access::AccessCommand::EndGrants);
    }

    /// Sets the widths of the host list columns, as the file had them at start.
    ///
    /// @param columns the widths.
    pub fn set_host_columns(&mut self, columns: HostColumns) {
        self.host_columns.set(columns);
    }

    /// Takes the widths a finished drag of a column handle changed.
    ///
    /// @return the widths to save, once per finished drag that changed a width.
    pub fn take_host_columns_to_save(&mut self) -> Option<HostColumns> {
        self.host_columns.take_to_save()
    }

    /// The widths of the host list columns (tests).
    ///
    /// @return the widths.
    #[cfg(test)]
    pub fn host_columns(&self) -> HostColumns {
        self.host_columns.widths()
    }

    /// How many profile lists the config writer for other programs has handled (tests).
    ///
    /// @return the count.
    #[cfg(test)]
    pub fn config_writes_handled(&self) -> u64 {
        self.programs.config_writes_handled()
    }

    /// Hands the profiles to other programs (the control pipe and the generated ssh config,
    /// written again when they changed) and shows a control pipe that could not be made, or a
    /// failed config write (once per reason), in the banner (1.1c) when the banner is free. A
    /// profile file that cannot be read hands over nothing, so the generated config keeps its
    /// hosts.
    fn follow_other_programs(&mut self) {
        if self.store.load_error().is_none() {
            self.programs.set_profiles(self.store.profiles());
        }
        if self.banner.is_none()
            && let Some(problem) = self.programs.take_problem()
        {
            self.banner = Some(Banner {
                title: problem.title,
                detail: problem.detail,
            });
        }
    }

    /// Brings the main window to the front after `penssh open` asked for it: shown and restored
    /// now, focused next frame (winit restores it on its own thread, and ignores Focus while it
    /// is minimized). The app also calls this while the window is minimized, when no frame is
    /// drawn.
    ///
    /// @param ctx the egui context.
    pub fn follow_front_request(&mut self, ctx: &egui::Context) {
        if !self.programs.take_front_request() {
            return;
        }
        // A prompt of other programs also flashes the taskbar button until PenSSH is in front.
        if self.programs.access_view().waiting() > 0 {
            crate::win::flash_taskbar(penssh_core::DISPLAY_NAME);
        }
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(
            egui::ViewportId::ROOT,
            egui::ViewportCommand::Minimized(false),
        );
        self.focus_main_window = true;
        self.front_requested = true;
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    /// Takes `~/.ssh/config` read again after a change on disk.
    ///
    /// @param config the config the watcher read.
    fn take_config(&mut self, mut config: SshConfig) {
        // A file that cannot be read keeps the hosts read before.
        if config.error.is_some() && config.hosts.is_empty() {
            config.hosts = std::mem::take(&mut self.config.hosts);
        }
        self.config = config;
    }

    /// Puts a read error of the profile store or `~/.ssh/config` in the banner.
    fn show_file_errors(&mut self) {
        if let Some(error) = self.store.load_error() {
            self.banner = Some(Banner {
                title: "Your profiles could not be read.".to_owned(),
                detail: error.to_string(),
            });
        } else if let Some(error) = self.config.error.as_ref() {
            self.banner = Some(Banner {
                title: "~/.ssh/config could not be read completely.".to_owned(),
                detail: error.clone(),
            });
        }
    }
}

/// Draws a labelled field the width of the dialog.
///
/// @param ui the dialog body.
/// @param label the label.
/// @param control the control and its hint.
fn field(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        pen::field_label(ui, label);
        control(ui);
    });
}

/// Draws a labelled field of a given width, for fields side by side.
///
/// @param ui the row.
/// @param width the field width.
/// @param label the label.
/// @param control the control.
fn field_width(ui: &mut Ui, width: f32, label: &str, control: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 5.0;
            pen::field_label(ui, label);
            control(ui);
        },
    );
}
