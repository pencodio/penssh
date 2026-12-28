// Design screens: 1.2c, 1.2d (the actions behind the Hosts page; the dialogs are drawn in
// `profile_dialog.rs`).

//! What the Hosts page does with profiles and hosts: saving, importing and deleting them, and
//! starting a terminal or an SFTP window for one.

use super::{
    AgentCommand, Banner, HostRef, Login, MainAction, MainDialog, MainWindow, Path, Plan, Profile,
    ProfileDialog, ProfileFields, SaveAnswer, SaveWork, Source, TerminalCommand, TerminalOutcome,
    TerminalRequest, egui, plan, profiles, secrets, terminal,
};
use crate::main_window::folder_terminal::{TerminalOrigin, TerminalWait};
use penssh_core::other_programs::generated_config;

impl MainWindow {
    // ------------------------------------------------------------------ actions

    /// Opens the New profile dialog with port 22, a key login with no key yet.
    pub fn open_new_profile(&mut self) {
        self.profile = ProfileDialog {
            editing: None,
            fields: ProfileFields::new_profile(),
            ..ProfileDialog::default()
        };
        self.open_key_box("");
        self.open_dialog(MainDialog::Profile);
    }

    /// Opens Edit profile for a profile and selects it.
    ///
    /// @param index the profile's place in the list.
    pub fn open_edit_profile(&mut self, index: usize) {
        let Some(profile) = self.store.profiles().get(index) else {
            return;
        };
        let fields = ProfileFields::from_profile(profile);
        self.selected = Some(profile.id.clone());
        // Credential Manager is asked on a thread of its own; the answer fills the field in.
        let password_saved = match self.source {
            Source::Fixtures => {
                self.password_check = None;
                profile.login == Login::Password
            }
            Source::Files { .. } => {
                let target = plan::profile_password_target(&profile.id);
                self.password_check =
                    Some((profile.id.clone(), secrets::exists_in_background(target)));
                false
            }
        };
        let key_file = fields.key_file.clone();
        self.profile = ProfileDialog {
            editing: Some(profile.id.clone()),
            fields,
            password_saved,
            ..ProfileDialog::default()
        };
        // The key's type, state and warnings are read off the UI thread.
        self.open_key_box(&key_file);
        self.open_dialog(MainDialog::Profile);
    }

    /// Checks the dialog fields and saves the profile (Save). The key file check and the write
    /// of `profiles.toml` run on a thread of their own; `follow_profile_save` takes the answer.
    /// A second Save while one runs is ignored.
    pub fn save_profile(&mut self) {
        if self.profile_save.is_some() {
            return;
        }
        let id = self
            .profile
            .editing
            .clone()
            .unwrap_or_else(|| profiles::new_id(self.store.profiles()));
        let work = SaveWork {
            store: self.store.clone(),
            fields: self.profile.fields.clone(),
            id,
            checks_files: matches!(self.source, Source::Files { .. }),
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // The window may be gone: nobody needs the answer then.
            let _ = sender.send(work.run());
        });
        self.profile_save = Some(receiver);
    }

    /// Checks and saves the dialog's profile right here, for screens and tests that need the
    /// answer at once.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn save_profile_now(&mut self) {
        let id = self
            .profile
            .editing
            .clone()
            .unwrap_or_else(|| profiles::new_id(self.store.profiles()));
        let work = SaveWork {
            store: self.store.clone(),
            fields: self.profile.fields.clone(),
            id,
            checks_files: matches!(self.source, Source::Files { .. }),
        };
        self.apply_save_answer(work.run());
    }

    /// Makes the dialog look as if its Save never answers (tests).
    #[cfg(test)]
    pub fn hold_profile_save(&mut self) {
        let (sender, receiver) = std::sync::mpsc::channel();
        // Keep the sender alive for the rest of the test run so the receiver never disconnects.
        Box::leak(Box::new(sender));
        self.profile_save = Some(receiver);
    }

    /// Makes the dialog wait for a given answer to whether a profile's password is saved, as if
    /// Credential Manager were asked (tests).
    ///
    /// @param id the profile id the answer is for.
    /// @param answer where the answer comes.
    #[cfg(test)]
    pub fn set_password_check(&mut self, id: &str, answer: std::sync::mpsc::Receiver<bool>) {
        self.password_check = Some((id.to_owned(), answer));
    }

    /// Gives up the held save (tests).
    #[cfg(test)]
    pub fn release_profile_save(&mut self) {
        self.profile_save = None;
    }

    /// Imports a config host as the Import button does (tests).
    ///
    /// @param index the host's place in the config list.
    #[cfg(test)]
    pub fn import_host_now(&mut self, index: usize) {
        self.import_host(index);
    }

    /// Deletes the open dialog's profile as Delete does (tests).
    #[cfg(test)]
    pub fn delete_profile_now(&mut self) {
        self.delete_profile();
    }

    /// Takes the answer of the save thread: a saved profile closes the dialog, messages stay in
    /// it.
    ///
    /// @param ctx the egui context, redrawn while the thread works.
    pub(in super::super) fn follow_profile_save(&mut self, ctx: &egui::Context) {
        let Some(receiver) = self.profile_save.as_ref() else {
            return;
        };
        match receiver.try_recv() {
            Ok(answer) => {
                self.profile_save = None;
                self.apply_save_answer(answer);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.profile_save = None;
                self.profile.save_error = Some("The profile was not saved.".to_owned());
            }
        }
    }

    /// Takes Credential Manager's answer to whether the edited profile's password is saved.
    ///
    /// @param ctx the egui context, redrawn until the answer comes.
    pub(in super::super) fn follow_password_check(&mut self, ctx: &egui::Context) {
        let Some((id, receiver)) = self.password_check.as_ref() else {
            return;
        };
        match receiver.try_recv() {
            Ok(saved) => {
                // The dialog may show another profile by now.
                if self.profile.editing.as_deref() == Some(id.as_str()) {
                    self.profile.password_saved = saved;
                }
                self.password_check = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.password_check = None,
        }
    }

    /// Applies what the save found.
    ///
    /// @param answer the answer of `SaveWork::run`.
    pub(super) fn apply_save_answer(&mut self, answer: SaveAnswer) {
        match answer {
            SaveAnswer::Saved { id, store } => {
                self.store = *store;
                self.profile.errors = profiles::FieldErrors::default();
                self.profile.save_error = None;
                self.selected = Some(id);
                if self.dialog == Some(MainDialog::Profile) {
                    self.dialog = None;
                }
            }
            SaveAnswer::Invalid(errors) => {
                self.profile.errors = *errors;
                self.profile.save_error = None;
            }
            SaveAnswer::Failed(message) => {
                self.profile.errors = profiles::FieldErrors::default();
                self.profile.save_error = Some(message);
            }
        }
    }

    /// Deletes the profile of the open dialog (Delete in screen 1.2c), with its queue journals
    /// and its entry of `places.toml`.
    pub(super) fn delete_profile(&mut self) {
        if self.profile_save.is_some() {
            return;
        }
        let Some(id) = self.profile.editing.clone() else {
            return;
        };
        match self.store.delete_profile(&id) {
            Ok(()) => {
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.selected = None;
                }
                self.forget_password(&id);
                if matches!(self.source, Source::Files { .. }) {
                    penssh_core::transfer::journal::forget_profile(&id);
                }
                // Its last folders and bookmarks go too, off the UI thread.
                self.places
                    .forget_host_in_background(penssh_core::places::host_key(&HostRef::Profile(
                        id.clone(),
                    )));
            }
            Err(error) => {
                self.banner = Some(Banner {
                    title: "The profile was not deleted.".to_owned(),
                    detail: error.to_string(),
                });
            }
        }
    }

    /// Deletes a profile's password from Credential Manager (Forget in screen 1.2d, and when
    /// the profile is deleted).
    ///
    /// @param id the profile id.
    pub(super) fn forget_password(&mut self, id: &str) {
        self.profile.password_saved = false;
        // An answer still on its way would show the password as saved again.
        self.password_check = None;
        if !matches!(self.source, Source::Files { .. }) {
            return;
        }
        if let Err(error) = secrets::delete(&plan::profile_password_target(id)) {
            self.banner = Some(Banner {
                title: "The saved password was not deleted.".to_owned(),
                detail: error.to_string(),
            });
        }
    }

    /// Makes a profile from a host of `~/.ssh/config` and saves it (Import).
    ///
    /// @param index the host's place in the config list.
    pub(super) fn import_host(&mut self, index: usize) {
        // The store belongs to a running save until it answers.
        if self.profile_save.is_some() {
            return;
        }
        let Some(host) = self.config.hosts.get(index) else {
            return;
        };
        let id = profiles::new_id(self.store.profiles());
        let profile = profiles::import(host, &id, self.store.profiles());
        let name = profile.name.clone();
        match self.store.save_profile(profile) {
            Ok(()) => self.selected = Some(id),
            Err(error) => {
                self.banner = Some(Banner {
                    title: format!("{name} was not imported."),
                    detail: error.to_string(),
                });
            }
        }
    }

    /// Opens `ssh` for a profile in its terminal (docs/spec.md, Milestone 10, "Using a key").
    /// A key profile without a key file opens Edit profile instead. While the agent runs, a key
    /// profile's key is made ready first: the agent unlocks it (asking in the passphrase dialog,
    /// 1.6, when it must) and the terminal starts when it says the key is ready.
    ///
    /// @param index the profile's place in the list.
    pub(super) fn profile_terminal(&mut self, index: usize) {
        self.profile_terminal_from(index, None);
    }

    /// Opens `ssh` for a profile like [`MainWindow::profile_terminal`]. With an origin (an SFTP
    /// window's pane) the terminal starts in the pane's folder and its end is reported to the window.
    ///
    /// @param index the profile's place in the list.
    /// @param origin the SFTP window's pane and folder, or None for the Hosts page.
    pub(in super::super) fn profile_terminal_from(
        &mut self,
        index: usize,
        origin: Option<TerminalOrigin>,
    ) {
        let Some(profile) = self.store.profiles().get(index).cloned() else {
            return;
        };
        // A key profile without a key file cannot log in, agent or not: Edit profile instead.
        if self.open_edit_without_key(index) {
            return;
        }
        if profile.login == Login::Key && self.agent_view.terminal_pipe().is_some() {
            let target = HostRef::Profile(profile.id.clone());
            self.unlock_for_terminal(&profile, target, origin);
            return;
        }
        self.launch_profile_terminal(&profile, None, origin);
    }

    /// Asks the agent to unlock a profile's key; [`MainWindow::take_terminal_outcomes`] starts the
    /// terminal once it is ready.
    ///
    /// @param profile the profile whose key ssh will use.
    /// @param target the profile or config host the terminal is for.
    /// @param origin the SFTP window's pane and folder, or None for the Hosts page.
    fn unlock_for_terminal(
        &mut self,
        profile: &Profile,
        target: HostRef,
        origin: Option<TerminalOrigin>,
    ) {
        let home = penssh_core::paths::home_dir();
        self.next_terminal_request += 1;
        let id = self.next_terminal_request;
        self.terminal_requests
            .push(TerminalWait { id, target, origin });
        self.agent
            .send(AgentCommand::UnlockForTerminal(TerminalRequest {
                id,
                key_file: penssh_core::paths::expand_tilde(&profile.key_file, home.as_deref()),
                profile: profile.name.clone(),
            }));
    }

    /// Opens Edit profile with the key marked when a key profile has no key file yet (the
    /// "No key" row), instead of connecting.
    ///
    /// @param index the profile's place in the list.
    /// @return true when Edit profile opened.
    pub(in super::super) fn open_edit_without_key(&mut self, index: usize) -> bool {
        let no_key = self.store.profiles().get(index).is_some_and(|profile| {
            profile.login == Login::Key && profile.key_file.trim().is_empty()
        });
        if no_key {
            self.open_edit_profile(index);
            self.profile.errors.key_file = Some(profiles::NO_KEY_FILE.to_owned());
        }
        no_key
    }

    /// Asks the app for an SFTP window for a profile. A key profile without a key file cannot
    /// log in: Edit profile opens instead.
    ///
    /// @param index the profile's place in the list.
    /// @return the SFTP window to open, or None.
    pub(in super::super) fn profile_sftp(&mut self, index: usize) -> Option<MainAction> {
        if self.open_edit_without_key(index) {
            return None;
        }
        self.store
            .profiles()
            .get(index)
            .map(|profile| MainAction::OpenSftp(HostRef::Profile(profile.id.clone())))
    }

    /// Starts `ssh` for a profile in the default terminal of Settings.
    ///
    /// @param profile the profile.
    /// @param public_file the public file of its unlocked key, or None.
    /// @param origin the SFTP window's pane and folder, or None for the Hosts page.
    pub(super) fn launch_profile_terminal(
        &mut self,
        profile: &Profile,
        public_file: Option<&Path>,
        origin: Option<TerminalOrigin>,
    ) {
        let home = penssh_core::paths::home_dir();
        let kind = self.default_terminal;
        let remote_command = origin
            .as_ref()
            .and_then(|origin| origin.remote_command.as_deref());
        let args = terminal::ssh_args_for_profile(
            profile,
            home.as_deref(),
            self.agent_view.terminal_pipe(),
            public_file,
            remote_command,
        );
        self.ssh.ask_terminal(&profile.name, kind, args, origin);
    }

    /// Takes how the agent ended terminal requests: a ready key starts its terminal, a key file
    /// that is gone or unreadable shows the error banner, Cancel starts nothing. A config host
    /// starts without the key too: its own IdentityFile may still log in.
    pub(in super::super) fn take_terminal_outcomes(&mut self) {
        for (id, outcome) in self.agent.take_terminal_outcomes() {
            let Some(place) = self
                .terminal_requests
                .iter()
                .position(|request| request.id == id)
            else {
                continue;
            };
            let TerminalWait { target, origin, .. } = self.terminal_requests.remove(place);
            let profile_id = match target {
                HostRef::Profile(id) => id,
                HostRef::ConfigHost(name) => {
                    if !matches!(outcome, TerminalOutcome::Cancelled) {
                        self.launch_config_terminal(&name, origin);
                    }
                    continue;
                }
            };
            let Some(profile) = self
                .store
                .profiles()
                .iter()
                .find(|profile| profile.id == profile_id)
                .cloned()
            else {
                continue;
            };
            match outcome {
                TerminalOutcome::Ready {
                    identity_file: public_file,
                } => {
                    self.launch_profile_terminal(&profile, Some(&public_file), origin);
                }
                TerminalOutcome::Failed(reason) => {
                    let detail = format!(
                        "{}: {}. Choose another key in Edit profile.",
                        profile.key_file,
                        reason.trim_end_matches('.')
                    );
                    self.report_terminal(origin, Err(detail.clone()));
                    self.banner = Some(Banner {
                        title: format!("Could not open a terminal for {}.", profile.name),
                        detail,
                    });
                }
                TerminalOutcome::Cancelled => {}
            }
        }
    }

    /// Opens `ssh <name>` for a host of `~/.ssh/config` in the default terminal.
    ///
    /// @param index the host's place in the config list.
    pub(super) fn config_terminal(&mut self, index: usize) {
        self.config_terminal_from(index, None);
    }

    /// Opens `ssh <name>` for a host of `~/.ssh/config`. With an origin (an SFTP window's pane)
    /// the terminal starts in the pane's folder and its end is reported to the window. When ssh
    /// also reads a profile of this name (PenSSH's Include), that profile's key is unlocked first:
    /// ssh would otherwise try to load its public file as a private key.
    ///
    /// @param index the host's place in the config list.
    /// @param origin the SFTP window's pane and folder, or None for the Hosts page.
    pub(in super::super) fn config_terminal_from(
        &mut self,
        index: usize,
        origin: Option<TerminalOrigin>,
    ) {
        let Some(host) = self.config.hosts.get(index) else {
            return;
        };
        let name = host.name.clone();
        if self.agent_view.terminal_pipe().is_some()
            && let Some(profile) = self.key_profile_ssh_reads_for(&name)
        {
            self.unlock_for_terminal(&profile, HostRef::ConfigHost(name), origin);
            return;
        }
        self.launch_config_terminal(&name, origin);
    }

    /// The key profile whose block in PenSSH's generated config ssh applies to a host name.
    ///
    /// @param name the host name given to ssh.
    /// @return the profile, or None when `~/.ssh/config` does not include the generated config.
    fn key_profile_ssh_reads_for(&self, name: &str) -> Option<Profile> {
        if !self.config.includes_profiles {
            return None;
        }
        let profiles = self.store.profiles();
        profiles
            .iter()
            .find(|profile| {
                profile.login == Login::Key
                    && generated_config::config_alias(profiles, &profile.id)
                        .is_ok_and(|alias| alias == name)
            })
            .cloned()
    }

    /// Starts `ssh <name>` for a config host in the default terminal of Settings.
    ///
    /// @param name the host name in the config.
    /// @param origin the SFTP window's pane and folder, or None for the Hosts page.
    fn launch_config_terminal(&mut self, name: &str, origin: Option<TerminalOrigin>) {
        let remote_command = origin
            .as_ref()
            .and_then(|origin| origin.remote_command.as_deref());
        let args = terminal::ssh_args_for_config_host(
            name,
            self.agent_view.terminal_pipe(),
            remote_command,
        );
        self.ssh
            .ask_terminal(name, self.default_terminal, args, origin);
    }

    /// Builds what an SFTP window connects to.
    ///
    /// @param target the profile or config host.
    /// @return the title and the plan, or the title and why it cannot be made.
    pub fn sftp_plan(&self, target: &HostRef) -> (String, Result<Plan, String>) {
        let user = plan::windows_user();
        match target {
            HostRef::Profile(id) => {
                match self
                    .store
                    .profiles()
                    .iter()
                    .find(|profile| profile.id == *id)
                {
                    Some(profile) => (
                        profile.name.clone(),
                        plan::for_profile(profile, &self.config.hosts, &user),
                    ),
                    None => (id.clone(), Err("The profile no longer exists.".to_owned())),
                }
            }
            HostRef::ConfigHost(name) => (
                name.clone(),
                plan::for_config_host(name, &self.config.hosts, &user),
            ),
        }
    }

    /// Starts a terminal whose `ssh.exe` look-up ended, or only records it while showing fixtures.
    /// A missing `ssh.exe` already showed its banner. A terminal asked for by an SFTP window also
    /// reports how it went.
    ///
    /// @param name the profile or host name, for the error banner.
    /// @param command what to run, or why it cannot be.
    /// @param origin the SFTP window's pane and folder, or None for the Hosts page.
    pub(in super::super) fn run_terminal(
        &mut self,
        name: &str,
        command: Result<TerminalCommand, terminal::TerminalError>,
        origin: Option<TerminalOrigin>,
    ) {
        let command = match command {
            Ok(command) => command,
            Err(_missing) => {
                let reason = terminal::SSH_MISSING_TITLE.to_owned();
                self.report_terminal(origin, Err(reason));
                return;
            }
        };
        if matches!(self.source, Source::Fixtures) {
            self.launched.push(command);
            self.report_terminal(origin, Ok(()));
            return;
        }
        match terminal::spawn(&command) {
            Ok(()) => self.report_terminal(origin, Ok(())),
            Err(error) => {
                self.show_terminal_banner(name, origin.as_ref(), error.to_string());
                self.report_terminal(origin, Err(error.to_string()));
            }
        }
    }
}
