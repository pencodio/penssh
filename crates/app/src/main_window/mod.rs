// Design screens: 1.1, 1.1b, 1.1c, 1.1d, 1.1e, 1.1f, 1.1g, 1.2, 1.2b, 1.2c, 1.3, 1.3b, 1.3c, 1.3d, 1.4, 1.4b, 1.5; its drop-down lists look like 2.6c.

//! The main window: the menu bar, the sidebar with the agent card, the Hosts and Keys pages, and
//! the profile, Unlock key and About dialogs. The Hosts page and the profile dialogs are in
//! `hosts.rs`, the Keys page and the Unlock key dialog in `keys.rs`.
//!
//! The Hosts page shows the profile store and `~/.ssh/config` from `penssh_core`; the Keys page
//! and the agent card show the built-in agent's snapshot.

pub mod about;
mod hosts;
mod keys;
pub mod quit;
mod ssh_setup;

use std::path::PathBuf;

use eframe::egui::{self, Color32, Key, Pos2, Rect, Sense, Ui, Vec2};
use penssh_core::agent::{AgentCommand, AgentSnapshot, AgentStatus, KeyAgent, LockAfter};
#[cfg(any(test, feature = "design-preview"))]
use penssh_core::fixtures;
use penssh_core::openssh::OpenSshTools;
use penssh_core::profiles::ssh_config::SshConfig;
use penssh_core::profiles::store::{KeySources, ProfileStore};
use penssh_core::profiles::{FieldErrors, ProfileFields};
use penssh_core::settings::{SettingsChange, SettingsWriter};
use penssh_core::ssh::plan::HostRef;
use penssh_core::terminal::{TerminalCommand, TerminalKind};

use crate::main_window::quit::{BusyWindow, QuitAnswer};
use crate::main_window::ssh_setup::SshSetup;
use crate::ui::dialog::{self, Badge, Head};
use crate::ui::icons::Icon;
use crate::ui::menu::{Menu, MenuItem, MenuOutcome};
use crate::ui::pen::{self, Button};
use crate::ui::theme::theme;

/// The pages of the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Hosts,
    Keys,
    Settings,
}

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
}

/// Which list or menu is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenList {
    File,
    View,
    Help,
    LockAfter,
    Terminal,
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
    pub page: Page,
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
    /// The main window was restored for a terminal's passphrase dialog; focus it next frame.
    focus_main_window: bool,
    /// The dialog seen last frame (key and wrong), to notice it opening and closing.
    prompt_seen: Option<(String, bool)>,
    /// The terminal of config hosts and new profiles.
    default_terminal: TerminalKind,
    /// The selected profile, by id.
    pub selected: Option<String>,
    pub search: String,
    pub profile: ProfileDialog,
    pub banner: Option<Banner>,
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
    /// Saves `settings.toml` off the UI thread; None for fixtures, which write nothing.
    settings: Option<SettingsWriter>,
    /// Terminals waiting for their key in the agent: request id and profile id.
    terminal_requests: Vec<(u64, String)>,
    /// The last terminal request id used.
    next_terminal_request: u64,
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
    /// @return the window state; problems reading the files show in the banner.
    pub fn load(
        agent: KeyAgent,
        saved_terminal: Option<TerminalKind>,
        notify: std::sync::Arc<dyn Fn() + Send + Sync>,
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
        window.settings =
            penssh_core::paths::settings_file().map(|path| SettingsWriter::start(path, notify));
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
        MainWindow {
            page: Page::Hosts,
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
            prompt_seen: None,
            default_terminal,
            selected,
            search: String::new(),
            profile: ProfileDialog::default(),
            banner: None,
            ssh: SshSetup::new(ssh_tools),
            menu: None,
            focus_search: false,
            focus_dialog: false,
            busy_windows: Vec::new(),
            last_file_check: 0.0,
            launched: Vec::new(),
            about: about::AboutLinks::new(record_links),
            settings: None,
            terminal_requests: Vec::new(),
            next_terminal_request: 0,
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
                "web-02".clone_into(&mut fields.name);
                "22x".clone_into(&mut fields.port);
                "deploy".clone_into(&mut fields.user);
                "~/.ssh/servers_ed25519".clone_into(&mut fields.key_file);
                self.save_profile();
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
            "1.2c" => {
                self.open_edit_profile(0);
                self.open_dialog(MainDialog::DeleteProfile);
            }
            "1.3" => self.page = Page::Keys,
            "1.3b" | "1.3c" => {
                self.page = Page::Keys;
                let wrong = screen == "1.3c";
                if !wrong {
                    // Fixture text: twelve characters typed, as the mockup shows.
                    "fixture-text".clone_into(&mut self.passphrase);
                }
                self.agent.edit_fixed(|snapshot| {
                    snapshot.prompt = Some(fixtures::unlock_prompt(wrong));
                });
            }
            "1.6" | "1.6b" => {
                let wrong = screen == "1.6b";
                if !wrong {
                    // Fixture text: twelve characters typed, as the mockup shows.
                    "fixture-text".clone_into(&mut self.passphrase);
                }
                self.agent.edit_fixed(|snapshot| {
                    snapshot.prompt = Some(fixtures::terminal_unlock_prompt(wrong));
                });
            }
            "1.3d" => {
                self.page = Page::Keys;
                self.agent.edit_fixed(|snapshot| {
                    snapshot.status = AgentStatus::NotRunning(
                        "Another PenSSH (or another program) already uses the agent pipe."
                            .to_owned(),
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
            _ => return false,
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
        self.poll_ssh(ui.ctx());
        self.agent_view = self.agent.snapshot();
        if let Some(message) = self.settings.as_ref().and_then(SettingsWriter::take_error) {
            self.banner = Some(Banner {
                title: "The lock time could not be saved.".to_owned(),
                detail: message,
            });
        }
        self.follow_prompt(ui.ctx());
        self.take_terminal_outcomes();

        if self.dialog.is_none() && self.menu.is_none() {
            let (find, escape) = ui.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::COMMAND, Key::F),
                    input.key_pressed(Key::Escape),
                )
            });
            if find && self.page == Page::Hosts {
                self.focus_search = true;
            }
            if escape && !self.search.is_empty() {
                self.search.clear();
            }
        }

        let menubar = Rect::from_min_size(whole.min, Vec2::new(whole.width(), 28.0));
        self.menu_bar(ui, menubar);
        let nav = Rect::from_min_max(
            Pos2::new(whole.left(), menubar.bottom()),
            Pos2::new(whole.left() + theme.sidebar_width, whole.bottom()),
        );
        self.sidebar(ui, nav);
        let main = Rect::from_min_max(Pos2::new(nav.right(), menubar.bottom()), whole.max);
        match self.page {
            Page::Hosts => {
                if let Some(open) = self.hosts_page(ui, main) {
                    action = Some(open);
                }
            }
            Page::Keys => self.keys_page(ui, main),
            Page::Settings => settings_page(ui, main),
        }

        match self.dialog {
            Some(MainDialog::Profile) => self.profile_dialog(ui.ctx()),
            Some(MainDialog::DeleteProfile) => self.delete_profile_dialog(ui.ctx()),
            Some(MainDialog::About) => self.about_dialog(ui.ctx()),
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
        if let Some(menu_action) = self.show_menu(ui.ctx()) {
            action = Some(menu_action);
        }
        action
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

    /// Sends a lock time chosen on the Keys page to be saved in `settings.toml` off the UI
    /// thread, keeping the saved default
    /// terminal. Fixtures write nothing.
    ///
    /// @param lock_after the chosen time.
    fn save_lock_after(&mut self, lock_after: LockAfter) {
        if let Some(writer) = self.settings.as_ref() {
            writer.save(SettingsChange {
                lock_after: Some(lock_after),
                default_terminal: None,
            });
        }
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

    // ------------------------------------------------------------------ menu bar and sidebar

    /// Draws the menu bar (File, View, Help).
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
        for (name, list) in [
            ("File", OpenList::File),
            ("View", OpenList::View),
            ("Help", OpenList::Help),
        ] {
            let galley = ui
                .painter()
                .layout_no_wrap(name.to_owned(), theme.body(13.0), theme.ink);
            let item = Rect::from_min_size(
                Pos2::new(x, rect.top() + 3.0),
                Vec2::new(galley.size().x + 18.0, rect.height() - 7.0),
            );
            let response = ui.interact(item, ui.scope_id().with(("menubar", name)), Sense::click());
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
                    OpenList::File => vec![
                        MenuItem::new("New profile", "", Some(Icon::Plus)),
                        MenuItem::separator(),
                        MenuItem::new("Quit", "", None),
                    ],
                    OpenList::View => vec![
                        MenuItem {
                            checked: self.page == Page::Hosts,
                            ..MenuItem::new("Hosts", "", None)
                        },
                        MenuItem {
                            checked: self.page == Page::Keys,
                            ..MenuItem::new("Keys", "", None)
                        },
                        MenuItem {
                            checked: self.page == Page::Settings,
                            ..MenuItem::new("Settings", "", None)
                        },
                    ],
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

    /// Draws the sidebar: logo, pages and the agent card.
    ///
    /// @param ui the window.
    /// @param rect the sidebar.
    fn sidebar(&mut self, ui: &mut Ui, rect: Rect) {
        let theme = theme();
        ui.painter().rect_filled(rect, 0.0, theme.hover);
        ui.painter().line_segment(
            [
                Pos2::new(rect.right() - 0.5, rect.top()),
                Pos2::new(rect.right() - 0.5, rect.bottom()),
            ],
            theme.line_stroke(),
        );
        let inner = rect.shrink2(Vec2::new(10.0, 14.0));
        let logo = Rect::from_min_size(
            Pos2::new(inner.left() + 6.0, inner.top()),
            Vec2::splat(28.0),
        );
        egui::Image::new(crate::ui::icons::logo()).paint_at(ui, logo);
        pen::paint_text(
            ui,
            Pos2::new(logo.right() + 10.0, logo.center().y),
            penssh_core::DISPLAY_NAME,
            theme.bold(18.0),
            theme.ink,
        );

        let mut y = logo.bottom() + 14.0;
        let pages = [
            (
                Page::Hosts,
                Icon::Server,
                "Hosts",
                (self.store.profiles().len() + self.config.hosts.len()).to_string(),
            ),
            (
                Page::Keys,
                Icon::Key,
                "Keys",
                self.agent_view.keys.len().to_string(),
            ),
            (Page::Settings, Icon::Settings, "Settings", String::new()),
        ];
        for (page, icon, label, count) in pages {
            let item =
                Rect::from_min_size(Pos2::new(inner.left(), y), Vec2::new(inner.width(), 32.0));
            let response = ui.interact(item, ui.scope_id().with(("nav", label)), Sense::click());
            let on = self.page == page;
            let (fill, color) = if on {
                (theme.primary_tint, theme.primary_dark)
            } else if response.hovered() {
                (theme.chip, theme.ink2)
            } else {
                (Color32::TRANSPARENT, theme.ink2)
            };
            ui.painter()
                .rect_filled(item, theme.corner(theme.radius_control), fill);
            icon.paint(
                ui,
                Rect::from_center_size(
                    Pos2::new(item.left() + 18.0, item.center().y),
                    Vec2::splat(16.0),
                ),
                color,
            );
            pen::paint_text(
                ui,
                Pos2::new(item.left() + 36.0, item.center().y),
                label,
                theme.body(13.0),
                color,
            );
            if !count.is_empty() {
                ui.painter().text(
                    Pos2::new(item.right() - 10.0, item.center().y),
                    egui::Align2::RIGHT_CENTER,
                    count,
                    theme.body(11.0),
                    theme.muted,
                );
            }
            if response.clicked() {
                self.page = page;
            }
            y = item.bottom() + 2.0;
        }

        let (dot, title, detail) = match self.agent_view.status {
            AgentStatus::NotRunning(_) => (
                theme.error_dot,
                "Agent not running",
                "Terminals ask for passphrases".to_owned(),
            ),
            AgentStatus::Running | AgentStatus::Starting => {
                let unlocked = self.agent_view.unlocked_count();
                let keys = if unlocked == 1 {
                    "1 key unlocked".to_owned()
                } else {
                    format!("{unlocked} keys unlocked")
                };
                (theme.ok, "Agent running", keys)
            }
        };
        // The second line wraps in the card, which grows upwards for it.
        let detail = ui.painter().layout_job(egui::text::LayoutJob::simple(
            detail,
            theme.body(12.0),
            theme.muted,
            inner.width() - 20.0,
        ));
        let line = detail.rows.first().map_or(17.0, |row| row.height());
        let height = 59.0 + detail.size().y - line;
        let card = Rect::from_min_max(Pos2::new(inner.left(), inner.bottom() - height), inner.max);
        ui.painter().rect(
            card,
            8.0,
            theme.surface,
            theme.line_stroke(),
            egui::StrokeKind::Inside,
        );
        let first = Pos2::new(card.left() + 10.0, card.top() + 19.0);
        ui.painter()
            .circle_filled(Pos2::new(first.x + 4.0, first.y), 4.0, dot);
        pen::paint_text(
            ui,
            Pos2::new(first.x + 14.0, first.y),
            title,
            theme.bold(12.0),
            theme.ink,
        );
        ui.painter().galley(
            Pos2::new(first.x, first.y + 21.0 - line / 2.0),
            detail,
            theme.muted,
        );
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
                            self.agent.send(AgentCommand::SetLockAfter(*choice));
                            self.save_lock_after(*choice);
                        }
                    }
                    OpenList::Terminal => {
                        if let Some(kind) = TerminalKind::ALL.get(index) {
                            self.profile.fields.terminal = Some(*kind);
                        }
                    }
                    OpenList::Help => self.open_dialog(MainDialog::About),
                    OpenList::View => {
                        self.page = match index {
                            0 => Page::Hosts,
                            1 => Page::Keys,
                            _ => Page::Settings,
                        };
                    }
                    OpenList::File => match index {
                        0 => self.open_new_profile(),
                        2 => return Some(MainAction::Quit),
                        _ => {}
                    },
                }
                None
            }
        }
    }
}

/// Draws the Settings page, which has no design yet.
///
/// @param ui the window.
/// @param rect the page.
fn settings_page(ui: &mut Ui, rect: Rect) {
    pen::empty_state(
        ui,
        rect.shrink(12.0),
        "Settings come with a later milestone.",
    );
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
