//! `penssh-askpass` as a program (docs/spec.md, Milestone 11, Tests). A password login itself
//! cannot be tried on the test server, so the helper is checked against test control pipes: one
//! that answers fixed messages (the password on standard output only, each refusal with its line
//! and exit 1), and PenSSH's own access control with a test pipe suffix and passwords in memory,
//! which refuses a helper that `penssh ssh` did not start.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use penssh_core::agent::KeyAgent;
use penssh_core::agent::security::PipeSecurity;
use penssh_core::engine::Engine;
use penssh_core::other_programs::access::AccessTimes;
use penssh_core::other_programs::control::{
    ControlAnswer, ControlRequest, PasswordRefusal, PasswordText, read_message, wiped_json,
    write_message,
};
use penssh_core::other_programs::{OtherPrograms, OtherProgramsSetup};
use penssh_core::profiles::{Login, Profile};
use penssh_core::secrets::{MemorySecrets, Secret, SecretStore};
use penssh_core::settings::LockAfter;

/// The program under test.
const ASKPASS: &str = env!("CARGO_BIN_EXE_penssh-askpass");

/// ssh's prompt for a password.
const PROMPT: &str = "deploy@db.example.com's password: ";

/// A temporary folder, deleted at the end.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// PenSSH for the test: its control pipe with access control.
struct TestPenssh {
    programs: OtherPrograms,
    secrets: Arc<MemorySecrets>,
    suffix: String,
    _engine: Engine,
    _agent: KeyAgent,
    _folder: Folder,
}

/// Starts PenSSH's other-programs part with a test pipe suffix and two password profiles.
///
/// @return it, once its control pipe answers, or the error that kept it from starting.
fn start_penssh() -> std::io::Result<TestPenssh> {
    let test_id = penssh_core::profiles::new_id(&[]);
    let suffix = format!("a{}", &test_id[..8]);
    let folder = Folder(std::env::temp_dir().join(format!("penssh-test-askpass-{test_id}")));
    std::fs::create_dir_all(folder.0.join("home").join(".ssh"))?;
    let user = penssh_core::pipe_names::current_user();
    let agent_pipe = penssh_core::pipe_names::agent_pipe_for(&user, Some(&suffix));
    let engine = Engine::start()?;
    let agent = KeyAgent::start_with_pipe(
        &engine,
        LockAfter::Hour1,
        &agent_pipe,
        Some(folder.0.join("public")),
        Arc::new(|| {}),
    );
    let secrets = Arc::new(MemorySecrets::default());
    let setup = OtherProgramsSetup {
        control_pipe: penssh_core::pipe_names::control_pipe_for(&user, Some(&suffix)),
        agent_pipe,
        config_file: Some(folder.0.join("ssh_config")),
        public_dir: Some(folder.0.join("public")),
        home: Some(folder.0.join("home")),
        system_ssh: None,
        // The test process is the program that asks, so it is not PenSSH's own.
        own_pid: 0,
        known_hosts_command: None,
        copy_folder: None,
        toast_icon: None,
        access_times: AccessTimes::default(),
        secrets: secrets.clone(),
    };
    let mut programs = OtherPrograms::start(&engine, agent.link(), setup, Arc::new(|| {}));
    programs.set_profiles(&[password_profile("db"), password_profile("vault")]);
    let control = penssh_core::pipe_names::control_pipe_for(&user, Some(&suffix));
    let deadline = Instant::now() + Duration::from_secs(20);
    while penssh_core::other_programs::control::ask_blocking(
        &control,
        &penssh_core::other_programs::control::ControlRequest::Status,
        Duration::from_secs(2),
    )
    .is_err()
    {
        assert!(Instant::now() < deadline, "the control pipe did not open");
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(TestPenssh {
        programs,
        secrets,
        suffix,
        _engine: engine,
        _agent: agent,
        _folder: folder,
    })
}

fn password_profile(name: &str) -> Profile {
    Profile {
        id: format!("id-{name}"),
        name: name.to_owned(),
        host: format!("{name}.example.com"),
        port: 22,
        user: "deploy".to_owned(),
        login: Login::Password,
        key_file: String::new(),
        proxy_jump: String::new(),
        terminal: None,
        remote_folder: String::new(),
    }
}

/// The helper as ssh runs it: the prompt as its argument, the profile in `PENSSH_PROFILE`.
///
/// @param suffix the test pipe suffix of the PenSSH to ask.
/// @param prompt ssh's prompt.
/// @param profile the profile id, or None to leave the variable out.
/// @return the command.
fn askpass(suffix: &str, prompt: &str, profile: Option<&str>) -> Command {
    let mut command = Command::new(Path::new(ASKPASS));
    command
        .arg(prompt)
        .env(penssh_core::pipe_names::TEST_PIPE_SUFFIX_VARIABLE, suffix)
        .env_remove("PENSSH_PROFILE");
    if let Some(profile) = profile {
        command.env("PENSSH_PROFILE", profile);
    }
    command
}

/// Runs the helper to its end; PenSSH must open no card for it.
///
/// @param penssh the test PenSSH.
/// @param command the helper.
/// @return what it printed and returned, or why it could not run or the card that opened.
fn run_without_card(penssh: &mut TestPenssh, mut command: Command) -> std::io::Result<Output> {
    let started = Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "penssh-askpass did not end"
        );
        if let Some(card) = penssh.programs.access_view().cards.first() {
            let _ = child.kill();
            return Err(std::io::Error::other(format!("a card opened: {card:?}")));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    child.wait_with_output()
}

/// The text of some output.
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn askpass_run_by_a_program_itself_gets_no_password() {
    let mut penssh = start_penssh().unwrap();
    penssh
        .secrets
        .write(
            &penssh_core::ssh::plan::profile_password_target("id-db"),
            &Secret::from("saved-password"),
        )
        .unwrap();
    let suffix = penssh.suffix.clone();
    // Not under the ssh that `penssh ssh` started for the profile: refused at once, no card.
    let output = run_without_card(&mut penssh, askpass(&suffix, PROMPT, Some("id-db"))).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    assert_eq!(
        text(&output.stderr).trim_end(),
        "penssh-askpass: access denied in PenSSH."
    );
    let log = penssh.programs.access_log();
    assert_eq!(
        log.first().map(|line| line.result.as_str()),
        Some("refused, not asked by penssh ssh")
    );
    assert!(!format!("{log:?}").contains("saved-password"));
}

/// Serves one control pipe connection with a fixed answer, as PenSSH would. The pipe gets
/// PenSSH's own security descriptor: with the default one, a test run elevated (GitHub's Windows
/// runners) makes a pipe owned by Administrators, which penssh-askpass rightly refuses.
///
/// @param suffix the test pipe suffix.
/// @param answer the answer to the request.
/// @return the request it got, once answered, or the error that kept it from serving.
fn serve_once(
    suffix: &str,
    answer: ControlAnswer,
) -> std::io::Result<std::sync::mpsc::Receiver<std::io::Result<ControlRequest>>> {
    use tokio::net::windows::named_pipe::ServerOptions;

    let name = penssh_core::pipe_names::control_pipe_for(
        &penssh_core::pipe_names::current_user(),
        Some(suffix),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let security = PipeSecurity::current_user_only()?;
    let server = {
        let _entered = runtime.enter();
        let mut options = ServerOptions::new();
        options.first_pipe_instance(true);
        // SAFETY: the security attributes live in `security`, which outlives the call.
        unsafe { options.create_with_security_attributes_raw(&name, security.as_attributes_ptr())? }
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let served = runtime.block_on(async move {
            let mut server = server;
            server.connect().await?;
            let request = read_message(&mut server)
                .await
                .map_err(|error| std::io::Error::other(format!("{error:?}")))?;
            let request: ControlRequest =
                serde_json::from_slice(&request).map_err(std::io::Error::other)?;
            let bytes = wiped_json(&answer).map_err(std::io::Error::other)?;
            write_message(&mut server, &bytes)
                .await
                .map_err(|error| std::io::Error::other(format!("{error:?}")))?;
            Ok(request)
        });
        let _ = sender.send(served);
    });
    Ok(receiver)
}

#[test]
fn askpass_writes_the_password_from_penssh_to_standard_output_only() {
    let suffix = format!("p{}", &penssh_core::profiles::new_id(&[])[..8]);
    let password = Secret::from("saved-p\u{e4}ss \"word\"");
    let served = serve_once(
        &suffix,
        ControlAnswer::Password {
            password: PasswordText::new(&password),
        },
    )
    .unwrap();
    let output = askpass(&suffix, PROMPT, Some("id-db"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", text(&output.stderr));
    assert_eq!(output.stdout, "saved-p\u{e4}ss \"word\"\n".as_bytes());
    assert_eq!(text(&output.stderr), "");
    assert_eq!(
        served
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap(),
        ControlRequest::Password {
            profile: "id-db".to_owned()
        }
    );

    // A refusal: its line, exit 1, nothing on stdout.
    let served = serve_once(
        &suffix,
        ControlAnswer::PasswordRefused {
            reason: PasswordRefusal::NoPassword,
            profile: "db".to_owned(),
        },
    )
    .unwrap();
    let output = askpass(&suffix, PROMPT, Some("id-db"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    assert_eq!(
        text(&output.stderr).trim_end(),
        "penssh-askpass: no password for db."
    );
    assert!(served.recv_timeout(Duration::from_secs(10)).is_ok());
}

#[test]
fn askpass_refuses_other_prompts_and_says_why_it_has_no_password() {
    let mut penssh = start_penssh().unwrap();
    let suffix = penssh.suffix.clone();
    let cases = [
        (
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
            Some("id-db"),
            "penssh-askpass: PenSSH answers only password prompts.",
        ),
        (
            "Enter passphrase for key 'C:\\Users\\dev/.ssh/id_ed25519': ",
            Some("id-db"),
            "penssh-askpass: PenSSH answers only password prompts.",
        ),
        (
            PROMPT,
            None,
            "penssh-askpass: PENSSH_PROFILE is not set: ssh was not started by \"penssh ssh\".",
        ),
        (
            PROMPT,
            Some("id-gone"),
            "penssh-askpass: no password for id-gone.",
        ),
    ];
    for (prompt, profile, line) in cases {
        let output = run_without_card(&mut penssh, askpass(&suffix, prompt, profile)).unwrap();
        assert_eq!(output.status.code(), Some(1), "{prompt}");
        assert_eq!(text(&output.stdout), "", "{prompt}");
        assert_eq!(text(&output.stderr).trim_end(), line, "{prompt}");
    }

    // No PenSSH answers on another suffix.
    let output = askpass("nobody-here", PROMPT, Some("id-db"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text(&output.stdout), "");
    assert_eq!(
        text(&output.stderr).trim_end(),
        "penssh-askpass: PenSSH is not running."
    );
}
