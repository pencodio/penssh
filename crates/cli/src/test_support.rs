//! Test helpers: a temporary user folder with its own files, and a fake [`System`] that records
//! what a command asked, started and ran.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use penssh_core::other_programs::control::{
    ControlAnswer, ControlError, ControlRequest, PongAnswer, StatusAnswer,
};
use penssh_core::profiles::store::KeySources;
use penssh_core::profiles::{Login, Profile};

use crate::context::{AppLookup, Context, Places, SshRun, SshWatch, StartLock, System};
use penssh_core::other_programs::system_ssh::SshVersion;

/// The process id of every ssh the fake system runs.
pub const FAKE_SSH_PID: u32 = 4321;

/// A plain ED25519 test key (the agent's test key of penssh-core).
pub const TEST_KEY: &str = include_str!("../../core/src/agent/test_keys/ed25519_plain");

/// What the fake system was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// A control pipe request.
    Ask(ControlRequest),
    /// PenSSH started: the app and whether minimized.
    StartApp(PathBuf, bool),
    /// PenSSH was allowed the foreground: its process id.
    AllowForeground(u32),
    /// The start lock was asked for.
    LockStart,
    /// ssh ran: the program and its arguments.
    Ssh(PathBuf, Vec<String>),
}

/// The fake system's state.
#[derive(Debug, Default)]
struct FakeState {
    running: bool,
    start_makes_running: bool,
    lock_taken: bool,
    lock_makes_running: bool,
    /// The answer to `open` when it is not `opened`.
    open_answer: Option<ControlAnswer>,
    ssh_exit: i32,
    /// The version `ssh -V` tells.
    ssh_version: Option<SshVersion>,
    /// How often `ssh -V` ran.
    ssh_version_runs: usize,
    /// The ssh version the running PenSSH tells in its `ping` answer.
    app_ssh_version: Option<SshVersion>,
    /// Answers given, in order, to requests other than `status` and `open`.
    answers: std::collections::VecDeque<ControlAnswer>,
    /// The SshWatch of the last ssh run.
    watched: Option<SshWatch>,
    /// What the extra `known_hosts` file of the last ssh run held while ssh ran.
    trusted_file: Option<String>,
    /// The variables the last ssh run got in its environment.
    ssh_env: Vec<(String, String)>,
    /// The answer to `status`, when not the default one.
    status: Option<StatusAnswer>,
    calls: Vec<Call>,
}

/// A system where PenSSH runs or not, as the test says.
#[derive(Debug, Default)]
pub struct FakeSystem {
    state: RefCell<FakeState>,
}

impl FakeSystem {
    /// Says whether PenSSH answers its control pipe.
    pub fn set_running(&self, running: bool) {
        self.state.borrow_mut().running = running;
    }

    /// Sets what PenSSH answers to `open` (an older PenSSH: not `opened`).
    pub fn set_open_answer(&self, answer: ControlAnswer) {
        self.state.borrow_mut().open_answer = Some(answer);
    }

    /// Says that another command holds the start lock until the wait runs out.
    pub fn set_lock_taken(&self, taken: bool) {
        self.state.borrow_mut().lock_taken = taken;
    }

    /// Says that another command started PenSSH while this one waited for the lock.
    pub fn lock_makes_running(&self, makes_running: bool) {
        self.state.borrow_mut().lock_makes_running = makes_running;
    }

    /// Says whether starting PenSSH makes it answer.
    pub fn start_makes_running(&self, makes_running: bool) {
        self.state.borrow_mut().start_makes_running = makes_running;
    }

    /// Sets the exit code ssh returns.
    pub fn set_ssh_exit(&self, code: i32) {
        self.state.borrow_mut().ssh_exit = code;
    }

    /// Sets the version `ssh -V` tells.
    pub fn set_ssh_version(&self, version: Option<SshVersion>) {
        self.state.borrow_mut().ssh_version = version;
    }

    /// Sets the ssh version the running PenSSH knows (its `ping` answer).
    pub fn set_app_ssh_version(&self, version: Option<SshVersion>) {
        self.state.borrow_mut().app_ssh_version = version;
    }

    /// How often `ssh -V` ran.
    pub fn ssh_version_runs(&self) -> usize {
        self.state.borrow().ssh_version_runs
    }

    /// Queues an answer for the next request that is not `status`, `ping` or `open`.
    pub fn push_answer(&self, answer: ControlAnswer) {
        self.state.borrow_mut().answers.push_back(answer);
    }

    /// What the last ssh run was watched with.
    pub fn watched(&self) -> Option<SshWatch> {
        self.state.borrow().watched.clone()
    }

    /// What the extra `known_hosts` file of the last ssh run held while ssh ran.
    pub fn trusted_file(&self) -> Option<String> {
        self.state.borrow().trusted_file.clone()
    }

    /// The variables the last ssh run got in its environment.
    pub fn ssh_env(&self) -> Vec<(String, String)> {
        self.state.borrow().ssh_env.clone()
    }

    /// Sets the answer to every `status` request.
    pub fn set_status(&self, status: StatusAnswer) {
        self.state.borrow_mut().status = Some(status);
    }

    /// The calls so far, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.state.borrow().calls.clone()
    }
}

impl System for FakeSystem {
    fn ask(
        &self,
        _pipe: &str,
        request: &ControlRequest,
        _answer_time: Duration,
    ) -> Result<ControlAnswer, ControlError> {
        let mut state = self.state.borrow_mut();
        state.calls.push(Call::Ask(request.clone()));
        if !state.running {
            return Err(ControlError::NotRunning);
        }
        let status = ControlAnswer::Status(state.status.clone().unwrap_or(StatusAnswer {
            version: "0.2.0".to_owned(),
            pid: 4812,
            keys: Vec::new(),
            ssh_config: None,
            allowed: Vec::new(),
            included: None,
            ssh_version: None,
        }));
        let pong = ControlAnswer::Pong(PongAnswer {
            pid: 4812,
            ssh_version: state.app_ssh_version,
        });
        Ok(match request {
            ControlRequest::Open => state.open_answer.clone().unwrap_or(ControlAnswer::Opened),
            ControlRequest::Status => status,
            ControlRequest::Ping => pong,
            _ => state.answers.pop_front().unwrap_or(status),
        })
    }

    fn start_app(&self, exe: &Path, minimized: bool) -> io::Result<()> {
        let mut state = self.state.borrow_mut();
        state
            .calls
            .push(Call::StartApp(exe.to_path_buf(), minimized));
        if state.start_makes_running {
            state.running = true;
        }
        Ok(())
    }

    fn run_ssh(
        &self,
        ssh: &Path,
        args: &[String],
        env: &[(String, String)],
        watch: &SshWatch,
    ) -> io::Result<SshRun> {
        let mut state = self.state.borrow_mut();
        state
            .calls
            .push(Call::Ssh(ssh.to_path_buf(), args.to_vec()));
        state.watched = Some(watch.clone());
        state.ssh_env = env.to_vec();
        // The file of a `UserKnownHostsFile` option: the last quoted path.
        state.trusted_file = args
            .iter()
            .find_map(|arg| arg.strip_prefix("UserKnownHostsFile="))
            .and_then(|value| value.trim_end_matches('"').rsplit('"').next())
            .and_then(|path| std::fs::read_to_string(path).ok());
        Ok(SshRun {
            code: state.ssh_exit,
            pid: FAKE_SSH_PID,
        })
    }

    fn ssh_version(&self, _ssh: &Path) -> Option<SshVersion> {
        let mut state = self.state.borrow_mut();
        state.ssh_version_runs += 1;
        state.ssh_version
    }

    fn lock_start(&self, _name: &str, _wait: Duration) -> io::Result<Option<StartLock>> {
        let mut state = self.state.borrow_mut();
        state.calls.push(Call::LockStart);
        if state.lock_taken {
            return Ok(None);
        }
        if state.lock_makes_running {
            state.running = true;
        }
        Ok(Some(StartLock::new(|| {})))
    }

    fn allow_foreground(&self, pid: u32) {
        self.state
            .borrow_mut()
            .calls
            .push(Call::AllowForeground(pid));
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time.min(Duration::from_millis(5)));
    }
}

/// What one run printed and returned.
#[derive(Debug)]
pub struct RunResult {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// A temporary user folder, the places in it and a fake system.
pub struct TestSetup {
    folder: PathBuf,
    places: RefCell<Places>,
    pub system: FakeSystem,
}

impl TestSetup {
    /// Makes the folders: `home\.ssh`, `roaming\penssh`, `local\penssh\public` and the copy
    /// folder `local\penssh\cli`, where the command is the copy that Add to PATH makes.
    ///
    /// @param name a name for the folder.
    /// @return the setup.
    pub fn new(name: &str) -> TestSetup {
        let folder = std::env::temp_dir().join(format!(
            "penssh-test-cli-{name}-{}",
            penssh_core::profiles::new_id(&[])
        ));
        let home = folder.join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(folder.join("roaming").join("penssh")).unwrap();
        let public_dir = folder.join("local").join("penssh").join("public");
        std::fs::create_dir_all(&public_dir).unwrap();
        // The askpass helper next to the command, for password profiles of `penssh ssh`.
        let copy_folder = folder.join("local").join("penssh").join("cli");
        std::fs::create_dir_all(&copy_folder).unwrap();
        std::fs::write(copy_folder.join("penssh-askpass.exe"), b"").unwrap();
        let places = Places {
            profiles_file: Some(folder.join("roaming").join("penssh").join("profiles.toml")),
            key_sources: KeySources {
                home: Some(home.clone()),
                ssh_config: Some(home.join(".ssh").join("config")),
                ssh_dir: Some(home.join(".ssh")),
                old_keys: None,
            },
            home: Some(home),
            public_dir: Some(public_dir),
            ssh_config: Some(folder.join("local").join("penssh").join("ssh_config")),
            control_pipe: r"\\.\pipe\penssh-control-test".to_owned(),
            agent_pipe: r"\\.\pipe\penssh-agent-test".to_owned(),
            system_ssh: Some(folder.join("System32").join("OpenSSH").join("ssh.exe")),
            app_exe: AppLookup::Found(folder.join("penssh.exe")),
            command_exe: Some(copy_folder.join("penssh.exe")),
            askpass_exe: Some(copy_folder.join("penssh-askpass.exe")),
            start_mutex: r"Local\penssh-start-test".to_owned(),
            start_wait: Duration::from_millis(50),
        };
        TestSetup {
            folder,
            places: RefCell::new(places),
            system: FakeSystem::default(),
        }
    }

    /// Changes the places.
    pub fn set_places(&self, change: impl FnOnce(&mut Places)) {
        change(&mut self.places.borrow_mut());
    }

    /// Writes the test key into `~/.ssh`.
    ///
    /// @return its path in the `~` form, as a profile names it.
    pub fn write_key(&self, name: &str) -> String {
        std::fs::write(self.folder.join("home").join(".ssh").join(name), TEST_KEY).unwrap();
        format!("~/.ssh/{name}")
    }

    /// Writes `profiles.toml`.
    pub fn write_profiles(&self, profiles: &[Profile]) {
        #[derive(serde::Serialize)]
        struct File<'a> {
            profile: &'a [Profile],
        }
        let text = toml::to_string(&File { profile: profiles }).unwrap();
        std::fs::write(self.profiles_file(), text).unwrap();
    }

    pub fn profiles_file(&self) -> PathBuf {
        self.places.borrow().profiles_file.clone().unwrap()
    }

    pub fn public_dir(&self) -> PathBuf {
        self.places.borrow().public_dir.clone().unwrap()
    }

    pub fn system_ssh(&self) -> PathBuf {
        self.places.borrow().system_ssh.clone().unwrap()
    }

    /// The app the places find.
    ///
    /// @return the app's path; panics when the places find no app.
    pub fn app_exe(&self) -> PathBuf {
        match &self.places.borrow().app_exe {
            AppLookup::Found(app) => app.clone(),
            other => panic!("the test places find no app: {other:?}"),
        }
    }

    pub fn home(&self) -> PathBuf {
        self.places.borrow().home.clone().unwrap()
    }

    pub fn places_command_exe(&self) -> PathBuf {
        self.places.borrow().command_exe.clone().unwrap()
    }

    pub fn agent_pipe(&self) -> String {
        self.places.borrow().agent_pipe.clone()
    }

    /// Runs `penssh` with some words.
    pub fn run(&self, args: &[&str]) -> RunResult {
        let args: Vec<String> = args.iter().map(|word| (*word).to_owned()).collect();
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = {
            let mut context = Context {
                places: self.places.borrow().clone(),
                system: &self.system,
                out: &mut out,
                err: &mut err,
            };
            crate::commands::run(&mut context, &args)
        };
        RunResult {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }
}

impl Drop for TestSetup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A profile whose host is its alias under `example.com`.
///
/// @param name the profile's name.
/// @param login how it logs in.
/// @param key_file its key file, or empty.
/// @return the profile.
pub fn profile(name: &str, login: Login, key_file: &str) -> Profile {
    Profile {
        id: format!(
            "id-{}",
            penssh_core::other_programs::alias::base_alias(name)
        ),
        name: name.to_owned(),
        host: format!(
            "{}.example.com",
            penssh_core::other_programs::alias::base_alias(name)
        ),
        port: 22,
        user: String::new(),
        login,
        key_file: key_file.to_owned(),
        proxy_jump: String::new(),
        terminal: None,
        remote_folder: String::new(),
    }
}
