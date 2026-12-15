//! Real SFTP connections (docs/spec.md, Milestone 6, Tests).
//!
//! Run with `cargo test -p penssh-core --test sftp_real -- --ignored --test-threads=1`. The tests
//! unlock `~/.ssh/servers_rsa` in the built-in agent and connect to `cayhost-buondua` from
//! `~/.ssh/config`, directly and through ProxyJump `cayhost`. They work only in
//! `~/tmp/penssh-test-<random>` on the server, which they create and remove, and they use a
//! temporary `known_hosts` file and no Credential Manager.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers of a test stop it on the first failure"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use penssh_core::agent::{AgentCommand, AgentKeys, KeyAgent, LockAfter};
use penssh_core::engine::Engine;
use penssh_core::entry::EntryKind;
use penssh_core::places::{Places, PlacesData};
use penssh_core::profiles::ssh_config::SshConfig;
use penssh_core::sftp::remote;
use penssh_core::ssh::connect::{self, Attempt, Failure, Live};
use penssh_core::ssh::plan::{self, LoginPlan, Plan};
use penssh_core::ssh::{Answers, Event, Prompt, PromptAnswer, Settings, SharedAnswers, Talk};
use tokio::sync::mpsc;

/// The server the tests work on.
const HOST: &str = "cayhost-buondua";
/// The jump host of the ProxyJump test.
const JUMP: &str = "cayhost";
/// A valid ED25519 key that is not the server's, for the changed-key test.
const WRONG_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";

/// How the test answers a prompt.
#[derive(Clone, Copy)]
enum HostKeyAnswer {
    /// Trust a new key and save it; cancel a changed key.
    TrustNewCancelChanged,
    /// Replace a changed key.
    ReplaceChanged,
}

/// The agent with `servers_rsa` unlocked, and the engine that runs it.
struct UnlockedAgent {
    _engine: Engine,
    agent: KeyAgent,
}

/// Starts the agent on a test pipe and unlocks `~/.ssh/servers_rsa`.
///
/// @return the running agent with one unlocked key.
fn unlock_servers_key() -> UnlockedAgent {
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let engine = Engine::start().unwrap();
    let pipe = format!(
        r"\\.\pipe\penssh-test-sftp-{}",
        penssh_core::profiles::new_id(&[])
    );
    let mut agent =
        KeyAgent::start_with_pipe(&engine, LockAfter::default(), &pipe, None, Arc::new(|| {}));
    agent.send(AgentCommand::AddAndUnlock(ssh_dir.join("servers_rsa")));
    let deadline = Instant::now() + Duration::from_secs(20);
    while agent.snapshot().unlocked_count() != 1 {
        assert!(Instant::now() < deadline, "servers_rsa did not unlock");
        std::thread::sleep(Duration::from_millis(100));
    }
    UnlockedAgent {
        _engine: engine,
        agent,
    }
}

/// Builds the plan for `cayhost-buondua`, optionally through `cayhost`. The hops log in with the
/// unlocked keys only: no key files, so the test proves the agent's key is used.
///
/// @param through_jump true to put `cayhost` in front as a jump host.
/// @return the plan.
fn test_plan(through_jump: bool) -> Plan {
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let home = penssh_core::paths::home_dir().unwrap();
    let config = SshConfig::load(&ssh_dir.join("config"), &ssh_dir, Some(&home));
    let user = plan::windows_user();
    let mut test_plan = plan::for_config_host(HOST, &config.hosts, &user).unwrap();
    if through_jump {
        let jump_plan = plan::for_config_host(JUMP, &config.hosts, &user).unwrap();
        let jump = jump_plan.destination().unwrap().clone();
        test_plan.hops.insert(0, jump);
    }
    for hop in &mut test_plan.hops {
        hop.login = LoginPlan::Config {
            identity_files: Vec::new(),
        };
        hop.password_target = None;
    }
    test_plan
}

/// A temporary `known_hosts` path that does not exist yet.
///
/// @return the path in the system temp folder.
fn temporary_known_hosts() -> PathBuf {
    std::env::temp_dir().join(format!(
        "penssh-test-known-hosts-{}",
        penssh_core::profiles::new_id(&[])
    ))
}

/// Connects once, answering the prompts as told, and records every prompt.
///
/// @param plan the plan.
/// @param agent the unlocked keys.
/// @param known_hosts the temporary `known_hosts` file.
/// @param answer how to answer host key prompts.
/// @param runtime the runtime to run on.
/// @return the connection or failure, and the prompts that were asked.
fn connect_once(
    plan: &Plan,
    agent: &AgentKeys,
    known_hosts: &Path,
    answer: HostKeyAnswer,
    runtime: &tokio::runtime::Runtime,
) -> (Result<Live, Failure>, Vec<Prompt>) {
    let settings = Settings {
        known_hosts: known_hosts.to_path_buf(),
        credentials: false,
        home: penssh_core::paths::home_dir(),
        settings_file: None,
        tar_stream: true,
        edit_temp: None,
        journal: None,
        open_copies: false,
        places: Places::in_memory(PlacesData::default()),
    };
    let answers: SharedAnswers = Arc::new(Mutex::new(Answers::default()));
    let asked: Arc<Mutex<Vec<Prompt>>> = Arc::new(Mutex::new(Vec::new()));
    let (sender, mut events) = mpsc::unbounded_channel::<(u64, Event)>();
    let talk = Talk::new(sender, 1);
    let recorded = Arc::clone(&asked);
    runtime.block_on(async move {
        let answering = tokio::spawn(async move {
            while let Some((_, event)) = events.recv().await {
                if let Event::Ask(prompt, reply) = event {
                    let response = answer_prompt(&prompt, answer);
                    recorded.lock().unwrap().push(prompt);
                    let _ = reply.send(response);
                }
            }
        });
        let attempt = Attempt {
            plan,
            settings: &settings,
            agent,
            answers: &answers,
            talk: &talk,
        };
        let result = connect::connect(&attempt).await;
        drop(talk);
        answering.abort();
        let prompts = asked.lock().unwrap().clone();
        (result, prompts)
    })
}

/// The test's answer to one prompt.
///
/// @param prompt the question.
/// @param answer how to answer host key prompts.
/// @return the answer; Cancel for passwords and passphrases.
fn answer_prompt(prompt: &Prompt, answer: HostKeyAnswer) -> PromptAnswer {
    match (prompt, answer) {
        (Prompt::HostKeyNew { .. }, _) => PromptAnswer::TrustHostKey { save: true },
        (Prompt::HostKeyChanged { .. }, HostKeyAnswer::ReplaceChanged) => {
            PromptAnswer::ReplaceHostKey
        }
        _ => PromptAnswer::Cancel,
    }
}

/// Makes a current-thread runtime for one test.
///
/// @return the runtime.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Lists, creates, renames and deletes in `~/tmp/penssh-test-<random>` and removes it.
///
/// @param live the connection.
/// @param runtime the runtime it runs on.
fn work_in_test_folder(live: &Live, runtime: &tokio::runtime::Runtime) {
    let sftp = Arc::clone(&live.sftp);
    let tmp = remote::join(live.home.as_deref().unwrap(), "tmp");
    let folder = remote::join(
        &tmp,
        &format!("penssh-test-{}", penssh_core::profiles::new_id(&[])),
    );
    runtime.block_on(async move {
        remote::create_folder(&sftp, &folder).await.unwrap();
        let listed = remote::list(&sftp, &tmp).await.unwrap();
        let name = folder.rsplit('/').next().unwrap();
        assert!(
            listed
                .iter()
                .any(|entry| entry.name == name && entry.kind == EntryKind::Folder),
            "the new folder is listed"
        );

        let sub = remote::join(&folder, "sub");
        remote::create_folder(&sftp, &sub).await.unwrap();
        drop(sftp.create(remote::join(&sub, "note.txt")).await.unwrap());
        // OpenSSH takes the two paths of SSH_FXP_SYMLINK in the reverse order: target first.
        sftp.symlink(sub.clone(), remote::join(&folder, "link-to-sub"))
            .await
            .unwrap();

        let renamed = remote::join(&folder, "renamed");
        remote::rename(&sftp, &sub, &renamed).await.unwrap();
        // Rename never replaces an existing name.
        assert!(
            remote::rename(&sftp, &renamed, &remote::join(&folder, "link-to-sub"))
                .await
                .is_err()
        );
        let inside = remote::list(&sftp, &folder).await.unwrap();
        let mut names: Vec<&str> = inside.iter().map(|entry| entry.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["link-to-sub", "renamed"]);
        let file = remote::list(&sftp, &renamed).await.unwrap();
        assert_eq!(file.len(), 1);
        assert_eq!(file[0].name, "note.txt");

        let deleted = penssh_core::delete::sftp::delete(
            sftp.as_ref(),
            std::slice::from_ref(&folder),
            &penssh_core::jobs::progress::JobProgress::default(),
        )
        .await
        .unwrap();
        assert!(deleted.failures.is_empty(), "{deleted:?}");
        let after = remote::list(&sftp, &tmp).await.unwrap();
        assert!(
            after.iter().all(|entry| entry.name != name),
            "the folder is gone"
        );
    });
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn connects_and_works_in_a_test_folder() {
    let unlocked = unlock_servers_key();
    let runtime = runtime();
    let known_hosts = temporary_known_hosts();
    let (result, prompts) = connect_once(
        &test_plan(false),
        &unlocked.agent.keys(),
        &known_hosts,
        HostKeyAnswer::TrustNewCancelChanged,
        &runtime,
    );
    let live = result.expect("connected");
    assert_eq!(prompts.len(), 1, "one unknown host key: {prompts:?}");
    assert!(matches!(prompts[0], Prompt::HostKeyNew { .. }));
    work_in_test_folder(&live, &runtime);
    drop(live);
    let _ = std::fs::remove_file(&known_hosts);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost and cayhost-buondua servers"]
fn connects_through_a_jump_host() {
    let unlocked = unlock_servers_key();
    let runtime = runtime();
    let known_hosts = temporary_known_hosts();
    let (result, prompts) = connect_once(
        &test_plan(true),
        &unlocked.agent.keys(),
        &known_hosts,
        HostKeyAnswer::TrustNewCancelChanged,
        &runtime,
    );
    let live = result.expect("connected through the jump host");
    assert_eq!(live.handles.len(), 2);
    // Both hops are the same address: the second key check finds the key the first one saved.
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    work_in_test_folder(&live, &runtime);
    drop(live);
    let _ = std::fs::remove_file(&known_hosts);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_changed_host_key_is_refused_or_replaced() {
    let unlocked = unlock_servers_key();
    let runtime = runtime();
    let known_hosts = temporary_known_hosts();
    let plan = test_plan(false);
    let host = plan.destination().unwrap().host.clone();
    std::fs::write(&known_hosts, format!("{host} {WRONG_KEY}\n")).unwrap();

    let (refused, prompts) = connect_once(
        &plan,
        &unlocked.agent.keys(),
        &known_hosts,
        HostKeyAnswer::TrustNewCancelChanged,
        &runtime,
    );
    let failure = refused
        .err()
        .expect("a changed key is not accepted on Cancel");
    assert!(!failure.retry_can_help);
    assert!(matches!(
        prompts.as_slice(),
        [Prompt::HostKeyChanged { .. }]
    ));
    let unchanged = std::fs::read_to_string(&known_hosts).unwrap();
    assert!(unchanged.contains(WRONG_KEY));

    let (replaced, prompts) = connect_once(
        &plan,
        &unlocked.agent.keys(),
        &known_hosts,
        HostKeyAnswer::ReplaceChanged,
        &runtime,
    );
    drop(replaced.expect("connected after replacing the key"));
    assert!(matches!(
        prompts.as_slice(),
        [Prompt::HostKeyChanged { .. }]
    ));
    let saved = std::fs::read_to_string(&known_hosts).unwrap();
    assert!(!saved.contains(WRONG_KEY), "the old key is gone");
    let keys = saved.lines().filter(|line| !line.trim().is_empty()).count();
    assert_eq!(keys, 1, "{saved:?}");

    // Now the key is known: no prompt at all.
    let (known, prompts) = connect_once(
        &plan,
        &unlocked.agent.keys(),
        &known_hosts,
        HostKeyAnswer::TrustNewCancelChanged,
        &runtime,
    );
    drop(known.expect("connected with the saved key"));
    assert!(prompts.is_empty(), "{prompts:?}");
    let _ = std::fs::remove_file(&known_hosts);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn a_broken_listing_session_is_opened_again_once_then_the_first_session_lists() {
    let unlocked = unlock_servers_key();
    let runtime = runtime();
    let known_hosts = temporary_known_hosts();
    let (result, _) = connect_once(
        &test_plan(false),
        &unlocked.agent.keys(),
        &known_hosts,
        HostKeyAnswer::TrustNewCancelChanged,
        &runtime,
    );
    let live = result.expect("connected");
    let lister = remote::Lister::new(
        live.listing.clone(),
        live.handles.last().cloned(),
        Arc::clone(&live.sftp),
    );
    let home = live.home.clone().unwrap();
    runtime.block_on(async {
        let named = lister.list(&home).await.unwrap();
        assert!(!named.is_empty());
        assert!(named.iter().all(|entry| entry.owner.is_some()), "{named:?}");

        // The channel closes while the connection stays up: it is opened again.
        let first = lister.listing_session().expect("a listing session");
        first.close_session().unwrap();
        let again = lister.list(&home).await.unwrap();
        assert!(again.iter().all(|entry| entry.owner.is_some()), "{again:?}");
        let reopened = lister.listing_session().expect("opened again");
        assert!(!Arc::ptr_eq(&first, &reopened));

        // It breaks again: the first session lists from then on, with numbers only.
        reopened.close_session().unwrap();
        let numbers = lister.list(&home).await.unwrap();
        assert!(lister.listing_session().is_none());
        assert_eq!(numbers.len(), named.len());
        assert!(
            numbers
                .iter()
                .all(|entry| entry.owner.is_none() && entry.uid.is_some()),
            "{numbers:?}"
        );
    });
    drop(live);
    let _ = std::fs::remove_file(&known_hosts);
}
