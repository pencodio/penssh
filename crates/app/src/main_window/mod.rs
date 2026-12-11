// Design screens: 1.1, 1.1b, 1.1c, 1.1d, 1.1e, 1.1f, 1.1g, 1.1h (menu bar, window layout and status
// bar, with the programs part of 1.8g and 1.9), 1.2, 1.2b, 1.2c (dialogs), 1.4, 1.4b, 1.5, 1.6, 1.6b,
// 1.7, 1.7b (status bar; 1.7c to 1.7f are in settings.rs); its
// drop-down lists look like 2.6c.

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
mod hosts;
mod key_field;
pub mod quit;
mod settings;
mod settings_programs;
mod ssh_setup;
mod unfinished;
mod unlock;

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
use penssh_core::profiles::{FieldErrors, ProfileFields};
use penssh_core::ssh::plan::HostRef;
use penssh_core::terminal::{TerminalCommand, TerminalKind};

use crate::main_window::config_open::ConfigOpen;
use crate::main_window::key_field::KeyBox;
use crate::main_window::quit::{BusyWindow, QuitAnswer};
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
    /// Lock time and default terminal (screen 1.7).
    Settings,
    /// The Program access log (screen 1.9).
    ProgramAccess,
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
    /// The terminal list of the profile dialog.
    Terminal,
}

/// The File menu lines, in order.
mod file_menu {
    pub const NEW_PROFILE: usize = 0;
    pub const OPEN_SSH_CONFIG: usize = 1;
    pub const SETTINGS: usize = 2;
    pub const PROGRAM_ACCESS: usize = 3;
    pub const QUIT: usize = 5;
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
        /// `~/.ssh`, where relative `Include` paths start.
        ssh_dir: PathBuf,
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
}

/// How often the profile store and `~/.ssh/config` are checked for changes, in seconds.
const FILE_CHECK_SECONDS: f64 = 1.0;

/// Everything the main window shows.
pub struct MainWindow {
    pub dialog: Option<MainDialog>,
    source: Source,
    pub store: ProfileStore,
    pub config: SshConfig,
    /// The built-in agent, and what it showed at the start of this frame.
    pub agent: KeyAgent,
    agent_view: AgentSnapshot,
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
    /// The terminal of config hosts and new profiles.
    default_terminal: TerminalKind,
    /// The selected profile, by id.
    pub selected: Option<String>,
    pub search: String,
    pub profile: ProfileDialog,
    pub banner: Option<Banner>,
    /// The last agent message that went to the banner, so it shows once.
    agent_message_seen: Option<String>,
    /// The answer of the thread saving the profile dialog, while it runs.
    profile_save: Option<std::sync::mpsc::Receiver<hosts::SaveAnswer>>,
    /// `ssh.exe` missing: its banner, the install button and the note after the install.
    ssh: SshSetup,
    /// The open list or menu, and where.
    menu: Option<(OpenList, Menu)>,
    /// Put the keyboard in the search box next frame.
    pub focus_search: bool,
    /// The dialog's first field gets the keyboard when the dialog opens.
    focus_dialog: bool,
    /// The SFTP windows with work left that the Quit dialog lists.
    busy_windows: Vec<BusyWindow>,
    /// When the files were last checked for changes (egui time, seconds).
    last_file_check: f64,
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
    /// Terminals waiting for their key in the agent: request id and profile id.
    terminal_requests: Vec<(u64, String)>,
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
    /// @param notify redraws the window, after a settings save.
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
        let source = Source::Files {
            config_file,
            ssh_dir,
        };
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
    /// @param default_terminal the terminal of config hosts and new profiles.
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
            profile: ProfileDialog::default(),
            banner: None,
            agent_message_seen: None,
            profile_save: None,
            ssh: SshSetup::new(ssh_tools),
            menu: None,
            focus_search: false,
            focus_dialog: false,
            busy_windows: Vec::new(),
            last_file_check: 0.0,
            launched: Vec::new(),
            about: about::AboutLinks::new(record_links),
            settings: SettingsSaver::none(),
            settings_dialog,
            terminal_saved: false,
            key_box: KeyBox::new(!record_links),
            config_open: ConfigOpen::new(record_links),
            unfinished: unfinished::Unfinished::default(),
            terminal_requests: Vec::new(),
            next_terminal_request: 0,
            places: Places::in_memory(PlacesData::default()),
            programs: OtherPrograms::inactive(),
            access: access::AccessState::default(),
        }
    }

    /// Starts the `ssh.exe` check the way the start of the app does (tests).
    #[cfg(test)]
    pub fn start_ssh_check(&mut self) {
        self.ssh.start_check();
    }

    /// The ssh-missing banner and its button as drawn now (tests).
    ///
    /// @return None when no such banner shows.
    #[cfg(test)]
    pub fn ssh_banner(&self) -> Option<(Banner, ssh_setup::BannerButton)> {
        self.ssh.banner()
    }

    /// The green note after an install, as drawn now (tests).
    ///
    /// @return the text while it shows.
    #[cfg(test)]
    pub fn ssh_note(&self) -> Option<&'static str> {
        self.ssh.installed_note()
    }

    /// Whether the Unlock key dialog's passphrase field is empty (tests).
    ///
    /// @return true when it holds no text.
    #[cfg(test)]
    pub fn passphrase_is_empty(&self) -> bool {
        self.passphrase.is_empty()
    }

    /// Takes a file as if it was chosen in the picker of Import key… (tests).
    ///
    /// @param file the file.
    #[cfg(test)]
    pub fn choose_key_file(&self, file: &std::path::Path) {
        self.key_box.choose(file);
    }

    /// What the Key field knows about the key now (tests).
    ///
    /// @return the details, once read.
    #[cfg(test)]
    pub fn key_details(&self) -> Option<&penssh_core::agent::key_info::KeyInfo> {
        self.key_box.info.as_ref()
    }

    /// The red line under the Key box (tests).
    ///
    /// @return the text, if any.
    #[cfg(test)]
    pub fn key_message(&self) -> Option<&str> {
        self.key_box.message.as_deref()
    }

    /// The fingerprints whose saved passphrase Forget asked to delete (tests; fixtures only note
    /// the call).
    ///
    /// @return the fingerprints in order.
    #[cfg(test)]
    pub fn forgotten_passphrases(&self) -> Vec<String> {
        self.key_box
            .forgotten
            .lock()
            .map(|calls| calls.clone())
            .unwrap_or_default()
    }

    /// How often the picker of Import key… and Change… was asked for (tests).
    ///
    /// @return the count; fixtures never open it.
    #[cfg(test)]
    pub fn key_picks(&self) -> usize {
        self.key_box.picks
    }

    /// The files `~/.ssh/config` was asked to be opened for while showing fixtures (tests).
    ///
    /// @return the paths, in order.
    #[cfg(test)]
    pub fn config_opens(&self) -> &[PathBuf] {
        &self.config_open.recorded
    }

    /// The Settings dialog's values (tests).
    ///
    /// @return the dialog state.
    #[cfg(test)]
    pub fn settings_values(&self) -> &SettingsDialog {
        &self.settings_dialog
    }

    /// Shows the Settings dialog as if a Save were still waiting for its answer (tests).
    #[cfg(test)]
    pub fn mark_settings_saving(&mut self) {
        self.settings.pretend_pending();
        self.settings_dialog.saving = true;
    }

    /// Makes the window write `settings.toml` at a path, as a real start does (tests).
    ///
    /// @param path the file.
    #[cfg(test)]
    pub fn save_settings_at(&mut self, path: PathBuf) {
        self.settings = SettingsSaver::start(path, std::sync::Arc::new(|| {}));
    }

    /// The default terminal of config hosts and new profiles (tests).
    ///
    /// @return the kind.
    #[cfg(test)]
    pub fn default_terminal(&self) -> TerminalKind {
        self.default_terminal
    }

    /// Opens a dialog.
    ///
    /// @param dialog the dialog.
    pub fn open_dialog(&mut self, dialog: MainDialog) {
        self.dialog = Some(dialog);
        self.focus_dialog = true;
    }

    /// Puts the window in the state of a design screen.
    ///
    /// @param screen the screen number: 1.1 to 1.4.
    /// @return false when it is not a main window screen.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_screen(&mut self, screen: &str) -> bool {
        match screen {
            "1.1" => {}
            "1.1b" => "st".clone_into(&mut self.search),
            "1.1h" => self.unfinished.show_hosts(fixtures::left_over_hosts()),
            "1.1c" => {
                self.banner = Some(Banner {
                    title: "Could not open a terminal for web-01.".to_owned(),
                    detail: penssh_core::terminal::TerminalError::NotFound {
                        terminal: TerminalKind::WindowsTerminal.label(),
                        program: TerminalKind::WindowsTerminal.program(),
                    }
                    .to_string(),
                });
            }
            "1.1d" => self
                .ssh
                .show_state(Some(ssh_setup::SshPhase::Missing), false),
            "1.1e" => self
                .ssh
                .show_state(Some(ssh_setup::SshPhase::Installing), false),
            "1.1f" => self.ssh.show_state(
                Some(ssh_setup::SshPhase::Failed(
                    penssh_core::openssh::REASON_DECLINED,
                )),
                false,
            ),
            "1.1g" => self.ssh.show_state(None, true),
            "1.2" => {
                self.open_edit_profile(1);
                // The mockup keeps the first profile selected behind the dialog.
                self.selected = self
                    .store
                    .profiles()
                    .first()
                    .map(|profile| profile.id.clone());
            }
            "1.2b" => {
                self.open_new_profile();
                let fields = &mut self.profile.fields;
                "web-03".clone_into(&mut fields.name);
                "22x".clone_into(&mut fields.port);
                "deploy".clone_into(&mut fields.user);
                self.save_profile_now();
            }
            "1.2d" => {
                // db-backup logs in with a password that is saved.
                self.open_edit_profile(2);
                self.selected = self
                    .store
                    .profiles()
                    .first()
                    .map(|profile| profile.id.clone());
            }
            "1.2e" => {
                self.lock_every_key();
                self.open_new_profile();
                let fields = &mut self.profile.fields;
                "web-02".clone_into(&mut fields.name);
                "web-02.example.com".clone_into(&mut fields.host);
                "deploy".clone_into(&mut fields.user);
            }
            "1.2f" => {
                // storage: a locked .ppk key whose passphrase is saved.
                self.open_edit_profile(3);
                self.selected = self
                    .store
                    .profiles()
                    .first()
                    .map(|profile| profile.id.clone());
            }
            "1.2c" => {
                self.open_edit_profile(0);
                self.open_dialog(MainDialog::DeleteProfile);
            }
            "1.6" | "1.6b" => {
                let wrong = screen == "1.6b";
                if !wrong {
                    // Fixture text: twelve characters typed, as the mockup shows.
                    "fixture-text".clone_into(&mut self.passphrase);
                }
                self.lock_every_key();
                self.agent.edit_fixed(|snapshot| {
                    snapshot.prompt = Some(fixtures::terminal_unlock_prompt(wrong));
                });
            }
            "1.7" | "1.7c" | "1.7d" | "1.7e" | "1.7f" => self.show_settings_screen(screen),
            "1.7b" => {
                self.agent.edit_fixed(|snapshot| {
                    snapshot.status = AgentStatus::NotRunning(
                        "Another PenSSH already uses the agent pipe.".to_owned(),
                    );
                    for key in &mut snapshot.keys {
                        key.state = penssh_core::agent::KeyState::Locked;
                    }
                });
            }
            "1.4" => self.open_dialog(MainDialog::About),
            "1.4b" => {
                self.open_dialog(MainDialog::About);
                self.about.note = Some(about::MISSING_NOTE.to_owned());
            }
            "1.5" => {
                self.ask_quit(vec![
                    BusyWindow {
                        title: "web-01".to_owned(),
                        transfers: 3,
                        editing: 1,
                    },
                    BusyWindow {
                        title: "storage".to_owned(),
                        transfers: 1,
                        editing: 0,
                    },
                ]);
            }
            other => return self.show_access_screen(other),
        }
        true
    }

    /// Opens the "Quit PenSSH?" dialog (screen 1.5).
    ///
    /// @param windows the SFTP windows with work left, one line each.
    pub fn ask_quit(&mut self, windows: Vec<BusyWindow>) {
        self.busy_windows = windows;
        self.open_dialog(MainDialog::QuitBusy);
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
        self.check_files(ui.ctx());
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
        self.follow_profile_save(ui.ctx());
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
                Some(MainDialog::QuitBusy) => {
                    let id = pen::id("quit-busy-dialog");
                    match quit::quit_busy_dialog(ui.ctx(), id, &self.busy_windows) {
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

    /// What the status bar shows now.
    ///
    /// @return the state of the bar for the agent's snapshot of this frame. While no key is
    ///   unlocked, the bar still shows when a program is allowed or a request waits.
    pub fn status_bar_state(&self) -> StatusBar {
        let state = status_bar_for(&self.agent_view, std::time::Instant::now());
        let programs = self.programs_bar();
        if state == StatusBar::Hidden && (programs.allowed > 0 || programs.waiting > 0) {
            return StatusBar::NoKey;
        }
        state
    }

    /// What the status bar says about other programs. A request is named in the bar while its
    /// dialog is hidden (Escape or the close button): with the dialog up, the dialog is the
    /// reminder and the bar stays as it is.
    ///
    /// @return how many programs are allowed and how many prompts wait behind a hidden dialog.
    pub fn programs_bar(&self) -> ProgramsBar {
        let view = &self.access.view;
        ProgramsBar {
            allowed: view.programs_allowed(),
            waiting: if view.hidden { view.waiting() } else { 0 },
        }
    }

    /// Locks every fixture key, as the mockups without a status bar need (fixtures only).
    #[cfg(any(test, feature = "design-preview"))]
    fn lock_every_key(&mut self) {
        self.agent.edit_fixed(|snapshot| {
            for key in &mut snapshot.keys {
                key.state = penssh_core::agent::KeyState::Locked;
            }
        });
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
            self.run_terminal(&terminal.name, terminal.command);
        }
    }

    /// Reads the profile store and `~/.ssh/config` again when they changed on disk. Runs every
    /// second, also while nothing else happens.
    ///
    /// @param ctx the egui context.
    fn check_files(&mut self, ctx: &egui::Context) {
        if matches!(self.source, Source::Fixtures) {
            return;
        }
        let now = ctx.input(|input| input.time);
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(FILE_CHECK_SECONDS));
        if now - self.last_file_check < FILE_CHECK_SECONDS {
            return;
        }
        self.last_file_check = now;
        let profiles_changed = self.store.reload_if_changed();
        let config_changed = self.config.changed();
        if config_changed {
            self.read_config();
        }
        if profiles_changed || config_changed {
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

    /// Reads `~/.ssh/config` again after a change on disk.
    fn read_config(&mut self) {
        let Source::Files {
            config_file: Some(path),
            ssh_dir,
        } = &self.source
        else {
            return;
        };
        let home = penssh_core::paths::home_dir();
        let mut config = SshConfig::load(path, ssh_dir, home.as_deref());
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

    // ------------------------------------------------------------------ menu bar

    /// Draws the menu bar (File, Help).
    ///
    /// @param ui the window.
    /// @param rect the bar.
    fn menu_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        ui.painter().rect_filled(rect, 0.0, theme.surface);
        pen::hline(
            ui,
            rect.left(),
            rect.right(),
            rect.bottom() - 1.0,
            theme.line,
        );
        let mut x = rect.left() + 6.0;
        for (name, list) in [("File", OpenList::File), ("Help", OpenList::Help)] {
            let galley = ui
                .painter()
                .layout_no_wrap(name.to_owned(), theme.body(13.0), theme.ink);
            let item = Rect::from_min_size(
                Pos2::new(x, rect.top() + 3.0),
                Vec2::new(galley.size().x + 18.0, rect.height() - 7.0),
            );
            let response = ui.interact(item, ui.scope_id().with(("menubar", name)), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            let open = self.menu.as_ref().is_some_and(|(open, _)| *open == list);
            if open || response.hovered() {
                ui.painter().rect_filled(item, 5.0, theme.chip);
            }
            ui.painter().galley(
                Pos2::new(item.left() + 9.0, item.center().y - galley.size().y / 2.0),
                galley,
                theme.ink,
            );
            if response.clicked() {
                let items = match list {
                    OpenList::File => self.file_menu_items(),
                    _ => vec![MenuItem::new("About PenSSH", "", Some(Icon::Info))],
                };
                self.menu = Some((
                    list,
                    Menu::new(
                        ui.ctx(),
                        Pos2::new(item.left(), rect.bottom() + 2.0),
                        200.0,
                        items,
                    ),
                ));
            }
            x = item.right() + 2.0;
        }
    }

    /// The lines of the File menu: New profile, Open SSH config…, Settings…, Program access…, a
    /// separator and Quit. Open SSH config… is off, with its tooltip, while `~/.ssh/config` does not exist.
    ///
    /// @return the lines.
    fn file_menu_items(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::new("New profile", "", Some(Icon::Plus)),
            MenuItem::new("Open SSH config…", "", Some(Icon::File))
                .off_when(!self.config.exists, config_open::MISSING_TOOLTIP),
            MenuItem::new("Settings…", "", Some(Icon::Settings)),
            MenuItem::new("Program access…", "", Some(Icon::Shield)),
            MenuItem::separator(),
            MenuItem::new("Quit", "", None),
        ]
    }

    // ------------------------------------------------------------------ dialogs and lists

    /// Draws the About dialog (screen 1.4).
    ///
    /// @param ctx the egui context.
    fn about_dialog(&mut self, ctx: &egui::Context) {
        let theme = theme();
        if self.about.poll() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let mut close = false;
        let head = Head {
            badge: Badge::Logo,
            title: penssh_core::DISPLAY_NAME,
            subtitle: &[],
        };
        let escape = dialog::show(
            ctx,
            pen::id("about-dialog"),
            460.0,
            &head,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let version = format!(
                        "Version {} · MIT License · © 2026 trananhmanh89",
                        env!("CARGO_PKG_VERSION")
                    );
                    pen::text(ui, &version, theme.body(13.0), theme.ink);
                    pen::text(
                        ui,
                        "An SSH profile manager and two-pane SFTP client for Windows.",
                        theme.body(12.0),
                        theme.muted,
                    );
                });
                pen::note(ui, None, theme.subtle, None, |ui| {
                    pen::wrapped(
                        ui,
                        "Contains code based on e-sh (github.com/Nexetry/e-sh), Copyright (c) 2026 Nexetry, MIT License. \
                         Built with egui (MIT or Apache-2.0). Fonts: Noto Sans, SIL Open Font License 1.1.",
                        theme.body(12.0),
                        theme.ink2,
                    );
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    let licences =
                        pen::link(ui, "Third-party licences", theme.body(12.0), theme.primary);
                    if licences.clicked() {
                        self.about.open_notices();
                    }
                    let project = pen::link(
                        ui,
                        "github.com/trananhmanh89/penssh",
                        theme.body(12.0),
                        theme.primary,
                    );
                    if project.clicked() {
                        self.about.open_project();
                    }
                });
                if let Some(note) = &self.about.note {
                    pen::note(
                        ui,
                        Some((Icon::Warn, theme.warn_text)),
                        theme.warn_box,
                        None,
                        |ui| {
                            let line = pen::wrapped(ui, note, theme.body(12.0), theme.warn_text);
                            line.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::Role::Label, true, note)
                            });
                        },
                    );
                }
            },
            |ui| {
                dialog::right_side(ui, |ui| {
                    if Button::primary("Close").show(ui).clicked() {
                        close = true;
                    }
                });
            },
        );
        if close || escape {
            self.dialog = None;
            self.about.close();
        }
    }

    /// Draws the open menu or list and carries out a chosen line.
    ///
    /// @param ctx the egui context.
    /// @return what the app has to do, if anything.
    fn show_menu(&mut self, ctx: &egui::Context) -> Option<MainAction> {
        let (list, menu) = self.menu.as_ref()?;
        let list = *list;
        match menu.show(ctx, pen::id("main-menu")) {
            MenuOutcome::Open => None,
            MenuOutcome::Closed => {
                self.menu = None;
                None
            }
            MenuOutcome::Chosen(index) => {
                self.menu = None;
                match list {
                    OpenList::LockAfter => {
                        if let Some(choice) = LockAfter::ALL.get(index) {
                            self.settings_dialog.lock_after = *choice;
                        }
                    }
                    OpenList::SettingsTerminal => {
                        if let Some(kind) = TerminalKind::ALL.get(index) {
                            self.settings_dialog.terminal = *kind;
                        }
                    }
                    OpenList::Terminal => {
                        if let Some(kind) = TerminalKind::ALL.get(index) {
                            self.profile.fields.terminal = Some(*kind);
                        }
                    }
                    OpenList::Help => self.open_dialog(MainDialog::About),
                    OpenList::File => match index {
                        file_menu::NEW_PROFILE => self.open_new_profile(),
                        file_menu::OPEN_SSH_CONFIG => self.open_ssh_config(),
                        file_menu::SETTINGS => self.open_settings(),
                        file_menu::PROGRAM_ACCESS => self.open_dialog(MainDialog::ProgramAccess),
                        file_menu::QUIT => return Some(MainAction::Quit),
                        _ => {}
                    },
                }
                None
            }
        }
    }
}

/// What the status bar at the bottom of the window shows (screens 1.1, 1.7b, 1.8g and 1.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusBar {
    /// No key is unlocked, the agent runs and no other program is involved: no bar.
    Hidden,
    /// Keys are unlocked: the green dot, the count and Lock all.
    Unlocked {
        /// How many keys are unlocked.
        count: usize,
        /// The minutes until the first of them locks, rounded up; None when none ever locks
        /// ("Until PenSSH closes").
        first_locks_in: Option<u64>,
    },
    /// No key is unlocked, but a program is allowed or a request waits: the green dot and "No
    /// key unlocked".
    NoKey,
    /// The agent pipe could not be created: the red dot and the reason.
    AgentDown {
        /// Why, as the agent said it.
        reason: String,
    },
}

/// What the status bar says about other programs (screens 1.8g and 1.9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramsBar {
    /// How many programs have an active grant: "· 1 program allowed".
    pub allowed: usize,
    /// How many prompts wait: "1 access request waiting".
    pub waiting: usize,
}

/// What a click in the status bar asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct StatusClicks {
    /// Lock all.
    lock_all: bool,
    /// Open: show the hidden dialog of waiting requests again.
    open_requests: bool,
    /// Activity: open the Program access log.
    activity: bool,
}

/// Works out what the status bar shows.
///
/// @param snapshot what the agent showed this frame.
/// @param now the current time.
/// @return the bar's state.
pub fn status_bar_for(snapshot: &AgentSnapshot, now: std::time::Instant) -> StatusBar {
    if let AgentStatus::NotRunning(reason) = &snapshot.status {
        return StatusBar::AgentDown {
            reason: reason.clone(),
        };
    }
    let count = snapshot.unlocked_count();
    if count == 0 {
        return StatusBar::Hidden;
    }
    let first_locks_in = snapshot
        .keys
        .iter()
        .filter_map(|key| key.minutes_left(now))
        .min();
    StatusBar::Unlocked {
        count,
        first_locks_in,
    }
}

/// The key part of the status bar: the text after the dot, and the minutes until a key locks.
///
/// @param state the bar's state.
/// @return the text, the minutes and whether the text says "locks" (one key) rather than "the
///   first locks" (several).
fn keys_part(state: &StatusBar) -> (String, Option<u64>, bool) {
    match state {
        StatusBar::Unlocked {
            count: 1,
            first_locks_in,
        } => ("1 key unlocked".to_owned(), *first_locks_in, true),
        StatusBar::Unlocked {
            count,
            first_locks_in,
        } => (format!("{count} keys unlocked"), *first_locks_in, false),
        _ => ("No key unlocked".to_owned(), None, true),
    }
}

/// Draws the status bar: white, a line on top, 12 pt text.
///
/// @param ui the window.
/// @param rect the bar.
/// @param state what to show of the keys.
/// @param programs what to show of other programs.
/// @return what was clicked.
fn draw_status_bar(
    ui: &mut Ui,
    rect: Rect,
    state: &StatusBar,
    programs: &ProgramsBar,
) -> StatusClicks {
    let theme = theme();
    ui.painter().rect_filled(rect, 0.0, theme.surface);
    pen::hline(ui, rect.left(), rect.right(), rect.top(), theme.line);
    let mut clicks = StatusClicks::default();
    let left = rect.left() + 12.0;
    match state {
        StatusBar::Hidden => {}
        StatusBar::Unlocked { .. } | StatusBar::NoKey => {
            draw_status_dot(ui, rect, left, theme.ok);
            let (text, minutes, single) = keys_part(state);
            let used = pen::paint_text(
                ui,
                Pos2::new(left + 16.0, rect.center().y),
                &text,
                theme.body(12.0),
                theme.ink,
            );
            let mut right = used.right();
            let mut muted = Vec::new();
            if let Some(minutes) = minutes {
                muted.push(if single {
                    format!("· locks in {minutes} min")
                } else {
                    format!("· the first locks in {minutes} min")
                });
            }
            if programs.allowed > 0 {
                muted.push(access::allowed_text(programs.allowed));
            }
            if programs.waiting > 0
                && let Some(last) = muted.last_mut()
            {
                // The waiting part follows the muted ones after a separator.
                last.push_str(" ·");
            }
            for note in &muted {
                right = pen::paint_text(
                    ui,
                    Pos2::new(right + 8.0, rect.center().y),
                    note,
                    theme.body(12.0),
                    theme.muted,
                )
                .right();
            }
            if programs.waiting > 0 {
                right = pen::paint_text(
                    ui,
                    Pos2::new(right + 8.0, rect.center().y),
                    &access::waiting_text(programs.waiting),
                    theme.body(12.0),
                    theme.warn_text,
                )
                .right();
            }
            let slot = Rect::from_min_max(
                Pos2::new(right + 8.0, rect.top()),
                Pos2::new(rect.right() - 12.0, rect.bottom()),
            );
            let keys_unlocked = matches!(state, StatusBar::Unlocked { .. });
            pen::place(ui, slot, pen::row(), "status-buttons", |ui| {
                if programs.waiting > 0 {
                    clicks.open_requests = Button::new("Open")
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked();
                }
                if programs.waiting > 0 || programs.allowed > 0 {
                    clicks.activity = Button::new("Activity")
                        .icon(Icon::Shield)
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked();
                }
                if keys_unlocked || programs.allowed > 0 {
                    clicks.lock_all = Button::new("Lock all")
                        .icon(Icon::Lock)
                        .size(ButtonSize::Tiny)
                        .show(ui)
                        .clicked();
                }
            });
        }
        StatusBar::AgentDown { reason } => {
            draw_status_dot(ui, rect, left, theme.error_dot);
            let title = pen::paint_text(
                ui,
                Pos2::new(left + 16.0, rect.center().y),
                "Agent not running.",
                theme.bold(12.0),
                theme.error_text,
            );
            let detail = format!(
                "{}; terminals ask for passphrases.",
                reason.trim_end_matches('.')
            );
            let x = title.right() + 8.0;
            let galley = pen::elided(ui, &detail, theme.body(12.0), rect.right() - 12.0 - x);
            ui.painter().galley(
                Pos2::new(x, rect.center().y - galley.size().y / 2.0),
                galley,
                theme.muted,
            );
        }
    }
    clicks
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

/// Draws the round dot at the left of the status bar.
///
/// @param ui the window.
/// @param bar the status bar.
/// @param x the left edge of the dot's box.
/// @param color the dot's colour.
fn draw_status_dot(ui: &Ui, bar: Rect, x: f32, color: egui::Color32) {
    ui.painter()
        .circle_filled(Pos2::new(x + 4.0, bar.center().y), 4.0, color);
}
