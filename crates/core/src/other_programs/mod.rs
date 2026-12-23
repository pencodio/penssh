//! Other programs use PenSSH's profiles (docs/spec.md, Milestone 11): the control pipe that the
//! `penssh` command talks to, the aliases that name profiles for ssh, the generated ssh config
//! and the ssh of Windows.
//!
//! The app starts [`OtherPrograms`] once, hands it the profiles whenever they change and shows the
//! config writer's errors; the work runs on the engine thread (the control pipe) and on the
//! config writer's own thread.

pub mod access;
pub mod alias;
pub mod command_copy;
pub mod control;
pub mod gate;
pub mod generated_config;
pub mod include;
pub mod process;
pub mod process_exit;
pub mod settings_rows;
pub mod signer;
pub mod start_app;
pub mod system_ssh;
pub mod toast;
pub mod user_path;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use crate::agent::{AgentLink, Notify};
use crate::engine::Engine;
use crate::profiles::Profile;
use access::{AccessCommand, AccessTimes, AccessView, LogLine};
use control::{ControlPipe, ControlState, FrontRequests, SshVersionSource};
use gate::{Gate, GateSetup, WeakGate};
use generated_config::{ConfigSettings, ConfigTarget, ConfigWriteError, ConfigWriter};
use settings_rows::{RowsCommand, RowsView, SettingsRows};

/// The generated ssh config: `%LOCALAPPDATA%\penssh\ssh_config`.
///
/// @return the file path, or None when `LOCALAPPDATA` is not set.
pub fn generated_config_file() -> Option<PathBuf> {
    crate::paths::local_data_dir().map(|dir| dir.join("ssh_config"))
}

/// Where everything of other programs lives; tests use their own.
#[derive(Debug, Clone)]
pub struct OtherProgramsSetup {
    /// The control pipe: `\\.\pipe\penssh-control-<user>`.
    pub control_pipe: String,
    /// The agent pipe for other programs: `\\.\pipe\penssh-agent-<user>`.
    pub agent_pipe: String,
    /// The generated ssh config, or None when there is no place for it.
    pub config_file: Option<PathBuf>,
    /// The public key folder.
    pub public_dir: Option<PathBuf>,
    /// The user folder.
    pub home: Option<PathBuf>,
    /// The ssh of Windows, for the `ssh -V` check.
    pub system_ssh: Option<PathBuf>,
    /// This PenSSH's process id: requests from its own processes never ask. Tests that act as
    /// PenSSH and as the program at once give another id.
    pub own_pid: u32,
    /// The `penssh` command for `KnownHostsCommand` (`<app folder>\penssh-cli.exe`), or None.
    pub known_hosts_command: Option<PathBuf>,
    /// The copy folder of the `penssh` command (`%LOCALAPPDATA%\penssh\cli`): its `penssh.exe`
    /// and `penssh-askpass.exe` are PenSSH's own programs too. None when unknown.
    pub copy_folder: Option<PathBuf>,
    /// The window icon (PNG) for the toasts' app id; None sends no toasts.
    pub toast_icon: Option<&'static [u8]>,
    /// The waits of access control.
    pub access_times: AccessTimes,
    /// Where saved passwords and passphrases are: Credential Manager, or memory in tests.
    pub secrets: Arc<dyn crate::secrets::SecretStore>,
}

impl OtherProgramsSetup {
    /// The real places of this Windows user (with the test pipe suffix of a debug build).
    ///
    /// @return the setup.
    pub fn from_environment() -> OtherProgramsSetup {
        OtherProgramsSetup {
            control_pipe: crate::pipe_names::control_pipe(),
            agent_pipe: crate::agent::pipe::pipe_name(),
            config_file: generated_config_file(),
            public_dir: crate::paths::public_keys_dir(),
            home: crate::paths::home_dir(),
            system_ssh: system_ssh::find(),
            own_pid: std::process::id(),
            known_hosts_command: penssh_command(),
            copy_folder: command_copy::copy_folder(),
            toast_icon: None,
            access_times: AccessTimes::default(),
            secrets: Arc::new(crate::secrets::CredentialManager),
        }
    }

    /// `~/.ssh/known_hosts` under the setup's user folder.
    ///
    /// @return the file, or None when the user folder is unknown.
    fn known_hosts(&self) -> Option<PathBuf> {
        self.home
            .as_ref()
            .map(|home| home.join(".ssh").join("known_hosts"))
    }
}

/// The argument of `penssh.exe` that starts it minimized, without taking the focus: `penssh ssh`
/// starts PenSSH so when it does not run.
pub const MINIMIZED_ARGUMENT: &str = "--minimized";

/// The banner's first line when the control pipe could not be created.
pub const CONTROL_FAILED_TITLE: &str = "Other programs cannot reach PenSSH.";

/// A problem of other programs' plumbing for the main window's error banner (1.1c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramsProblem {
    /// The bold first line.
    pub title: String,
    /// The line under it.
    pub detail: String,
}

/// The banner's detail for a control pipe that could not be created.
///
/// @param pipe the pipe name.
/// @param error why it could not be created.
/// @return the text.
pub fn control_failed_detail(pipe: &str, error: &std::io::Error) -> String {
    // ERROR_ACCESS_DENIED and ERROR_PIPE_BUSY: the name is taken.
    match error.raw_os_error() {
        Some(5 | 231) => format!(
            "Another PenSSH (or another program) already uses {pipe}, so penssh and other programs talk to it, not to this PenSSH."
        ),
        _ => format!(
            "{pipe} could not be created: {}",
            crate::errors::io_text(error)
        ),
    }
}

/// The `penssh` command next to this app, for `KnownHostsCommand`: `penssh-cli.exe`, so plain
/// `ssh` through the Include works without the command on PATH.
///
/// @return the full path, or None when the file is not there.
pub fn penssh_command() -> Option<PathBuf> {
    penssh_command_next_to(&std::env::current_exe().ok()?)
}

/// The `penssh-cli.exe` next to an app (only that file, never a `cli\penssh.exe` of PenSSH
/// 0.1.0).
///
/// @param app_exe the app's `penssh.exe`.
/// @return the full path, or None when the file is not there.
pub fn penssh_command_next_to(app_exe: &std::path::Path) -> Option<PathBuf> {
    let command = app_exe.parent()?.join(command_copy::SOURCE_COMMAND);
    command.is_file().then_some(command)
}

/// What the toast thread calls. The gate holds the sink that keeps that thread running, so the
/// thread must not keep the gate alive.
struct ToastCallbacks {
    on_click: Arc<dyn Fn() + Send + Sync>,
    problem: Arc<dyn Fn(String) + Send + Sync>,
}

impl ToastCallbacks {
    fn of(gate_cell: &Arc<OnceLock<WeakGate>>) -> ToastCallbacks {
        let click_cell = gate_cell.clone();
        let problem_cell = gate_cell.clone();
        ToastCallbacks {
            on_click: Arc::new(move || {
                if let Some(gate) = click_cell.get().and_then(WeakGate::upgrade) {
                    gate.command(AccessCommand::Show);
                }
            }),
            problem: Arc::new(move |reason: String| {
                if let Some(gate) = problem_cell.get().and_then(WeakGate::upgrade) {
                    gate.toast_problem(&reason);
                }
            }),
        }
    }
}

fn start_toasts(
    icon: Option<&'static [u8]>,
    callbacks: ToastCallbacks,
) -> Arc<dyn toast::ToastSink> {
    let started = icon.and_then(|icon| {
        toast::WindowsToasts::start(
            icon,
            crate::paths::local_data_dir().map(|dir| dir.join("penssh-64.png")),
            callbacks.on_click,
            callbacks.problem,
        )
    });
    match started {
        Some(sink) => Arc::new(sink),
        None => Arc::new(toast::NoToasts),
    }
}

/// Access control as the app sees it: the live gate, or a fixed view (fixtures, UI tests).
enum AccessLink {
    Live(Gate),
    Fixed {
        view: Arc<AccessView>,
        log: Arc<[LogLine]>,
        sent: Vec<AccessCommand>,
    },
}

/// The app's handle on what other programs use.
pub struct OtherPrograms {
    /// The profiles the control pipe answers from.
    profiles: Arc<Mutex<Vec<Profile>>>,
    /// The config writer; None for fixtures, or when there is no place for the file.
    writer: Option<ConfigWriter>,
    /// The profiles last handed over, to notice changes.
    published: Option<Vec<Profile>>,
    /// Why the control pipe could not be created, until the banner takes it.
    control_problem: Arc<Mutex<Option<ProgramsProblem>>>,
    /// The requests of `penssh open` to bring the main window to the front.
    front: FrontRequests,
    /// Access control.
    access: AccessLink,
    /// The two rows of Settings › Other programs.
    rows: SettingsRows,
}

impl OtherPrograms {
    /// Starts the control pipe and access control on the engine thread and the config writer
    /// on its own thread. The control pipe is made as the first instance; when that fails
    /// (another PenSSH, or a program of any account that took the name first), the banner says
    /// so. The agent pipe for other programs asks the gate set here before it signs.
    ///
    /// @param engine the engine thread.
    /// @param agent the agent: its snapshot, its keys and the slot of its pipe for programs.
    /// @param setup the pipes and files.
    /// @param notify wakes the UI after a failed config write, a control pipe that failed or a
    ///   change of access control.
    /// @return the handle.
    pub fn start(
        engine: &Engine,
        agent: AgentLink,
        setup: OtherProgramsSetup,
        notify: Notify,
    ) -> OtherPrograms {
        let icon = setup.toast_icon;
        OtherPrograms::start_with(engine, agent, setup, notify, |callbacks| {
            start_toasts(icon, callbacks)
        })
    }

    fn start_with(
        engine: &Engine,
        agent: AgentLink,
        setup: OtherProgramsSetup,
        notify: Notify,
        toasts: impl FnOnce(ToastCallbacks) -> Arc<dyn toast::ToastSink>,
    ) -> OtherPrograms {
        let profiles = Arc::new(Mutex::new(Vec::new()));
        let known_hosts = setup.known_hosts();
        let front = FrontRequests::new(notify.clone());
        // The toast's click and problems reach the gate made just after the toast thread.
        let gate_cell = Arc::new(OnceLock::new());
        let toasts = toasts(ToastCallbacks::of(&gate_cell));
        let gate = Gate::start(
            GateSetup {
                profiles: profiles.clone(),
                agent: agent.view.clone(),
                keys: agent.keys.clone(),
                home: setup.home.clone(),
                known_hosts: known_hosts.clone(),
                own_pid: setup.own_pid,
                times: setup.access_times,
                processes: Arc::new(gate::WindowsProcesses),
                signer: Arc::new(signer::signer_of),
                toasts,
                front: front.clone(),
                notify: notify.clone(),
                secrets: setup.secrets.clone(),
                trusted: gate::TrustedPrograms::new(
                    setup
                        .known_hosts_command
                        .iter()
                        .cloned()
                        .chain(
                            setup
                                .copy_folder
                                .iter()
                                .map(|folder| folder.join(command_copy::COPY_COMMAND)),
                        )
                        .collect(),
                    setup.system_ssh.clone(),
                ),
            },
            engine.handle().clone(),
        );
        let _ = gate_cell.set(gate.downgrade());
        match agent.programs.write() {
            Ok(mut slot) => *slot = Some(gate.clone()),
            Err(poisoned) => *poisoned.into_inner() = Some(gate.clone()),
        }
        let writer = match (setup.config_file.clone(), known_hosts.clone()) {
            (Some(file), Some(known_hosts)) => ConfigWriter::start(
                ConfigTarget {
                    file,
                    public_dir: setup.public_dir.clone(),
                    settings: ConfigSettings {
                        agent_pipe: setup.agent_pipe.clone(),
                        known_hosts,
                        home: setup.home.clone(),
                        // Left out by the writer for an ssh older than 8.5.
                        known_hosts_command: setup.known_hosts_command.clone(),
                    },
                    system_ssh: setup.system_ssh.clone(),
                },
                notify.clone(),
            ),
            _ => None,
        };
        // The control pipe tells `penssh ssh` the version the writer found, so it need not run
        // `ssh -V` itself.
        let ssh_version: SshVersionSource = match writer.as_ref() {
            Some(writer) => writer.version_source(),
            None => Arc::new(|| None),
        };
        let state = ControlState {
            profiles: profiles.clone(),
            agent: agent.view,
            ssh_config: setup.config_file.clone(),
            known_hosts,
            home: setup.home.clone(),
            version: crate::VERSION.to_owned(),
            pid: std::process::id(),
            front: front.clone(),
            gate: Some(gate.clone()),
            ssh_version,
        };
        let control_pipe = setup.control_pipe;
        let control_problem = Arc::new(Mutex::new(None));
        let problem = control_problem.clone();
        let wake = notify.clone();
        engine.handle().spawn(async move {
            let failure = match ControlPipe::create(&control_pipe) {
                Ok(pipe) => pipe.run(state).await.err(),
                Err(error) => Some(error),
            };
            if let Some(error) = failure {
                let found = ProgramsProblem {
                    title: CONTROL_FAILED_TITLE.to_owned(),
                    detail: control_failed_detail(&control_pipe, &error),
                };
                match problem.lock() {
                    Ok(mut slot) => *slot = Some(found),
                    Err(poisoned) => *poisoned.into_inner() = Some(found),
                }
                wake();
            }
        });
        OtherPrograms {
            profiles,
            writer,
            published: None,
            control_problem,
            front,
            access: AccessLink::Live(gate),
            rows: SettingsRows::fixed(RowsView::unavailable()),
        }
    }

    /// A handle that serves and writes nothing (fixtures and tests).
    ///
    /// @return the handle.
    pub fn inactive() -> OtherPrograms {
        OtherPrograms {
            profiles: Arc::new(Mutex::new(Vec::new())),
            writer: None,
            published: None,
            control_problem: Arc::new(Mutex::new(None)),
            front: FrontRequests::new(Arc::new(|| {})),
            access: AccessLink::Fixed {
                view: Arc::new(AccessView::default()),
                log: Arc::from(Vec::new()),
                sent: Vec::new(),
            },
            rows: SettingsRows::fixed(RowsView::unavailable()),
        }
    }

    /// A handle that serves nothing and shows a fixed state of access control (fixtures, the
    /// design preview and UI tests); the commands it gets are kept for [`OtherPrograms::access_sent`].
    ///
    /// @param view the cards, host key dialogs and grants to show.
    /// @param log the Program access log, newest first.
    /// @return the handle.
    pub fn fixed_access(view: AccessView, log: Vec<LogLine>) -> OtherPrograms {
        let mut programs = OtherPrograms::inactive();
        programs.access = AccessLink::Fixed {
            view: Arc::new(view),
            log: Arc::from(log),
            sent: Vec::new(),
        };
        programs
    }

    /// What access control shows now: cards, host key dialogs, whether the dialog is hidden,
    /// the grants. Cheap while nothing changed, so the UI reads it every frame.
    ///
    /// @return the view, shared.
    pub fn access_view(&self) -> Arc<AccessView> {
        match &self.access {
            AccessLink::Live(gate) => gate.view(),
            AccessLink::Fixed { view, .. } => view.clone(),
        }
    }

    /// The Program access log, newest first.
    ///
    /// @return the lines, shared.
    pub fn access_log(&self) -> Arc<[LogLine]> {
        match &self.access {
            AccessLink::Live(gate) => gate.log_lines(),
            AccessLink::Fixed { log, .. } => log.clone(),
        }
    }

    /// Sends an answer or another command to access control.
    ///
    /// @param command the command.
    pub fn send_access(&mut self, command: AccessCommand) {
        match &mut self.access {
            AccessLink::Live(gate) => gate.command(command),
            AccessLink::Fixed { sent, .. } => sent.push(command),
        }
    }

    /// The commands a fixed handle got (UI tests).
    ///
    /// @return the commands in order; empty for a live handle.
    pub fn access_sent(&self) -> &[AccessCommand] {
        match &self.access {
            AccessLink::Live(_) => &[],
            AccessLink::Fixed { sent, .. } => sent,
        }
    }

    /// Hands over the rows of Settings › Other programs: [`SettingsRows::start`] in the app,
    /// [`SettingsRows::fixed`] in fixtures and UI tests.
    ///
    /// @param rows the rows.
    pub fn set_settings_rows(&mut self, rows: SettingsRows) {
        self.rows = rows;
    }

    /// What the rows of Settings › Other programs and their confirmations show (cheap, every
    /// frame).
    ///
    /// @return the view.
    pub fn settings_rows(&self) -> RowsView {
        self.rows.view()
    }

    /// Sends a check or an edit to the rows of Settings › Other programs.
    ///
    /// @param command the command.
    pub fn send_settings_rows(&mut self, command: RowsCommand) {
        self.rows.send(command);
    }

    /// The commands fixed rows got (UI tests).
    ///
    /// @return the commands in order; empty for live rows.
    pub fn settings_rows_sent(&self) -> &[RowsCommand] {
        self.rows.sent()
    }

    /// Takes a request of `penssh open` to bring the main window to the front.
    ///
    /// @return true once per request (several before the call count as one).
    pub fn take_front_request(&self) -> bool {
        self.front.take()
    }

    /// Hands over the profiles; when they changed since the last call, the control pipe answers
    /// from them and the config is written again. Cheap when nothing changed, so it can run
    /// every frame.
    ///
    /// @param profiles the profiles in their saved order.
    pub fn set_profiles(&mut self, profiles: &[Profile]) {
        if self.published.as_deref() == Some(profiles) {
            return;
        }
        self.published = Some(profiles.to_vec());
        match self.profiles.lock() {
            Ok(mut shared) => *shared = profiles.to_vec(),
            Err(poisoned) => *poisoned.into_inner() = profiles.to_vec(),
        }
        if let Some(writer) = self.writer.as_ref() {
            writer.write(profiles.to_vec());
        }
    }

    /// A problem to show in the banner: the control pipe that could not be created (once), or a
    /// config write error the first time its reason comes up.
    ///
    /// @return the problem, or None.
    pub fn take_problem(&self) -> Option<ProgramsProblem> {
        let control = match self.control_problem.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if control.is_some() {
            return control;
        }
        let error: ConfigWriteError = self.writer.as_ref()?.take_new_error()?;
        Some(ProgramsProblem {
            title: generated_config::WRITE_FAILED_TITLE.to_owned(),
            detail: format!("{}: {}", error.path, error.reason),
        })
    }

    /// The version of the ssh of Windows (`ssh -V`).
    ///
    /// @return the version, or None until checked, without the OpenSSH Client, or for fixtures.
    pub fn ssh_version(&self) -> Option<system_ssh::SshVersion> {
        self.writer.as_ref()?.ssh_version()
    }

    /// How many profile lists the config writer has handled (tests).
    ///
    /// @return the count, 0 without a writer.
    pub fn config_writes_handled(&self) -> u64 {
        self.writer.as_ref().map_or(0, ConfigWriter::handled)
    }
}

#[cfg(test)]
mod tests {
    use super::control::{ANSWER_TIME, ControlAnswer, ControlRequest, ask_blocking};
    use super::{CONTROL_FAILED_TITLE, OtherPrograms, OtherProgramsSetup};
    use crate::agent::{AgentLink, AgentSnapshot};
    use crate::engine::Engine;
    use crate::profiles::{Login, Profile};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn profile(name: &str) -> Profile {
        Profile {
            id: format!("id-{name}"),
            name: name.to_owned(),
            host: "web.example.com".to_owned(),
            port: 22,
            user: "deploy".to_owned(),
            login: Login::Password,
            key_file: String::new(),
            proxy_jump: String::new(),
            remote_folder: String::new(),
        }
    }

    #[test]
    fn profiles_reach_the_control_pipe_and_the_config_once_per_change() {
        let test_id = crate::profiles::new_id(&[]);
        let folder = std::env::temp_dir().join(format!("penssh-test-programs-{test_id}"));
        let setup = OtherProgramsSetup {
            control_pipe: format!(r"\\.\pipe\penssh-test-control-{test_id}"),
            agent_pipe: format!(r"\\.\pipe\penssh-test-agent-{test_id}"),
            config_file: Some(folder.join("ssh_config")),
            public_dir: Some(folder.join("public")),
            home: Some(folder.clone()),
            system_ssh: None,
            own_pid: std::process::id(),
            known_hosts_command: None,
            copy_folder: None,
            toast_icon: None,
            access_times: super::access::AccessTimes::default(),
            secrets: Arc::new(crate::secrets::MemorySecrets::default()),
        };
        let engine = Engine::start().unwrap();
        let agent = AgentLink::fixed(AgentSnapshot::starting("a", "b"));
        let mut programs = OtherPrograms::start(&engine, agent, setup.clone(), Arc::new(|| {}));
        programs.set_profiles(&[profile("web-01")]);
        programs.set_profiles(&[profile("web-01")]);
        let deadline = Instant::now() + Duration::from_secs(10);
        let answer = loop {
            let answer = ask_blocking(
                &setup.control_pipe,
                &ControlRequest::Profile {
                    host: "web-01".to_owned(),
                },
                ANSWER_TIME,
            );
            if let Ok(answer) = answer {
                break answer;
            }
            assert!(Instant::now() < deadline, "the control pipe did not open");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(matches!(answer, ControlAnswer::Profile(_)), "{answer:?}");
        while programs.config_writes_handled() < 1 {
            assert!(Instant::now() < deadline, "the config was not written");
            std::thread::sleep(Duration::from_millis(10));
        }
        // The same list twice is one write.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(programs.config_writes_handled(), 1);
        let text = std::fs::read_to_string(folder.join("ssh_config")).unwrap();
        assert!(text.contains("Host web-01\n"), "{text}");
        // known_hosts is under the user folder, so it is written in the ~ form.
        assert!(
            text.contains("UserKnownHostsFile \"~/.ssh/known_hosts\""),
            "{text}"
        );
        assert_eq!(programs.take_problem(), None);

        // A second PenSSH finds the control pipe taken and says so once.
        let second_setup = OtherProgramsSetup {
            config_file: Some(folder.join("second_config")),
            ..setup.clone()
        };
        let agent = AgentLink::fixed(AgentSnapshot::starting("a", "b"));
        let second = OtherPrograms::start(&engine, agent, second_setup, Arc::new(|| {}));
        let problem = loop {
            if let Some(problem) = second.take_problem() {
                break problem;
            }
            assert!(
                Instant::now() < deadline,
                "the second control pipe did not fail"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(problem.title, CONTROL_FAILED_TITLE);
        assert!(
            problem
                .detail
                .starts_with("Another PenSSH (or another program) already uses "),
            "{}",
            problem.detail
        );
        assert!(
            problem.detail.contains(&setup.control_pipe),
            "{}",
            problem.detail
        );
        assert_eq!(second.take_problem(), None);
        drop(second);
        drop(programs);
        drop(engine);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn the_known_hosts_command_is_only_penssh_cli_next_to_the_app() {
        let folder = std::env::temp_dir().join(format!(
            "penssh-test-command-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(folder.join("cli")).unwrap();
        let app_exe = folder.join("penssh.exe");
        // A PenSSH 0.1.0 layout: only `cli\penssh.exe`.
        std::fs::write(folder.join("cli").join("penssh.exe"), b"old").unwrap();
        assert_eq!(super::penssh_command_next_to(&app_exe), None);
        std::fs::write(folder.join("penssh-cli.exe"), b"new").unwrap();
        assert_eq!(
            super::penssh_command_next_to(&app_exe),
            Some(folder.join("penssh-cli.exe"))
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn an_inactive_handle_writes_nothing() {
        let mut programs = OtherPrograms::inactive();
        programs.set_profiles(&[profile("web-01")]);
        assert_eq!(programs.config_writes_handled(), 0);
        assert_eq!(programs.take_problem(), None);
        assert_eq!(programs.ssh_version(), None);
    }
}
