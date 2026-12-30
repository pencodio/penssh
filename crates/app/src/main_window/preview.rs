// Design screens: 1.1, 1.1b, 1.1c, 1.1d, 1.1e, 1.1f, 1.1g, 1.1h, 1.1i, 1.1j, 1.2, 1.2b, 1.2c, 1.4, 1.4b, 1.5, 1.5b,
// 1.6, 1.6b, 1.7, 1.7b, 1.1k, 1.1l, 1.1m, 1.1n, 1.1o, 1.1p, 1.5c, 1.5d, 1.12, 1.12b to 1.12e (every screen
// of the main window that `show_screen` can draw).

//! The design-preview and test side of the main window: `show_screen` and the accessors the
//! tests read.

use penssh_core::profiles::ssh_config::ConfigHost;
use penssh_core::update::pending::StartBanner;
use penssh_core::update::release::Version;
use penssh_core::update::updater::{
    FailedStep, Unavailable, UpdateBanner, UpdateFailure, UpdateState, UpdateView, Updater,
};

use super::menus::help_menu_items;
use super::quit::OpenWork;
use super::{
    AgentStatus, Banner, BusyWindow, HostColumns, MainDialog, MainWindow, Menu, OpenList, Pos2,
    TerminalKind, about, fixtures, hosts, ssh_setup,
};

#[cfg(test)]
use super::{PathBuf, SettingsDialog, SettingsSaver};

impl MainWindow {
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

    /// Puts the window in the state of a design screen.
    ///
    /// @param screen the screen number: 1.1 to 1.4.
    /// @return false when it is not a main window screen.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_screen(&mut self, screen: &str) -> bool {
        match screen {
            "1.1" => {}
            "1.1b" => "st".clone_into(&mut self.search),
            // Right-click on the second profile row.
            "1.1j" => self.open_profile_menu(0, 1, eframe::egui::Pos2::new(100.0, 218.0)),
            "1.1h" => self.unfinished.show_hosts(fixtures::left_over_hosts()),
            "1.1p" => {
                for name in ["nas", "git-mirror", "lab-vm", "printer", "camera", "router"] {
                    self.config.hosts.push(ConfigHost {
                        name: name.to_owned(),
                        host_name: Some(format!("{name}.example.com")),
                        user: Some("admin".to_owned()),
                        ..ConfigHost::default()
                    });
                }
            }
            "1.1i" => {
                // The Name border dragged to 240, its line drawn, the cut address of the second
                // profile with its tooltip.
                self.host_columns.set(HostColumns {
                    name_width: 240.0,
                    ..HostColumns::default()
                });
                self.host_columns.pinned = Some(hosts::Handle::Name);
                self.host_columns.pinned_tip = Some(1);
            }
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
            "1.7" | "1.7c" | "1.7d" | "1.7e" | "1.7f" | "1.7g" => self.show_settings_screen(screen),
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
            "1.5" => self.ask_quit(busy_fixture()),
            "1.5b" => self.ask_quit_open(vec!["web-01".to_owned(), "storage".to_owned()]),
            other => return self.show_update_screen(other) || self.show_access_screen(other),
        }
        true
    }

    #[cfg(any(test, feature = "design-preview"))]
    fn show_update_screen(&mut self, screen: &str) -> bool {
        let (Some(new), Some(old)) = (Version::parse("0.8.0"), Version::parse("0.7.0")) else {
            return false;
        };
        let size = 10_380_000;
        let mut view = UpdateView {
            own: old.to_string(),
            daily_check: true,
            ..UpdateView::not_available(Unavailable::ThisBuild)
        };
        view.state = match screen {
            "1.1k" => {
                view.banner = Some(UpdateBanner::Available(new));
                UpdateState::Idle
            }
            "1.1l" => {
                self.menu = Some((
                    OpenList::Help,
                    Menu {
                        pos: Pos2::new(45.0, 30.0),
                        width: 200.0,
                        items: help_menu_items(),
                        opened_at: 0,
                        scrolling_lines: 0,
                    },
                ));
                UpdateState::Idle
            }
            "1.1m" => {
                self.lock_every_key();
                view.banner = Some(UpdateBanner::LastUpdate(StartBanner::Updated { to: new }));
                UpdateState::Idle
            }
            "1.1n" => {
                self.lock_every_key();
                view.banner = Some(UpdateBanner::LastUpdate(StartBanner::Undone {
                    from: old,
                    to: new,
                    reason: "PenSSH 0.8.0 ended with exit code 3.".to_owned(),
                }));
                UpdateState::Idle
            }
            "1.1o" => {
                self.lock_every_key();
                view.banner = Some(UpdateBanner::Available(new));
                view.stuck = vec![
                    "Could not put penssh-cli.exe back: the file is in use. Rename \
                     penssh-cli.exe.old to penssh-cli.exe by hand."
                        .to_owned(),
                ];
                UpdateState::Idle
            }
            "1.12" => {
                view.last_check = Some(penssh_core::time::unix_time(2026, 12, 23, 14, 5, 0));
                UpdateState::NothingNewer
            }
            "1.12b" => UpdateState::Newer { version: new, size },
            "1.12c" => UpdateState::Downloading {
                version: new,
                received: 4_404_000,
                size,
            },
            "1.12d" | "1.5c" | "1.5d" => UpdateState::Ready { version: new },
            "1.12e" => UpdateState::Failed(UpdateFailure {
                step: FailedStep::Download,
                version: Some(new),
                reason: "The download does not match the SHA-256 that GitHub gives for it, \
                         so it was thrown away."
                    .to_owned(),
            }),
            _ => return false,
        };
        self.updates = Updater::fixed(view);
        if screen.starts_with("1.12") || screen.starts_with("1.5") {
            self.open_dialog(MainDialog::Updates);
        }
        self.restart.question = match screen {
            "1.5c" => Some(OpenWork::Busy(busy_fixture())),
            "1.5d" => Some(OpenWork::Idle(vec![
                "web-01".to_owned(),
                "storage".to_owned(),
            ])),
            _ => None,
        };
        true
    }
}

#[cfg(any(test, feature = "design-preview"))]
fn busy_fixture() -> Vec<BusyWindow> {
    vec![
        BusyWindow {
            title: "web-01".to_owned(),
            transfers: 3,
            editing: 1,
            archives: 2,
        },
        BusyWindow {
            title: "storage".to_owned(),
            transfers: 1,
            editing: 0,
            archives: 0,
        },
    ]
}
