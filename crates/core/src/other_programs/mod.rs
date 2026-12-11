//! Other programs use PenSSH's profiles (docs/spec.md, Milestone 11): the control pipe that the
//! `penssh` command talks to, the aliases that name profiles for ssh, the generated ssh config
//! and the ssh of Windows.
//!
//! The app starts [`OtherPrograms`] once, hands it the profiles whenever they change and shows the
//! config writer's errors; the work runs on the engine thread (the control pipe) and on the
//! config writer's own thread.

pub mod alias;
pub mod control;
pub mod generated_config;
pub mod system_ssh;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::agent::{AgentView, Notify};
use crate::engine::Engine;
use crate::profiles::Profile;
use control::{ControlPipe, ControlState, FrontRequests};
use generated_config::{ConfigSettings, ConfigTarget, ConfigWriteError, ConfigWriter};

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
}

impl OtherPrograms {
    /// Starts the control pipe on the engine thread and the config writer on its own thread.
    /// The control pipe is made as the first instance; when that fails (another PenSSH, or a
    /// program of any account that took the name first), the banner says so.
    ///
    /// @param engine the engine thread.
    /// @param agent the agent's snapshot, for the status answer.
    /// @param setup the pipes and files.
    /// @param notify wakes the UI after a failed config write or control pipe.
    /// @return the handle.
    pub fn start(
        engine: &Engine,
        agent: AgentView,
        setup: OtherProgramsSetup,
        notify: Notify,
    ) -> OtherPrograms {
        let profiles = Arc::new(Mutex::new(Vec::new()));
        let known_hosts = setup.known_hosts();
        let front = FrontRequests::new(notify.clone());
        let state = ControlState {
            profiles: profiles.clone(),
            agent,
            ssh_config: setup.config_file.clone(),
            known_hosts: known_hosts.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            pid: std::process::id(),
            front: front.clone(),
        };
        let control_pipe = setup.control_pipe.clone();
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
        let writer = match (setup.config_file, known_hosts) {
            (Some(file), Some(known_hosts)) => ConfigWriter::start(
                ConfigTarget {
                    file,
                    public_dir: setup.public_dir,
                    settings: ConfigSettings {
                        agent_pipe: setup.agent_pipe,
                        known_hosts,
                        home: setup.home,
                        // Added in step 3 of Milestone 11 (host keys of other programs).
                        known_hosts_command: None,
                    },
                    system_ssh: setup.system_ssh,
                },
                notify,
            ),
            _ => None,
        };
        OtherPrograms {
            profiles,
            writer,
            published: None,
            control_problem,
            front,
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
        }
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
    use crate::agent::{AgentSnapshot, AgentView};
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
            terminal: None,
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
        };
        let engine = Engine::start().unwrap();
        let agent = AgentView::fixed(AgentSnapshot::starting("a", "b"));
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
        let agent = AgentView::fixed(AgentSnapshot::starting("a", "b"));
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
    fn an_inactive_handle_writes_nothing() {
        let mut programs = OtherPrograms::inactive();
        programs.set_profiles(&[profile("web-01")]);
        assert_eq!(programs.config_writes_handled(), 0);
        assert_eq!(programs.take_problem(), None);
        assert_eq!(programs.ssh_version(), None);
    }
}
