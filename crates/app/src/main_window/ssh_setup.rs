// Design screens: 1.1d (ssh missing), 1.1e (installing), 1.1f (install failed), 1.1g (installed).

//! What the Hosts page knows about `ssh.exe`: whether it is missing, whether the install runs and
//! how it ended. Core looks for the file and runs the elevated install
//! (`penssh_core::openssh`); this only keeps the state and tells the page what to draw.

use std::sync::mpsc::{Receiver, TryRecvError};

use penssh_core::openssh::{InstallOutcome, OpenSshTools};
use penssh_core::terminal::{
    self, SSH_INSTALL_STEPS, SSH_MISSING_TITLE, SshFound, TerminalCommand, TerminalError,
    TerminalKind,
};

use super::Banner;
use super::folder_terminal::TerminalOrigin;

/// How long the green "installed" note stays (seconds).
const INSTALLED_NOTE_SECONDS: f64 = 5.0;

/// Where the ssh-missing banner stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshPhase {
    /// `ssh.exe` was not found; the button installs it (screen 1.1d).
    Missing,
    /// The elevated install runs (screen 1.1e).
    Installing,
    /// The install did not work; the reason is a sentence (screen 1.1f).
    Failed(&'static str),
}

/// The button of the ssh-missing banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BannerButton {
    /// The label: "Install OpenSSH Client", "Installing…" or "Try again".
    pub label: &'static str,
    /// The install runs: the button is off and a spinner replaces the warning icon.
    pub busy: bool,
}

/// A terminal waiting for the look-up of `ssh.exe`, which runs off the UI thread.
struct PendingTerminal {
    /// The profile or host name: the window title.
    name: String,
    kind: TerminalKind,
    ssh_args: Vec<String>,
    answer: Receiver<Option<SshFound>>,
    /// The SFTP window's pane that asked, or None for the Hosts page.
    origin: Option<TerminalOrigin>,
}

/// A terminal whose look-up for `ssh.exe` ended.
pub struct ReadyTerminal {
    /// The profile or host name, for error messages.
    pub name: String,
    /// What to start, or `SshMissing` when `ssh.exe` was not found.
    pub command: Result<TerminalCommand, TerminalError>,
    /// The SFTP window's pane that asked, or None for the Hosts page.
    pub origin: Option<TerminalOrigin>,
}

/// The state of the ssh-missing banner and the install behind it.
pub struct SshSetup {
    tools: OpenSshTools,
    /// None while `ssh.exe` is there (or not known to be missing).
    phase: Option<SshPhase>,
    /// The x was pressed: the banner stays hidden until the next terminal asks for ssh.
    hidden: bool,
    /// The answer of the check at start.
    check: Option<Receiver<Option<SshFound>>>,
    /// The terminals asked for, each waiting for its own look-up.
    pending: Vec<PendingTerminal>,
    /// The end of the install.
    install: Option<Receiver<InstallOutcome>>,
    /// Until when the green note shows (egui time).
    installed_until: Option<f64>,
}

impl SshSetup {
    /// A state that knows nothing yet.
    ///
    /// @param tools the look-up for `ssh.exe` and the install launcher.
    /// @return the state.
    pub fn new(tools: OpenSshTools) -> SshSetup {
        SshSetup {
            tools,
            phase: None,
            hidden: false,
            check: None,
            pending: Vec::new(),
            install: None,
            installed_until: None,
        }
    }

    /// Looks for `ssh.exe` off the UI thread; `poll` takes the answer.
    pub fn start_check(&mut self) {
        self.check = Some(self.tools.find_in_background());
    }

    /// Asks for a terminal: `ssh.exe` is looked for off the UI thread, once for this terminal, and
    /// `take_ready_terminals` hands the command over when the answer is in.
    ///
    /// @param name the profile or host name: the window title.
    /// @param kind the terminal program.
    /// @param ssh_args the arguments after `ssh`.
    /// @param origin the SFTP window's pane that asked, or None for the Hosts page.
    pub fn ask_terminal(
        &mut self,
        name: &str,
        kind: TerminalKind,
        ssh_args: Vec<String>,
        origin: Option<TerminalOrigin>,
    ) {
        self.pending.push(PendingTerminal {
            name: name.to_owned(),
            kind,
            ssh_args,
            answer: self.tools.find_in_background(),
            origin,
        });
    }

    /// Takes the terminals whose look-up ended. A missing `ssh.exe` also shows the banner.
    ///
    /// @return the terminals to start or to report.
    pub fn take_ready_terminals(&mut self) -> Vec<ReadyTerminal> {
        let mut ready = Vec::new();
        let mut waiting = Vec::new();
        for terminal in std::mem::take(&mut self.pending) {
            let found = match terminal.answer.try_recv() {
                Ok(found) => found,
                Err(TryRecvError::Empty) => {
                    waiting.push(terminal);
                    continue;
                }
                Err(TryRecvError::Disconnected) => None,
            };
            let command = terminal::command_for(
                found.as_ref(),
                terminal.kind,
                &terminal.name,
                &terminal.ssh_args,
            );
            if command.is_err() {
                self.show_missing();
            }
            ready.push(ReadyTerminal {
                name: terminal.name,
                command,
                origin: terminal.origin,
            });
        }
        self.pending = waiting;
        ready
    }

    /// Takes the answers of the background work.
    ///
    /// @param now the egui time in seconds.
    /// @return true while something is still on the way, so the page keeps polling.
    pub fn poll(&mut self, now: f64) -> bool {
        if let Some(check) = &self.check {
            match check.try_recv() {
                Ok(found) => {
                    self.check = None;
                    if found.is_none() && self.phase.is_none() {
                        self.phase = Some(SshPhase::Missing);
                        self.hidden = false;
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.check = None,
            }
        }
        if let Some(install) = &self.install {
            let outcome = match install.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(InstallOutcome::Failed),
            };
            if let Some(outcome) = outcome {
                self.install = None;
                self.finish_install(outcome, now);
            }
        }
        if self.installed_until.is_some_and(|until| now >= until) {
            self.installed_until = None;
        }
        self.check.is_some()
            || !self.pending.is_empty()
            || self.install.is_some()
            || self.installed_until.is_some()
    }

    /// Records how the install ended.
    ///
    /// @param outcome how it ended.
    /// @param now the egui time in seconds.
    fn finish_install(&mut self, outcome: InstallOutcome, now: f64) {
        match outcome.reason() {
            None => {
                self.phase = None;
                self.installed_until = Some(now + INSTALLED_NOTE_SECONDS);
            }
            Some(reason) => {
                self.phase = Some(SshPhase::Failed(reason));
                self.hidden = false;
            }
        }
    }

    /// A terminal was asked for and `ssh.exe` is not there: shows the banner again.
    pub fn show_missing(&mut self) {
        if self.phase.is_none() {
            self.phase = Some(SshPhase::Missing);
        }
        self.hidden = false;
    }

    /// The Install OpenSSH Client / Try again button: starts the elevated install.
    ///
    /// @param owner the handle of the main window, so the UAC prompt opens in front of it.
    pub fn start_install(&mut self, owner: usize) {
        if self.phase == Some(SshPhase::Installing) {
            return;
        }
        self.phase = Some(SshPhase::Installing);
        self.installed_until = None;
        self.install = Some(self.tools.install_in_background(owner));
    }

    /// The x of the banner.
    pub fn dismiss(&mut self) {
        self.hidden = true;
    }

    /// Puts the state of a design screen (previews and tests). Never starts an install.
    ///
    /// @param phase the banner state, or None for no banner.
    /// @param note_shown whether the green note shows.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn show_state(&mut self, phase: Option<SshPhase>, note_shown: bool) {
        self.phase = phase;
        self.hidden = false;
        self.installed_until = note_shown.then_some(f64::INFINITY);
    }

    /// The banner to draw and its button.
    ///
    /// @return None when `ssh.exe` is fine or the banner was dismissed.
    pub fn banner(&self) -> Option<(Banner, BannerButton)> {
        if self.hidden {
            return None;
        }
        let steps = SSH_INSTALL_STEPS.to_owned();
        match self.phase? {
            SshPhase::Missing => Some((
                Banner {
                    title: SSH_MISSING_TITLE.to_owned(),
                    detail: steps,
                },
                BannerButton {
                    label: "Install OpenSSH Client",
                    busy: false,
                },
            )),
            SshPhase::Installing => Some((
                Banner {
                    title: SSH_MISSING_TITLE.to_owned(),
                    detail: steps,
                },
                BannerButton {
                    label: "Installing…",
                    busy: true,
                },
            )),
            SshPhase::Failed(reason) => Some((
                Banner {
                    title: "OpenSSH Client could not be installed.".to_owned(),
                    detail: format!("{reason} {steps}"),
                },
                BannerButton {
                    label: "Try again",
                    busy: false,
                },
            )),
        }
    }

    /// The green note that follows a successful install.
    ///
    /// @return its text while it shows.
    pub fn installed_note(&self) -> Option<&'static str> {
        self.installed_until.map(|_| "OpenSSH Client is installed.")
    }

    /// The state of the banner (tests).
    ///
    /// @return the phase, or None.
    #[cfg(test)]
    pub fn phase(&self) -> Option<SshPhase> {
        self.phase
    }
}

#[cfg(test)]
mod tests {
    use super::{SshPhase, SshSetup};
    use penssh_core::openssh::{LaunchResult, OpenSshTools, REASON_DECLINED, REASON_FAILED};
    use penssh_core::terminal::{SshFound, TerminalError, TerminalKind};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// Tools whose ssh.exe is missing until the launcher runs with `installs`.
    fn tools(installed_at_start: bool, installs: bool, result: LaunchResult) -> OpenSshTools {
        let present = Arc::new(AtomicBool::new(installed_at_start));
        let for_find = Arc::clone(&present);
        OpenSshTools::new(
            Arc::new(move || {
                for_find.load(Ordering::SeqCst).then(|| SshFound {
                    path: PathBuf::from("ssh.exe"),
                    on_path: true,
                })
            }),
            Arc::new(move |_owner| {
                if installs {
                    present.store(true, Ordering::SeqCst);
                }
                result.clone()
            }),
        )
    }

    /// Polls until the background work is done.
    fn settle(setup: &mut SshSetup, now: f64) {
        let started = Instant::now();
        while setup.poll(now) && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_start_check_shows_the_banner_when_ssh_is_missing() {
        let mut setup = SshSetup::new(tools(false, false, LaunchResult::Exited(0)));
        assert!(setup.banner().is_none());
        setup.start_check();
        settle(&mut setup, 0.0);
        let (banner, button) = setup.banner().expect("the banner shows");
        assert_eq!(banner.title, "ssh.exe was not found.");
        assert!(
            banner
                .detail
                .starts_with("Terminals need the OpenSSH Client")
        );
        assert_eq!(button.label, "Install OpenSSH Client");
        assert!(!button.busy);
    }

    #[test]
    fn the_start_check_is_quiet_when_ssh_is_there() {
        let mut setup = SshSetup::new(tools(true, false, LaunchResult::Exited(0)));
        setup.start_check();
        settle(&mut setup, 0.0);
        assert!(setup.banner().is_none());
    }

    #[test]
    fn the_x_hides_the_banner_until_a_terminal_asks_again() {
        let mut setup = SshSetup::new(tools(false, false, LaunchResult::Exited(0)));
        setup.show_missing();
        setup.dismiss();
        assert!(setup.banner().is_none());
        setup.show_missing();
        assert!(setup.banner().is_some());
    }

    #[test]
    fn a_working_install_closes_the_banner_and_shows_the_note_for_five_seconds() {
        let mut setup = SshSetup::new(tools(false, true, LaunchResult::Exited(0)));
        setup.show_missing();
        setup.start_install(0);
        let (_, button) = setup.banner().expect("the banner stays while it runs");
        assert_eq!(button.label, "Installing…");
        assert!(button.busy);
        settle(&mut setup, 10.0);
        assert_eq!(setup.phase(), None);
        assert!(setup.banner().is_none());
        assert_eq!(setup.installed_note(), Some("OpenSSH Client is installed."));
        assert!(setup.poll(14.9));
        assert!(setup.installed_note().is_some());
        assert!(!setup.poll(15.0));
        assert_eq!(setup.installed_note(), None);
    }

    #[test]
    fn a_declined_prompt_gives_the_failure_banner_and_try_again() {
        let mut setup = SshSetup::new(tools(false, false, LaunchResult::Declined));
        setup.show_missing();
        setup.start_install(0);
        settle(&mut setup, 0.0);
        assert_eq!(setup.phase(), Some(SshPhase::Failed(REASON_DECLINED)));
        let (banner, button) = setup.banner().expect("the failure shows");
        assert_eq!(banner.title, "OpenSSH Client could not be installed.");
        assert!(
            banner
                .detail
                .starts_with("Windows did not give permission. Terminals need")
        );
        assert_eq!(button.label, "Try again");
        assert!(!button.busy);
        assert_eq!(setup.installed_note(), None);
    }

    #[test]
    fn a_failed_install_gives_the_windows_reason_and_can_be_tried_again() {
        let mut setup = SshSetup::new(tools(false, false, LaunchResult::Exited(1)));
        setup.show_missing();
        setup.start_install(0);
        settle(&mut setup, 0.0);
        assert_eq!(setup.phase(), Some(SshPhase::Failed(REASON_FAILED)));
        let (banner, _) = setup.banner().expect("the failure shows");
        assert!(banner.detail.starts_with(REASON_FAILED));
        setup.start_install(0);
        assert_eq!(setup.phase(), Some(SshPhase::Installing));
        settle(&mut setup, 0.0);
        assert_eq!(setup.phase(), Some(SshPhase::Failed(REASON_FAILED)));
    }

    #[test]
    fn dismissing_while_installing_still_shows_the_failure() {
        let mut setup = SshSetup::new(tools(false, false, LaunchResult::Exited(1)));
        setup.show_missing();
        setup.start_install(0);
        setup.dismiss();
        settle(&mut setup, 0.0);
        assert!(setup.banner().is_some());
    }

    #[test]
    fn a_terminal_waits_for_its_own_look_up_and_gets_the_ssh_program() {
        let mut setup = SshSetup::new(tools(true, false, LaunchResult::Exited(0)));
        setup.ask_terminal(
            "web-01",
            TerminalKind::Powershell,
            vec!["web-01".to_owned()],
            None,
        );
        let started = Instant::now();
        let mut ready = Vec::new();
        while ready.is_empty() && started.elapsed() < Duration::from_secs(5) {
            ready = setup.take_ready_terminals();
            std::thread::sleep(Duration::from_millis(5));
        }
        let [terminal] = ready.as_slice() else {
            panic!("one terminal expected");
        };
        let command = terminal.command.as_ref().expect("a command");
        assert_eq!(command.program, "powershell.exe");
        assert!(command.args[3].contains("& ssh 'web-01'"));
        assert!(setup.banner().is_none());
    }

    #[test]
    fn a_terminal_without_ssh_gets_no_command_and_shows_the_banner() {
        let mut setup = SshSetup::new(tools(false, false, LaunchResult::Exited(0)));
        setup.ask_terminal(
            "web-01",
            TerminalKind::Pwsh,
            vec!["web-01".to_owned()],
            None,
        );
        let started = Instant::now();
        let mut ready = Vec::new();
        while ready.is_empty() && started.elapsed() < Duration::from_secs(5) {
            ready = setup.take_ready_terminals();
            std::thread::sleep(Duration::from_millis(5));
        }
        let [terminal] = ready.as_slice() else {
            panic!("one terminal expected");
        };
        assert!(matches!(terminal.command, Err(TerminalError::SshMissing)));
        assert!(setup.banner().is_some());
    }
}
