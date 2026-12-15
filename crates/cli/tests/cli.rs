//! The `penssh` command as a program: its output, exit codes and the ssh it runs. Each test
//! gives the program its own `APPDATA`, `LOCALAPPDATA`, user folder and test pipe suffix, so it
//! never reads the user's files or talks to the user's PenSSH.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use penssh_core::agent::{AgentSnapshot, AgentView};
use penssh_core::other_programs::control::{ControlPipe, ControlState, FrontRequests};
use penssh_core::profiles::{Login, Profile};

/// The program under test.
const PENSSH: &str = env!("CARGO_BIN_EXE_penssh-cli");

/// The askpass helper, copied next to the command where a test needs the copy folder.
const ASKPASS: &str = env!("CARGO_BIN_EXE_penssh-askpass");

/// A plain ED25519 test key (the agent's test key of penssh-core).
const TEST_KEY: &str = include_str!("../../core/src/agent/test_keys/ed25519_plain");

/// A temporary user with its own folders and pipe suffix.
struct TestUser {
    folder: PathBuf,
    suffix: String,
}

impl TestUser {
    fn new(name: &str) -> io::Result<TestUser> {
        let suffix = penssh_core::profiles::new_id(&[]);
        let folder = std::env::temp_dir().join(format!("penssh-test-cli-run-{name}-{suffix}"));
        std::fs::create_dir_all(folder.join("home").join(".ssh"))?;
        std::fs::create_dir_all(folder.join("roaming").join("penssh"))?;
        std::fs::create_dir_all(folder.join("home").join("AppData").join("Local"))?;
        Ok(TestUser { folder, suffix })
    }

    fn write_profiles(&self, profiles: &[Profile]) -> io::Result<()> {
        #[derive(serde::Serialize)]
        struct File<'a> {
            profile: &'a [Profile],
        }
        let text = toml::to_string(&File { profile: profiles }).map_err(io::Error::other)?;
        std::fs::write(
            self.folder
                .join("roaming")
                .join("penssh")
                .join("profiles.toml"),
            text,
        )
    }

    fn write_key(&self, name: &str) -> io::Result<String> {
        std::fs::write(self.folder.join("home").join(".ssh").join(name), TEST_KEY)?;
        Ok(format!("~/.ssh/{name}"))
    }

    /// The command with this user's environment.
    fn command(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .env("APPDATA", self.folder.join("roaming"))
            .env(
                "LOCALAPPDATA",
                self.folder.join("home").join("AppData").join("Local"),
            )
            .env("USERPROFILE", self.folder.join("home"))
            .env(
                penssh_core::pipe_names::TEST_PIPE_SUFFIX_VARIABLE,
                &self.suffix,
            );
        command
    }

    fn run(&self, args: &[&str]) -> io::Result<Output> {
        self.command(Path::new(PENSSH), args).output()
    }

    /// Serves a control pipe for this user's suffix on a thread of its own, as PenSSH would.
    ///
    /// @return once the pipe is open, or the error that kept it from opening.
    fn serve_control_pipe(&self, profiles: Vec<Profile>) -> io::Result<()> {
        let name = penssh_core::pipe_names::control_pipe_for(
            &penssh_core::pipe_names::current_user(),
            Some(&self.suffix),
        );
        let state = ControlState {
            profiles: Arc::new(Mutex::new(profiles)),
            agent: AgentView::fixed(AgentSnapshot::starting("agent", "terminal")),
            ssh_config: None,
            known_hosts: None,
            home: None,
            version: "0.2.0".to_owned(),
            pid: std::process::id(),
            front: FrontRequests::new(Arc::new(|| {})),
            gate: None,
            ssh_version: penssh_core::other_programs::control::no_ssh_version(),
        };
        let (ready_sender, ready) = std::sync::mpsc::channel::<io::Result<()>>();
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = ready_sender.send(Err(error));
                    return;
                }
            };
            runtime.block_on(async move {
                match ControlPipe::create(&name) {
                    Ok(pipe) => {
                        let _ = ready_sender.send(Ok(()));
                        let _ = pipe.run(state).await;
                    }
                    Err(error) => {
                        let _ = ready_sender.send(Err(error));
                    }
                }
            });
        });
        ready.recv().map_err(io::Error::other)?
    }
}

impl Drop for TestUser {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn profile(name: &str, login: Login, key_file: &str) -> Profile {
    Profile {
        id: format!("id-{name}"),
        name: name.to_owned(),
        host: format!("{name}.example.com"),
        port: 22,
        user: "deploy".to_owned(),
        login,
        key_file: key_file.to_owned(),
        proxy_jump: String::new(),
        terminal: None,
        remote_folder: String::new(),
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn version_help_and_a_wrong_command() {
    let user = TestUser::new("basics").unwrap();
    let output = user.run(&["--version"]).unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        text(&output.stdout),
        format!("penssh {}\n", env!("CARGO_PKG_VERSION"))
    );

    for args in [&[][..], &["help"][..], &["--help"][..]] {
        let output = user.run(args).unwrap();
        assert_eq!(output.status.code(), Some(0));
        let help = text(&output.stdout);
        assert!(help.is_ascii());
        assert!(
            help.starts_with("penssh: use PenSSH profiles from the command line.\n"),
            "{help}"
        );
        assert!(
            help.contains("  The hosts are in ~/AppData/Local/penssh/ssh_config.\n"),
            "{help}"
        );
    }

    let output = user.run(&["fly"]).unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        text(&output.stderr),
        "penssh: there is no command \"fly\". Run \"penssh --help\" to see the commands.\n"
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn list_reads_the_profiles_without_penssh() {
    let user = TestUser::new("list").unwrap();
    let key = user.write_key("servers_ed25519").unwrap();
    user.write_profiles(&[
        profile("web-01", Login::Key, &key),
        profile("db", Login::Password, ""),
    ])
    .unwrap();
    let output = user.run(&["list"]).unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(
        text(&output.stdout),
        "HOST    LOGIN     ADDRESS                    KEY\n\
         web-01  key       deploy@web-01.example.com  servers_ed25519\n\
         db      password  deploy@db.example.com      none\n"
    );
}

#[test]
fn ssh_runs_the_system_ssh_even_when_another_is_first_on_path() {
    let user = TestUser::new("system-ssh").unwrap();
    let key = user.write_key("servers_ed25519").unwrap();
    let profiles = vec![profile("web-01", Login::Key, &key)];
    user.write_profiles(&profiles).unwrap();
    user.serve_control_pipe(profiles).unwrap();
    // Another ssh.exe first on PATH: a copy of penssh itself, which would refuse ssh's words.
    let other = user.folder.join("other-ssh");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::copy(PENSSH, other.join("ssh.exe")).unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![other];
    paths.extend(std::env::split_paths(&path));
    let output = user
        .command(Path::new(PENSSH), &["ssh", "-V", "web-01"])
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    let stderr = text(&output.stderr);
    match penssh_core::other_programs::system_ssh::find() {
        // `-V` makes ssh print its version and stop before it connects.
        Some(_) => {
            assert_eq!(output.status.code(), Some(0), "{stderr}");
            assert!(stderr.starts_with("OpenSSH_for_Windows_"), "{stderr}");
            // The key's public file was made for ssh.
            let public = user
                .folder
                .join("home")
                .join("AppData")
                .join("Local")
                .join("penssh")
                .join("public");
            let written: Vec<_> = std::fs::read_dir(public).unwrap().collect();
            assert_eq!(written.len(), 1);
        }
        None => {
            assert_eq!(output.status.code(), Some(5), "{stderr}");
            assert!(stderr.starts_with("penssh: the ssh of Windows was not found."));
        }
    }
}

#[test]
fn the_copy_on_path_ends_with_3_when_its_note_names_a_penssh_that_is_gone() {
    let user = TestUser::new("not-started").unwrap();
    user.write_profiles(&[profile("db", Login::Password, "")])
        .unwrap();
    // The copy that Add to PATH makes, in this user's copy folder, with a note naming a
    // penssh.exe that is not there.
    let copy_folder = user
        .folder
        .join("home")
        .join("AppData")
        .join("Local")
        .join("penssh")
        .join("cli");
    std::fs::create_dir_all(&copy_folder).unwrap();
    let copy = copy_folder.join("penssh.exe");
    std::fs::copy(PENSSH, &copy).unwrap();
    std::fs::copy(ASKPASS, copy_folder.join("penssh-askpass.exe")).unwrap();
    let gone = user.folder.join("PenSSH").join("penssh.exe");
    std::fs::write(
        copy_folder.join(penssh_core::other_programs::command_copy::APP_NOTE),
        format!("{}\n", gone.display()),
    )
    .unwrap();
    let output = user.command(&copy, &["ssh", "db"]).output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(
        text(&output.stderr),
        format!(
            "penssh: PenSSH was not found at {}. Ask the user to start PenSSH; it updates the penssh command.\n",
            gone.display()
        )
    );
}
