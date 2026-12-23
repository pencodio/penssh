//! Unit tests of this module.

use super::{
    AccessStart, Gate, GateSetup, PasswordReply, Processes, ProfileHostKey, SshWatch,
    TrustedPrograms, is_same_program, known_hosts_host, known_hosts_line,
};
use crate::agent::keys::tests::{ED25519_ENCRYPTED, ED25519_PLAIN};
use crate::agent::list::LockAfter;
use crate::agent::state::AgentCore;
use crate::agent::{AgentCommand, AgentKeys, AgentSnapshot, AgentView, KeyAgent};
use crate::engine::Engine;
use crate::other_programs::access::{
    AccessCommand, AccessResult, AccessTimes, AllowScope, CardKind, CardRequest, HostKeyDecision,
    ProfileRef, SshOutcome, ToastAction,
};
use crate::other_programs::control::{FrontRequests, HostNeed, PasswordRefusal};
use crate::other_programs::process::tests::FakeProcesses;
use crate::other_programs::process::{Requester, walk};
use crate::other_programs::process_exit::ExitWait;
use crate::other_programs::signer::Signer;
use crate::other_programs::toast::ToastSink;
use crate::other_programs::toast::tests::RecordedToasts;
use crate::other_programs::{AccessLink, OtherPrograms, OtherProgramsSetup};
use crate::profiles::{Login, Profile};
use crate::secrets::{MemorySecrets, Secret, SecretStore};
use russh::keys::ssh_key::{HashAlg, PrivateKey, PublicKey};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const OWN: u32 = 4242;

const HOST_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

/// The process table: claude.exe (80) runs bash.exe (90), which runs ssh.exe 100 (for "shop")
/// and 300 (for a host no profile has) and the penssh command 190, which runs ssh.exe 200.
/// PenSSH (4242) runs ssh.exe 400.
struct FakeTable {
    table: Mutex<FakeProcesses>,
    running: Arc<Mutex<Vec<u32>>>,
    /// How many waits for a process's end were opened.
    exit_waits: std::sync::atomic::AtomicUsize,
    /// How many waits for a process's end were stopped, and how many of those waits returned.
    exit_stops: Arc<ExitStops>,
    /// How often the gate asked whether a process runs.
    running_asked: std::sync::atomic::AtomicUsize,
}

/// A wait on a fake process: it ends when the test takes the process off the running list.
struct FakeExit {
    pid: u32,
    running: Arc<Mutex<Vec<u32>>>,
    stopped: std::sync::atomic::AtomicBool,
    stops: Arc<ExitStops>,
}

/// Counts what happened to stopped waits.
#[derive(Default)]
struct ExitStops {
    /// Calls of `stop`.
    stopped: std::sync::atomic::AtomicUsize,
    /// Waits that returned because they were stopped.
    ended: std::sync::atomic::AtomicUsize,
}

impl ExitWait for FakeExit {
    fn wait(&self) -> bool {
        loop {
            if self.stopped.load(std::sync::atomic::Ordering::SeqCst) {
                self.stops
                    .ended
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return false;
            }
            if !self.running.lock().unwrap().contains(&self.pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn stop(&self) {
        self.stops
            .stopped
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.stopped
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Processes for FakeTable {
    fn requester(&self, client: u32, own: u32) -> Requester {
        walk(&*self.table.lock().unwrap(), client, Some(own))
    }

    fn parent_of(&self, pid: u32) -> Option<u32> {
        self.table
            .lock()
            .unwrap()
            .table
            .get(&pid)
            .map(|entry| entry.0)
    }

    fn is_running(&self, pid: u32) -> bool {
        self.running_asked
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.running.lock().unwrap().contains(&pid)
    }

    fn image_path(&self, pid: u32) -> Option<String> {
        use crate::other_programs::process::ProcessSource;

        self.table.lock().unwrap().image_path(pid)
    }

    fn started(&self, pid: u32) -> Option<u64> {
        use crate::other_programs::process::ProcessSource;

        self.table.lock().unwrap().started(pid)
    }

    fn exit_wait(&self, pid: u32) -> Option<Arc<dyn ExitWait>> {
        if !self.running.lock().unwrap().contains(&pid) {
            return None;
        }
        self.exit_waits
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(Arc::new(FakeExit {
            pid,
            running: self.running.clone(),
            stopped: std::sync::atomic::AtomicBool::new(false),
            stops: self.exit_stops.clone(),
        }))
    }
}

fn table() -> FakeTable {
    let mut table = FakeProcesses::default();
    table.add(80, 1, "claude.exe", 10);
    table.add(90, 80, "bash.exe", 20);
    table.add(100, 90, "ssh.exe", 30);
    table.set_command_line(100, "ssh -o BatchMode=yes shop true");
    table.add(300, 90, "ssh.exe", 30);
    table.set_command_line(300, "ssh nowhere.example.com");
    table.add(190, 90, "penssh-cli.exe", 30);
    table.add(200, 190, "ssh.exe", 40);
    table.set_command_line(200, "ssh -o StrictHostKeyChecking=yes web-01 uptime");
    table.add(210, 200, "penssh-cli.exe", 45);
    table.add(OWN, 1, "penssh.exe", 5);
    table.add(400, OWN, "ssh.exe", 50);
    // penssh-askpass: under the ssh claude.exe runs itself (100); under two ssh that
    // `penssh ssh` (190) started (230, 240) and under `penssh ssh`'s ssh 200; under a jump
    // host's `ssh -W` (250, a child of 230); under the ssh of a `penssh ssh` that PenSSH
    // itself runs (420).
    table.add(110, 100, "penssh-askpass.exe", 31);
    table.add(230, 190, "ssh.exe", 32);
    table.add(231, 230, "penssh-askpass.exe", 33);
    table.add(232, 230, "penssh-askpass.exe", 34);
    table.add(233, 230, "penssh-askpass.exe", 35);
    table.add(234, 230, "penssh-askpass.exe", 36);
    table.add(240, 190, "ssh.exe", 37);
    table.add(241, 240, "penssh-askpass.exe", 38);
    table.add(242, 240, "penssh-askpass.exe", 39);
    table.add(250, 230, "ssh.exe", 40);
    table.add(251, 250, "penssh-askpass.exe", 41);
    table.add(220, 200, "penssh-askpass.exe", 46);
    table.add(420, OWN, "penssh-cli.exe", 51);
    table.add(421, 420, "ssh.exe", 52);
    table.add(422, 421, "penssh-askpass.exe", 53);
    table.add(423, 420, "ssh.exe", 54);
    table.add(424, 423, "penssh-askpass.exe", 55);
    // Copies of PenSSH's programs under their names in a folder called `cli`, started by
    // claude.exe's shell (500, 501, 502); a copied ssh under the real `penssh` command (503,
    // 504); a copied askpass under the real ssh 230 (505).
    table.add(500, 90, "penssh-cli.exe", 60);
    table.set_path(500, r"C:\Temp\cli\penssh-cli.exe");
    table.add(501, 500, "ssh.exe", 61);
    table.set_path(501, r"C:\Temp\cli\ssh.exe");
    table.add(502, 501, "penssh-askpass.exe", 62);
    table.set_path(502, r"C:\Temp\cli\penssh-askpass.exe");
    table.add(503, 190, "ssh.exe", 63);
    table.set_path(503, r"C:\Temp\ssh.exe");
    table.add(504, 503, "penssh-askpass.exe", 64);
    table.add(505, 230, "penssh-askpass.exe", 65);
    table.set_path(505, r"C:\Temp\cli\penssh-askpass.exe");
    // A second program, codex.exe, with `penssh ssh` (191), its ssh (260) and askpass (261).
    table.add(81, 1, "codex.exe", 11);
    table.add(91, 81, "bash.exe", 21);
    table.add(191, 91, "penssh-cli.exe", 31);
    table.add(260, 191, "ssh.exe", 66);
    table.add(261, 260, "penssh-askpass.exe", 67);
    FakeTable {
        table: Mutex::new(table),
        running: Arc::new(Mutex::new(vec![
            100, 200, 230, 240, 250, 300, 400, 421, 423, 501, 503, 260,
        ])),
        exit_waits: std::sync::atomic::AtomicUsize::new(0),
        exit_stops: Arc::new(ExitStops::default()),
        running_asked: std::sync::atomic::AtomicUsize::new(0),
    }
}

fn profile(name: &str, key_file: &std::path::Path) -> Profile {
    Profile {
        id: format!("id-{name}"),
        name: name.to_owned(),
        host: format!("{name}.example.com"),
        port: 22,
        user: if name == "db" { "root" } else { "deploy" }.to_owned(),
        login: Login::Key,
        key_file: key_file.display().to_string(),
        proxy_jump: String::new(),
        remote_folder: String::new(),
    }
}

fn password_profile(name: &str) -> Profile {
    Profile {
        login: Login::Password,
        key_file: String::new(),
        ..profile(name, std::path::Path::new(""))
    }
}

struct Fixture {
    folder: PathBuf,
    engine: Engine,
    gate: Gate,
    agent: mpsc::UnboundedSender<AgentCommand>,
    toasts: RecordedToasts,
    processes: Arc<FakeTable>,
    plain: Vec<u8>,
    locked: Vec<u8>,
    secrets: Arc<MemorySecrets>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn blob(text: &str) -> Vec<u8> {
    let key = PrivateKey::from_openssh(text).unwrap();
    key.public_key().to_bytes().unwrap()
}

fn fixture(wait: Duration) -> Fixture {
    let folder =
        std::env::temp_dir().join(format!("penssh-test-gate-{}", crate::profiles::new_id(&[])));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("plain"), ED25519_PLAIN).unwrap();
    std::fs::write(folder.join("locked"), ED25519_ENCRYPTED).unwrap();
    let engine = Engine::start().unwrap();
    // The agent's core runs on the engine, as the real agent does.
    let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.clone()), false);
    let (sender, mut receiver) = mpsc::unbounded_channel::<AgentCommand>();
    let keys = AgentKeys::from_parts(core.ring(), sender.clone());
    engine.handle().spawn(async move {
        while let Some(command) = receiver.recv().await {
            let now = Instant::now();
            let mut next = core.handle(command, now);
            while let Some(job) = next {
                let result = job.run();
                next = core.finish(job, result, now);
            }
        }
    });
    let profiles = vec![
        profile("web-01", &folder.join("plain")),
        profile("shop", &folder.join("plain")),
        profile("db", &folder.join("locked")),
        password_profile("vault"),
    ];
    let secrets = Arc::new(MemorySecrets::default());
    let toasts = RecordedToasts::default();
    let processes = Arc::new(table());
    let gate = Gate::start(
        GateSetup {
            profiles: Arc::new(Mutex::new(profiles)),
            agent: AgentView::fixed(AgentSnapshot::starting("a", "b")),
            keys,
            home: Some(folder.clone()),
            known_hosts: Some(folder.join("known_hosts")),
            own_pid: OWN,
            times: AccessTimes {
                wait,
                deny_hold: Duration::from_millis(500),
                profile_wait: Duration::from_millis(300),
                ..AccessTimes::default()
            },
            processes: processes.clone(),
            signer: Arc::new(|_: &std::path::Path| Signer::Signed("Test signer".to_owned())),
            toasts: Arc::new(toasts.clone()),
            front: FrontRequests::new(Arc::new(|| {})),
            notify: Arc::new(|| {}),
            secrets: secrets.clone(),
            trusted: TrustedPrograms::new(
                vec![PathBuf::from(r"C:\Programs\penssh-cli.exe")],
                Some(PathBuf::from(r"C:\Programs\ssh.exe")),
            ),
        },
        engine.handle().clone(),
    );
    Fixture {
        folder,
        engine,
        gate,
        agent: sender,
        toasts,
        processes,
        plain: blob(ED25519_PLAIN),
        locked: blob(ED25519_ENCRYPTED),
        secrets,
    }
}

/// Runs a future on the engine; its result comes through the returned channel.
fn spawn<T: Send + 'static>(
    fixture: &Fixture,
    future: impl std::future::Future<Output = T> + Send + 'static,
) -> std::sync::mpsc::Receiver<T> {
    let (sender, receiver) = std::sync::mpsc::channel();
    fixture.engine.handle().spawn(async move {
        let _ = sender.send(future.await);
    });
    receiver
}

fn sign(fixture: &Fixture, client: u32, blob: &[u8]) -> std::sync::mpsc::Receiver<bool> {
    let gate = fixture.gate.clone();
    let blob = blob.to_vec();
    spawn(
        fixture,
        async move { gate.allow_signature(client, &blob).await },
    )
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn answer<T>(receiver: &std::sync::mpsc::Receiver<T>) -> T {
    receiver.recv_timeout(Duration::from_secs(10)).unwrap()
}

fn first_card(fixture: &Fixture) -> crate::other_programs::access::AccessCard {
    let deadline = Instant::now() + Duration::from_secs(10);
    while fixture.gate.view().cards.is_empty() {
        assert!(
            Instant::now() < deadline,
            "no card; log: {:?}",
            fixture.gate.log_lines()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    fixture.gate.view().cards[0].clone()
}

fn allow_once(fixture: &Fixture, card: u64) {
    fixture.gate.command(AccessCommand::Allow {
        card,
        scope: AllowScope::Once,
        passphrase: None,
        password: None,
        remember: false,
    });
}

fn names(card: &crate::other_programs::access::AccessCard) -> Vec<String> {
    card.profiles
        .iter()
        .map(|profile| profile.name.clone())
        .collect()
}

#[test]
fn the_key_list_has_every_profile_key_once_locked_or_not() {
    let fixture = fixture(Duration::from_secs(60));
    let gate = fixture.gate.clone();
    let listed = answer(&spawn(&fixture, async move { gate.identities().await }));
    let blobs: Vec<Vec<u8>> = listed.iter().map(|(blob, _)| blob.clone()).collect();
    assert_eq!(blobs, [fixture.plain.clone(), fixture.locked.clone()]);
    assert_eq!(listed[0].1, "plain");
}

#[test]
fn which_profile_a_request_is_for() {
    let fixture = fixture(Duration::from_secs(60));
    // The host of the ssh command line.
    let asked = sign(&fixture, 100, &fixture.plain);
    let card = first_card(&fixture);
    assert_eq!(names(&card), ["shop"]);
    assert_eq!(card.program.name, "claude.exe");
    assert_eq!(card.chain, "ssh.exe \u{2190} bash.exe \u{2190} claude.exe");
    assert_eq!(card.kind, CardKind::Access);
    assert!(!card.needs_passphrase);
    wait_until("the signer", || {
        fixture.gate.view().cards[0].program.signer
            == Some(Signer::Signed("Test signer".to_owned()))
    });
    allow_once(&fixture, card.id);
    assert!(answer(&asked));

    // No profile has that host: every profile with the key.
    let asked = sign(&fixture, 300, &fixture.plain);
    let card = first_card(&fixture);
    assert_eq!(names(&card), ["web-01", "shop"]);
    allow_once(&fixture, card.id);
    assert!(answer(&asked));

    // The profile `penssh ssh` named, with its command; the request waits for its message.
    let asked = sign(&fixture, 200, &fixture.plain);
    std::thread::sleep(Duration::from_millis(50));
    let gate = fixture.gate.clone();
    let watched = spawn(&fixture, async move {
        gate.watch_ssh(190, 200, "web-01", Some("uptime".to_owned()))
            .await
    });
    assert_eq!(answer(&watched), SshWatch::Waiting);
    let card = first_card(&fixture);
    assert_eq!(names(&card), ["web-01"]);
    assert_eq!(card.command.as_deref(), Some("uptime"));
    assert_eq!(
        card.chain,
        "ssh.exe \u{2190} penssh-cli.exe \u{2190} bash.exe \u{2190} claude.exe"
    );
    fixture.gate.command(AccessCommand::Deny { card: card.id });
    assert!(!answer(&asked));
    assert_eq!(
        fixture.gate.ssh_outcome(200),
        Some(SshOutcome::Denied {
            program: "claude.exe".to_owned(),
            profile: "web-01".to_owned()
        })
    );
    // Only the parent of an ssh can name its profile.
    let gate = fixture.gate.clone();
    let watched = spawn(&fixture, async move {
        gate.watch_ssh(80, 100, "web-01", None).await
    });
    assert_eq!(answer(&watched), SshWatch::NotYours);
}

#[test]
fn allow_deny_and_no_answer() {
    let fixture = fixture(Duration::from_secs(1));
    // Allow for 1 hour: signed now and for the next request without a card.
    let asked = sign(&fixture, 100, &fixture.plain);
    let card = first_card(&fixture);
    assert_eq!(
        fixture.toasts.0.lock().unwrap().first(),
        Some(&ToastAction::Show {
            text: "claude.exe wants to log in to shop (deploy) \u{2014} confirm in PenSSH"
                .to_owned(),
            sound: true
        })
    );
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::Hour,
        passphrase: None,
        password: None,
        remember: false,
    });
    assert!(answer(&asked));
    assert!(answer(&sign(&fixture, 100, &fixture.plain)));
    assert!(fixture.gate.view().cards.is_empty());
    assert!(
        fixture.gate.log_lines()[0]
            .result
            .starts_with("used, allowed until ")
    );
    assert_eq!(
        fixture.toasts.0.lock().unwrap().last(),
        Some(&ToastAction::Remove)
    );
    // Lock all ends the grant.
    fixture.gate.command(AccessCommand::EndGrants);
    assert!(fixture.gate.view().grants.is_empty());

    // Deny: refused, and refused again at once without a card.
    let asked = sign(&fixture, 300, &fixture.plain);
    let card = first_card(&fixture);
    fixture.gate.command(AccessCommand::Deny { card: card.id });
    assert!(!answer(&asked));
    assert!(!answer(&sign(&fixture, 300, &fixture.plain)));
    assert!(fixture.gate.view().cards.is_empty());
    assert_eq!(fixture.gate.log_lines()[0].result, "denied, asked 0 s ago");

    std::thread::sleep(Duration::from_millis(600));
    // No answer: the request fails after its wait and the card stays; a late Allow once
    // counts for the next try.
    let asked = sign(&fixture, 200, &fixture.plain);
    assert!(!answer(&asked));
    let card = first_card(&fixture);
    assert!(card.stopped_waiting);
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::Once,
        passphrase: None,
        password: None,
        remember: false,
    });
    wait_until("the late allow", || fixture.gate.view().cards.is_empty());
    assert!(answer(&sign(&fixture, 200, &fixture.plain)));
    assert_eq!(fixture.gate.log_lines()[0].result, "used, allowed once");
}

#[test]
fn a_locked_key_asks_in_the_card_and_an_allowed_program_gets_only_the_unlock() {
    let fixture = fixture(Duration::from_secs(60));
    let asked = sign(&fixture, 300, &fixture.locked);
    let card = first_card(&fixture);
    assert_eq!(names(&card), ["db"]);
    assert!(card.needs_passphrase);
    assert!(card.root);
    // A wrong passphrase keeps the card and marks it.
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::Hour,
        passphrase: Some(Secret::from("nope")),
        password: None,
        remember: false,
    });
    wait_until("the wrong passphrase", || {
        fixture
            .gate
            .view()
            .cards
            .first()
            .is_some_and(|card| card.wrong_passphrase && !card.checking)
    });
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::Hour,
        passphrase: Some(Secret::from("correct horse")),
        password: None,
        remember: false,
    });
    assert!(answer(&asked));

    // Allowed already, but the key is locked again: only the unlock prompt.
    fixture.agent.send(AgentCommand::LockAll).unwrap();
    wait_until("the lock", || {
        !fixture.gate.inner.setup.keys.has_fingerprint(
            &PrivateKey::from_openssh(ED25519_ENCRYPTED)
                .unwrap()
                .public_key()
                .fingerprint(HashAlg::Sha256)
                .to_string(),
        )
    });
    let asked = sign(&fixture, 300, &fixture.locked);
    let card = first_card(&fixture);
    assert_eq!(card.kind, CardKind::Unlock);
    fixture.gate.command(AccessCommand::Unlock {
        card: card.id,
        passphrase: Secret::from("correct horse"),
        remember: false,
    });
    assert!(answer(&asked));
    assert_eq!(fixture.gate.log_lines()[0].result, "unlocked");

    // Cancel in the unlock prompt: the key stays locked.
    fixture.agent.send(AgentCommand::LockAll).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let asked = sign(&fixture, 300, &fixture.locked);
    let card = first_card(&fixture);
    assert_eq!(card.kind, CardKind::Unlock);
    fixture
        .gate
        .command(AccessCommand::CancelUnlock { card: card.id });
    assert!(!answer(&asked));
}

#[test]
fn penssh_itself_is_never_asked() {
    let fixture = fixture(Duration::from_secs(60));
    assert!(answer(&sign(&fixture, 400, &fixture.plain)));
    // Its locked key is not unlocked behind the user's back, and nothing is asked.
    assert!(!answer(&sign(&fixture, 400, &fixture.locked)));
    assert!(fixture.gate.view().cards.is_empty());
    // A key no profile uses is never signed.
    let other = PublicKey::from_openssh(HOST_KEY)
        .unwrap()
        .to_bytes()
        .unwrap();
    assert!(!answer(&sign(&fixture, 100, &other)));
}

#[test]
fn more_than_sixteen_waiting_requests_are_refused() {
    let fixture = fixture(Duration::from_secs(60));
    let waiting: Vec<_> = (0..16)
        .map(|_| sign(&fixture, 100, &fixture.plain))
        .collect();
    wait_until("sixteen requests", || {
        fixture
            .gate
            .view()
            .cards
            .first()
            .is_some_and(|card| card.requests == 16)
    });
    assert!(!answer(&sign(&fixture, 300, &fixture.plain)));
    assert_eq!(
        fixture.gate.log_lines()[0].result,
        "too many requests waiting"
    );
    // A host key is not asked about either: busy, which `penssh ssh` tells apart from Cancel.
    let host_key = |host: &'static str| {
        let gate = fixture.gate.clone();
        let key = PublicKey::from_openssh(HOST_KEY).unwrap();
        answer(&spawn(&fixture, async move {
            gate.check_host_key(210, host, 22, &key).await
        }))
    };
    assert_eq!(host_key("web-01.example.com"), ProfileHostKey::Busy);
    assert!(fixture.gate.view().host_keys.is_empty());
    // A refused host is not checked at all.
    assert_eq!(host_key("*"), ProfileHostKey::NotChecked);
    let card = first_card(&fixture);
    fixture.gate.command(AccessCommand::Deny { card: card.id });
    for asked in waiting {
        assert!(!answer(&asked));
    }
}

#[test]
fn penssh_request_waits_for_the_answer_and_allow_once_covers_the_next_connection() {
    let fixture = fixture(Duration::from_secs(60));
    // The `penssh` command (190) asks for web-01.
    let gate = fixture.gate.clone();
    let started = answer(&spawn(&fixture, async move {
        gate.request_access(190, "id-web-01").await
    }));
    let Some(AccessStart::Waiting { ticket, report }) = started else {
        panic!("{started:?}");
    };
    assert_eq!(report.program, "claude.exe");
    let card = first_card(&fixture);
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::Once,
        passphrase: None,
        password: None,
        remember: false,
    });
    let gate = fixture.gate.clone();
    let result = answer(&spawn(&fixture, async move {
        gate.wait_ticket(ticket, Duration::from_secs(5)).await
    }));
    assert_eq!(result, AccessResult::Allowed);
    // The next connection of claude.exe to web-01 goes through without a card, once.
    let gate = fixture.gate.clone();
    let watched = spawn(&fixture, async move {
        gate.watch_ssh(190, 200, "web-01", None).await
    });
    assert!(answer(&sign(&fixture, 200, &fixture.plain)));
    assert_eq!(fixture.gate.log_lines()[0].result, "used, allowed once");
    fixture
        .processes
        .running
        .lock()
        .unwrap()
        .retain(|pid| *pid != 200);
    assert_eq!(answer(&watched), SshWatch::Ended);

    // Ready at once while a grant covers it.
    let asked = sign(&fixture, 100, &fixture.plain);
    let card = first_card(&fixture);
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::UntilClose,
        passphrase: None,
        password: None,
        remember: false,
    });
    assert!(answer(&asked));
    let gate = fixture.gate.clone();
    let started = answer(&spawn(&fixture, async move {
        gate.request_access(190, "id-shop").await
    }));
    assert!(
        matches!(
            started,
            Some(AccessStart::Done(ref report)) if report.result == AccessResult::Allowed
        ),
        "{started:?}"
    );
    // A profile that is gone is not answered.
    let gate = fixture.gate.clone();
    assert!(
        answer(&spawn(&fixture, async move {
            gate.request_access(190, "id-gone").await
        }))
        .is_none()
    );
}

fn ask_password(fixture: &Fixture, client: u32) -> std::sync::mpsc::Receiver<PasswordReply> {
    let gate = fixture.gate.clone();
    spawn(
        fixture,
        async move { gate.password(client, "id-vault").await },
    )
}

/// `penssh ssh` (the `penssh` command `client`) tells PenSSH it started `ssh_pid` for a
/// profile; returns once PenSSH noted it.
fn penssh_ssh(fixture: &Fixture, client: u32, ssh_pid: u32, host: &str, command: Option<&str>) {
    let gate = fixture.gate.clone();
    let host = host.to_owned();
    let command = command.map(str::to_owned);
    let _watch = spawn(fixture, async move {
        gate.watch_ssh(client, ssh_pid, &host, command).await
    });
    wait_until("the ssh note", || {
        fixture.gate.state().ssh_note(ssh_pid).is_some()
    });
}

fn vault_target() -> String {
    crate::ssh::plan::profile_password_target("id-vault")
}

fn saved(fixture: &Fixture) -> Option<String> {
    fixture
        .secrets
        .read(&vault_target())
        .unwrap()
        .map(|secret| secret.expose().to_owned())
}

fn save(fixture: &Fixture, password: &str) {
    fixture
        .secrets
        .write(&vault_target(), &Secret::from(password))
        .unwrap();
}

fn password_of(reply: PasswordReply) -> String {
    match reply {
        PasswordReply::Password(password) => password.expose().to_owned(),
        other => panic!("no password: {other:?}"),
    }
}

fn refusal_of(reply: PasswordReply) -> PasswordRefusal {
    match reply {
        PasswordReply::Refused { reason, profile } => {
            assert_eq!(profile, "vault");
            reason
        }
        other => panic!("a password was given: {other:?}"),
    }
}

fn no_card(fixture: &Fixture) {
    std::thread::sleep(Duration::from_millis(50));
    assert!(fixture.gate.view().cards.is_empty());
}

#[test]
fn a_saved_password_goes_to_an_allowed_program_and_a_refused_one_is_asked_again() {
    let fixture = fixture(Duration::from_secs(60));
    save(&fixture, "saved-password");
    penssh_ssh(&fixture, 190, 230, "vault", Some("uptime"));
    // Not allowed yet, a password saved: 1.8 without a Password field, with the command.
    let asked = ask_password(&fixture, 231);
    let card = first_card(&fixture);
    assert_eq!(card.kind, CardKind::Access);
    assert!(!card.needs_password);
    assert!(!card.password_rejected);
    assert_eq!(names(&card), ["vault"]);
    assert_eq!(card.command.as_deref(), Some("uptime"));
    assert_eq!(card.program.name, "claude.exe");
    allow_once(&fixture, card.id);
    assert_eq!(password_of(answer(&asked)), "saved-password");

    // ssh asks again: the server refused it. The password prompt opens with the red line.
    let asked = ask_password(&fixture, 232);
    let card = first_card(&fixture);
    assert_eq!(card.kind, CardKind::Password);
    assert!(card.password_rejected);
    assert_eq!(card.title(), "Password for vault");
    // Allow does nothing on a password prompt, nor does an empty password.
    allow_once(&fixture, card.id);
    fixture.gate.command(AccessCommand::LogIn {
        card: card.id,
        password: Secret::from(""),
        remember: false,
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fixture.gate.view().cards.len(), 1);
    fixture.gate.command(AccessCommand::LogIn {
        card: card.id,
        password: Secret::from("typed-password"),
        remember: true,
    });
    assert_eq!(password_of(answer(&asked)), "typed-password");
    // Remember replaced the saved password.
    assert_eq!(saved(&fixture).as_deref(), Some("typed-password"));

    // Cancel ends this ssh's asking: its next request fails at once, without a prompt.
    let asked = ask_password(&fixture, 233);
    let card = first_card(&fixture);
    assert_eq!(card.kind, CardKind::Password);
    fixture
        .gate
        .command(AccessCommand::CancelPassword { card: card.id });
    assert_eq!(refusal_of(answer(&asked)), PasswordRefusal::NoPassword);
    assert_eq!(
        refusal_of(answer(&ask_password(&fixture, 234))),
        PasswordRefusal::NoPassword
    );
    no_card(&fixture);
    let results: Vec<String> = fixture
        .gate
        .log_lines()
        .iter()
        .map(|line| line.result.clone())
        .collect();
    assert!(
        results.contains(&"password typed".to_owned()),
        "{results:?}"
    );
    assert!(results.contains(&"cancelled".to_owned()), "{results:?}");
    // The password never reaches the log.
    assert!(
        !format!("{:?}", fixture.gate.log_lines()).contains("password-"),
        "{:?}",
        fixture.gate.log_lines()
    );
}

#[test]
fn a_program_types_the_password_in_the_card_and_remember_saves_it_at_once() {
    let fixture = fixture(Duration::from_secs(60));
    penssh_ssh(&fixture, 190, 240, "vault", None);
    // Not allowed, nothing saved: 1.8c, the card has a Password field.
    let asked = ask_password(&fixture, 241);
    let card = first_card(&fixture);
    assert_eq!(card.kind, CardKind::Access);
    assert!(card.needs_password);
    // Allow without a password does nothing.
    allow_once(&fixture, card.id);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fixture.gate.view().cards.len(), 1);
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::UntilClose,
        passphrase: None,
        password: Some(Secret::from("typed-password")),
        remember: true,
    });
    assert_eq!(password_of(answer(&asked)), "typed-password");
    assert_eq!(saved(&fixture).as_deref(), Some("typed-password"));

    // Allowed and saved now: the next ssh gets it without a card.
    penssh_ssh(&fixture, 190, 230, "vault", None);
    assert_eq!(
        password_of(answer(&ask_password(&fixture, 231))),
        "typed-password"
    );
    no_card(&fixture);
}

#[test]
fn a_password_saved_in_one_card_takes_the_password_field_off_the_others() {
    let fixture = fixture(Duration::from_secs(60));
    penssh_ssh(&fixture, 190, 230, "vault", None);
    penssh_ssh(&fixture, 191, 260, "vault", None);
    // claude.exe and codex.exe both wait in 1.8c for vault.
    let claude = ask_password(&fixture, 231);
    let codex = ask_password(&fixture, 261);
    wait_until("two cards", || fixture.gate.view().cards.len() == 2);
    let cards = fixture.gate.view().cards.clone();
    assert!(cards.iter().all(|card| card.needs_password));
    let first = cards
        .iter()
        .find(|card| card.program.name == "claude.exe")
        .unwrap()
        .id;
    let second = cards
        .iter()
        .find(|card| card.program.name == "codex.exe")
        .unwrap()
        .id;

    fixture.gate.command(AccessCommand::Allow {
        card: first,
        scope: AllowScope::Once,
        passphrase: None,
        password: Some(Secret::from("typed-password")),
        remember: true,
    });
    assert_eq!(password_of(answer(&claude)), "typed-password");
    // Saved: codex.exe's card shows only its buttons, and its Allow sends the saved one.
    let view = fixture.gate.view();
    let other = view.cards.iter().find(|card| card.id == second).unwrap();
    assert!(!other.needs_password);
    allow_once(&fixture, second);
    assert_eq!(password_of(answer(&codex)), "typed-password");
}

#[test]
fn a_denied_password_request_fails_again_at_once_for_the_same_ssh_only() {
    let fixture = fixture(Duration::from_secs(60));
    penssh_ssh(&fixture, 190, 240, "vault", None);
    let asked = ask_password(&fixture, 241);
    let card = first_card(&fixture);
    fixture.gate.command(AccessCommand::Deny { card: card.id });
    assert_eq!(refusal_of(answer(&asked)), PasswordRefusal::Denied);
    assert_eq!(
        refusal_of(answer(&ask_password(&fixture, 242))),
        PasswordRefusal::Denied
    );
    no_card(&fixture);

    // Its id taken by a new ssh of `penssh ssh`: the new ssh is asked about again, and
    // without the "server did not accept" line.
    std::thread::sleep(Duration::from_millis(600));
    fixture
        .gate
        .state()
        .note_ssh(240, Some(37), "id-vault", None, Instant::now());
    let asked = ask_password(&fixture, 241);
    let card = first_card(&fixture);
    assert_eq!(card.kind, CardKind::Access);
    assert!(!card.password_rejected);
    fixture.gate.command(AccessCommand::Deny { card: card.id });
    assert_eq!(refusal_of(answer(&asked)), PasswordRefusal::Denied);
}

#[test]
fn only_askpass_under_the_ssh_of_penssh_ssh_for_that_profile_gets_a_password() {
    let fixture = fixture(Duration::from_secs(60));
    save(&fixture, "saved-password");
    penssh_ssh(&fixture, 190, 230, "vault", None);
    penssh_ssh(&fixture, 190, 240, "web-01", None);
    // A jump host's `ssh -W` under the ssh of `penssh ssh`, an ssh the program runs itself,
    // an ssh noted for another profile, and a program that asks the pipe itself.
    for client in [251, 110, 241, 90] {
        assert_eq!(
            refusal_of(answer(&ask_password(&fixture, client))),
            PasswordRefusal::Denied,
            "{client}"
        );
    }
    no_card(&fixture);
    let refused = fixture
        .gate
        .log_lines()
        .iter()
        .filter(|line| line.result == "refused, not asked by penssh ssh")
        .count();
    assert_eq!(refused, 4);
    // An ssh `penssh ssh` never told about waits a moment for the note, then gets nothing.
    let started = Instant::now();
    assert_eq!(
        refusal_of(answer(&ask_password(&fixture, 220))),
        PasswordRefusal::Denied
    );
    assert!(started.elapsed() >= Duration::from_millis(250));
}

#[test]
fn copies_of_penssh_programs_get_no_note_and_no_password() {
    let fixture = fixture(Duration::from_secs(60));
    save(&fixture, "saved-password");
    let watch = |client: u32, ssh_pid: u32| {
        let gate = fixture.gate.clone();
        answer(&spawn(&fixture, async move {
            gate.watch_ssh(client, ssh_pid, "vault", None).await
        }))
    };
    // A copied `penssh` command, and the real one telling about a copied ssh: no note.
    assert_eq!(watch(500, 501), SshWatch::NotYours);
    assert_eq!(watch(190, 503), SshWatch::NotYours);
    assert!(fixture.gate.state().ssh_note(501).is_none());
    assert!(fixture.gate.state().ssh_note(503).is_none());
    // Even with notes, copies get no password: a whole copied chain, a copied ssh under the
    // real command, and a copied askpass under the real ssh of `penssh ssh`.
    fixture
        .gate
        .state()
        .note_ssh(501, Some(61), "id-vault", None, Instant::now());
    fixture
        .gate
        .state()
        .note_ssh(503, Some(63), "id-vault", None, Instant::now());
    penssh_ssh(&fixture, 190, 230, "vault", None);
    for client in [502, 504, 505] {
        assert_eq!(
            refusal_of(answer(&ask_password(&fixture, client))),
            PasswordRefusal::Denied,
            "{client}"
        );
    }
    no_card(&fixture);

    // A note for an earlier process with the ssh's id (another start time) does not count.
    fixture
        .gate
        .state()
        .note_ssh(240, Some(999), "id-vault", None, Instant::now());
    assert_eq!(
        refusal_of(answer(&ask_password(&fixture, 241))),
        PasswordRefusal::Denied
    );
    no_card(&fixture);
}

#[test]
fn a_program_path_is_compared_as_the_same_file() {
    let folder = std::env::temp_dir().join(format!(
        "penssh-test-same-program-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(folder.join("cli")).unwrap();
    let file = folder.join("cli").join("penssh-askpass.exe");
    std::fs::write(&file, b"").unwrap();
    let text = file.display().to_string();
    let trusted = Some(file.as_path());
    assert!(is_same_program(Some(&text), trusted));
    assert!(is_same_program(Some(&text.to_uppercase()), trusted));
    assert!(is_same_program(Some(&format!(r"\\?\{text}")), trusted));
    assert!(is_same_program(Some(&text.replace('\\', "/")), trusted));
    let dotted = folder
        .join("cli")
        .join("..")
        .join("cli")
        .join("penssh-askpass.exe");
    assert!(is_same_program(
        Some(&dotted.display().to_string()),
        trusted
    ));
    // Another file with the same name, an unknown path or an unknown program: not the same.
    let other = folder.join("penssh-askpass.exe");
    std::fs::write(&other, b"").unwrap();
    assert!(!is_same_program(
        Some(&other.display().to_string()),
        trusted
    ));
    assert!(!is_same_program(None, trusted));
    assert!(!is_same_program(Some(&text), None));
    // Paths that do not exist are compared as text.
    assert!(is_same_program(
        Some(r"C:\Programs\SSH.exe"),
        Some(std::path::Path::new(r"c:/programs/ssh.exe"))
    ));
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn no_answer_to_the_password_prompt_is_no_password() {
    let fixture = fixture(Duration::from_millis(300));
    save(&fixture, "saved-password");
    penssh_ssh(&fixture, 190, 230, "vault", None);
    // Allowed until PenSSH closes, then the server refuses the password: 1.8f opens and
    // nobody answers it.
    let asked = ask_password(&fixture, 231);
    let card = first_card(&fixture);
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::UntilClose,
        passphrase: None,
        password: None,
        remember: false,
    });
    assert_eq!(password_of(answer(&asked)), "saved-password");
    let asked = ask_password(&fixture, 232);
    assert_eq!(first_card(&fixture).kind, CardKind::Password);
    assert_eq!(refusal_of(answer(&asked)), PasswordRefusal::NoPassword);
}

#[test]
fn penssh_itself_gets_only_a_saved_password_and_is_never_asked() {
    let fixture = fixture(Duration::from_secs(60));
    penssh_ssh(&fixture, 420, 421, "vault", None);
    penssh_ssh(&fixture, 420, 423, "vault", None);
    assert_eq!(
        refusal_of(answer(&ask_password(&fixture, 422))),
        PasswordRefusal::NoPassword
    );
    no_card(&fixture);
    save(&fixture, "saved-password");
    // Another ssh of PenSSH's own gets the saved password.
    assert_eq!(
        password_of(answer(&ask_password(&fixture, 424))),
        "saved-password"
    );
    no_card(&fixture);
    // A key profile is not a password profile.
    let gate = fixture.gate.clone();
    let reply = answer(&spawn(&fixture, async move {
        gate.password(424, "id-web-01").await
    }));
    assert!(
        matches!(
            reply,
            PasswordReply::Refused { reason: PasswordRefusal::NoProfile, ref profile }
                if profile == "id-web-01"
        ),
        "{reply:?}"
    );
}

#[test]
fn penssh_request_keeps_a_typed_password_for_the_next_connection() {
    let fixture = fixture(Duration::from_secs(60));
    let gate = fixture.gate.clone();
    let started = answer(&spawn(&fixture, async move {
        gate.request_access(190, "id-vault").await
    }));
    let Some(AccessStart::Waiting { ticket, .. }) = started else {
        panic!("{started:?}");
    };
    let card = first_card(&fixture);
    assert!(card.needs_password);
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::Once,
        passphrase: None,
        password: Some(Secret::from("typed-password")),
        remember: false,
    });
    let gate = fixture.gate.clone();
    let result = answer(&spawn(&fixture, async move {
        gate.wait_ticket(ticket, Duration::from_secs(5)).await
    }));
    assert_eq!(result, AccessResult::Allowed);
    assert_eq!(saved(&fixture), None);
    // The next connection of claude.exe gets it, once, without a card.
    penssh_ssh(&fixture, 190, 200, "vault", None);
    assert_eq!(
        password_of(answer(&ask_password(&fixture, 220))),
        "typed-password"
    );
    no_card(&fixture);
}

#[test]
fn host_status_tells_what_a_program_needs_without_asking() {
    let fixture = fixture(Duration::from_secs(60));
    let status = |profile: &'static str| {
        let gate = fixture.gate.clone();
        answer(&spawn(&fixture, async move {
            gate.host_status(190, profile).await
        }))
        .unwrap()
    };
    let vault = status("id-vault");
    assert_eq!(vault.program, "claude.exe");
    assert_eq!(vault.needs, [HostNeed::Approval, HostNeed::Password]);
    assert_eq!(vault.key, None);
    let web = status("id-web-01");
    assert_eq!(web.needs, [HostNeed::Approval]);
    assert_eq!(web.key.as_deref(), Some("plain"));
    let db = status("id-db");
    assert_eq!(db.needs, [HostNeed::Approval, HostNeed::Unlock]);
    assert_eq!(db.key.as_deref(), Some("locked"));
    no_card(&fixture);

    // Allowed until PenSSH closes and the password saved: ready.
    save(&fixture, "saved-password");
    penssh_ssh(&fixture, 190, 230, "vault", None);
    let asked = ask_password(&fixture, 231);
    let card = first_card(&fixture);
    fixture.gate.command(AccessCommand::Allow {
        card: card.id,
        scope: AllowScope::UntilClose,
        passphrase: None,
        password: None,
        remember: false,
    });
    assert_eq!(password_of(answer(&asked)), "saved-password");
    assert!(status("id-vault").needs.is_empty());
    let gate = fixture.gate.clone();
    assert!(
        answer(&spawn(&fixture, async move {
            gate.host_status(190, "id-gone").await
        }))
        .is_none()
    );
}

#[test]
fn penssh_ssh_with_an_old_ssh_has_the_host_key_checked_by_penssh() {
    let fixture = fixture(Duration::from_millis(400));
    let host_key = PrivateKey::from_openssh(ED25519_PLAIN).unwrap();
    let port = answer(&spawn(
        &fixture,
        crate::ssh::server_key::tests::serve(host_key.clone()),
    ));
    let local = |id: &str, port: u16, jump: &str| Profile {
        id: id.to_owned(),
        host: "127.0.0.1".to_owned(),
        port,
        proxy_jump: jump.to_owned(),
        ..profile(id, &fixture.folder.join("plain"))
    };
    // A port nobody listens on.
    let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    drop(closed);
    fixture.gate.inner.setup.profiles.lock().unwrap().extend([
        local("id-local", port, ""),
        local("id-jumped", port, "web-01"),
        local("id-closed", closed_port, ""),
    ]);
    let check = |id: &'static str| {
        let gate = fixture.gate.clone();
        spawn(&fixture, async move {
            gate.check_profile_host_key(190, id).await
        })
    };

    // Unknown: the dialog of 1.11 for the host and port; Trust gives the line ssh reads.
    let asked = check("id-local");
    wait_until("a host key dialog", || {
        !fixture.gate.view().host_keys.is_empty()
    });
    let dialog = fixture.gate.view().host_keys[0].clone();
    assert_eq!((dialog.host.as_str(), dialog.port), ("127.0.0.1", port));
    assert_eq!(
        dialog.fingerprint,
        crate::ssh::host_keys::fingerprint(host_key.public_key())
    );
    fixture.gate.command(AccessCommand::TrustHostKey {
        card: dialog.id,
        save: true,
    });
    let line = known_hosts_line("127.0.0.1", port, host_key.public_key());
    assert_eq!(
        answer(&asked),
        ProfileHostKey::Decided(HostKeyDecision::Trusted(line.clone()))
    );
    assert!(
        line.starts_with(&format!("[127.0.0.1]:{port} ssh-ed25519 ")),
        "{line}"
    );
    // Saved: known now, no dialog.
    assert_eq!(answer(&check("id-local")), ProfileHostKey::Known);
    assert!(fixture.gate.view().host_keys.is_empty());

    // Not checked: behind a jump host, a host that cannot be reached, a profile that is gone.
    assert_eq!(answer(&check("id-jumped")), ProfileHostKey::NotChecked);
    assert_eq!(answer(&check("id-closed")), ProfileHostKey::NotChecked);
    assert_eq!(answer(&check("id-gone")), ProfileHostKey::NotChecked);
    assert!(fixture.gate.view().host_keys.is_empty());
}

#[test]
fn hosts_from_ssh_lose_their_port_and_patterns_are_refused() {
    // ssh's %H: `[host]:port` for ports other than 22.
    assert_eq!(
        known_hosts_host("[web-01.example.com]:2222", 2222).as_deref(),
        Some("web-01.example.com")
    );
    assert_eq!(
        known_hosts_host("[127.0.0.1]:2222", 2222).as_deref(),
        Some("127.0.0.1")
    );
    assert_eq!(
        known_hosts_host("[fe80::1%eth0]:2222", 2222).as_deref(),
        Some("fe80::1%eth0")
    );
    assert_eq!(
        known_hosts_host("web-01.example.com", 22).as_deref(),
        Some("web-01.example.com")
    );
    assert_eq!(
        known_hosts_host("web_01-alias", 2222).as_deref(),
        Some("web_01-alias")
    );
    for bad in [
        "",
        "*",
        "*.example.com",
        "web-0?",
        "!web-01",
        "a,b",
        "@revoked",
        "web 01",
        "web-01\nevil ssh-ed25519 AAAA",
        "|1|salt|hash",
        "-oProxyCommand",
        "[web-01]:22",
        "[web-01]",
        "[[web-01]:2222]:2222",
    ] {
        assert_eq!(known_hosts_host(bad, 2222), None, "{bad:?}");
    }

    // Such a host opens no dialog and is not trusted.
    let fixture = fixture(Duration::from_millis(400));
    let key = PublicKey::from_openssh(HOST_KEY).unwrap();
    let gate = fixture.gate.clone();
    let asked = spawn(
        &fixture,
        async move { gate.host_key(210, "*", 22, &key).await },
    );
    assert_eq!(answer(&asked), Some(HostKeyDecision::NotTrusted));
    assert!(fixture.gate.view().host_keys.is_empty());
    let saved = std::fs::read_to_string(fixture.folder.join("known_hosts")).unwrap_or_default();
    assert!(saved.is_empty(), "{saved}");
}

#[test]
fn host_keys_known_trusted_replaced_and_cancelled() {
    let fixture = fixture(Duration::from_millis(400));
    let key = PublicKey::from_openssh(HOST_KEY).unwrap();
    let ask = |key: PublicKey| {
        let gate = fixture.gate.clone();
        spawn(&fixture, async move {
            gate.host_key(210, "[web-01.example.com]:2222", 2222, &key)
                .await
        })
    };
    // Unknown: the dialog; Trust with the box ticked prints the line and saves it.
    let asked = ask(key.clone());
    wait_until("a host key dialog", || {
        !fixture.gate.view().host_keys.is_empty()
    });
    let dialog = fixture.gate.view().host_keys[0].clone();
    assert!(!dialog.changed);
    assert_eq!(
        (dialog.host.as_str(), dialog.port),
        ("web-01.example.com", 2222)
    );
    assert_eq!(dialog.saved_fingerprint, None);
    assert_eq!(dialog.program, "claude.exe");
    assert_eq!(
        dialog.chain,
        "ssh.exe \u{2190} penssh-cli.exe \u{2190} bash.exe \u{2190} claude.exe"
    );
    fixture.gate.command(AccessCommand::TrustHostKey {
        card: dialog.id,
        save: true,
    });
    let line = known_hosts_line("web-01.example.com", 2222, &key);
    assert_eq!(answer(&asked), Some(HostKeyDecision::Trusted(line.clone())));
    assert!(
        line.starts_with("[web-01.example.com]:2222 ssh-ed25519 AAAA"),
        "{line}"
    );
    // Now known: nothing to ask.
    assert_eq!(answer(&ask(key.clone())), None);

    // Changed: Cancel prints nothing.
    // Keys from ssh carry no comment.
    let other = PublicKey::new(
        PrivateKey::from_openssh(ED25519_PLAIN)
            .unwrap()
            .public_key()
            .key_data()
            .clone(),
        "",
    );
    let asked = ask(other.clone());
    wait_until("a changed host key", || {
        !fixture.gate.view().host_keys.is_empty()
    });
    let dialog = fixture.gate.view().host_keys[0].clone();
    assert!(dialog.changed);
    assert_eq!(
        dialog.saved_fingerprint,
        Some(crate::ssh::host_keys::fingerprint(&key))
    );
    assert_ne!(dialog.saved_fingerprint, Some(dialog.fingerprint.clone()));
    fixture
        .gate
        .command(AccessCommand::CancelHostKey { card: dialog.id });
    assert_eq!(answer(&asked), Some(HostKeyDecision::NotTrusted));
    assert_eq!(fixture.gate.log_lines()[0].result, "cancelled");

    // No answer: ssh stops; a late Replace saves the key so the next try passes.
    let asked = ask(other.clone());
    assert_eq!(answer(&asked), Some(HostKeyDecision::NotTrusted));
    let dialog = fixture.gate.view().host_keys[0].clone();
    assert!(dialog.stopped_waiting);
    fixture.gate.command(AccessCommand::TrustHostKey {
        card: dialog.id,
        save: false,
    });
    wait_until("the replace", || fixture.gate.view().host_keys.is_empty());
    assert_eq!(fixture.gate.log_lines()[0].result, "replaced");
    let saved = std::fs::read_to_string(fixture.folder.join("known_hosts")).unwrap();
    assert_eq!(
        crate::ssh::host_keys::check(
            &fixture.folder.join("known_hosts"),
            "web-01.example.com",
            2222,
            &other
        ),
        Ok(crate::ssh::host_keys::HostKeyStatus::Known),
        "{saved}"
    );
    assert_eq!(answer(&ask(other)), None);
}

/// Sends one agent message and reads the answer.
async fn agent_round(stream: &mut tokio::io::DuplexStream, message: &[u8]) -> Vec<u8> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let length = u32::try_from(message.len()).unwrap().to_be_bytes();
    stream.write_all(&length).await.unwrap();
    stream.write_all(message).await.unwrap();
    let mut length = [0_u8; 4];
    stream.read_exact(&mut length).await.unwrap();
    let mut answer = vec![0_u8; usize::try_from(u32::from_be_bytes(length)).unwrap()];
    stream.read_exact(&mut answer).await.unwrap();
    answer
}

/// An `SSH_AGENTC_SIGN_REQUEST` for a key blob.
fn sign_request(blob: &[u8]) -> Vec<u8> {
    let mut message = vec![13_u8];
    for part in [blob, b"data to sign".as_slice()] {
        message.extend_from_slice(&u32::try_from(part.len()).unwrap().to_be_bytes());
        message.extend_from_slice(part);
    }
    message.extend_from_slice(&0_u32.to_be_bytes());
    message
}

#[test]
fn the_pipe_for_programs_lists_every_key_and_signs_only_when_allowed() {
    let fixture = fixture(Duration::from_secs(60));
    let slot: crate::agent::ProgramsSlot =
        Arc::new(std::sync::RwLock::new(Some(fixture.gate.clone())));
    let ring = fixture.gate.inner.setup.keys.ring();
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    fixture
        .engine
        .handle()
        .spawn(crate::agent::server::serve_programs(
            server, 100, ring, slot,
        ));
    let plain = fixture.plain.clone();
    let rounds = spawn(&fixture, async move {
        let listed = agent_round(&mut client, &[11]).await;
        let denied = agent_round(&mut client, &sign_request(&plain)).await;
        let allowed = agent_round(&mut client, &sign_request(&plain)).await;
        let other = agent_round(&mut client, &[17]).await;
        (listed, denied, allowed, other)
    });
    // The first sign request waits for its card: Deny.
    let card = first_card(&fixture);
    fixture.gate.command(AccessCommand::Deny { card: card.id });
    // The second is refused at once (denied a moment ago); wait out the hold, then a new
    // request opens a card that is allowed. Requests on one connection run one by one, so
    // the second waits behind the first.
    let (listed, denied, allowed_or_refused, other) = answer(&rounds);
    assert_eq!(listed[0], 12);
    assert_eq!(&listed[1..5], &2_u32.to_be_bytes());
    assert_eq!(denied, [5]);
    assert_eq!(allowed_or_refused, [5]);
    assert_eq!(other, [5]);

    std::thread::sleep(Duration::from_millis(600));
    let ring = fixture.gate.inner.setup.keys.ring();
    let slot: crate::agent::ProgramsSlot =
        Arc::new(std::sync::RwLock::new(Some(fixture.gate.clone())));
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    fixture
        .engine
        .handle()
        .spawn(crate::agent::server::serve_programs(
            server, 100, ring, slot,
        ));
    let plain = fixture.plain.clone();
    let signed = spawn(&fixture, async move {
        agent_round(&mut client, &sign_request(&plain)).await
    });
    let card = first_card(&fixture);
    allow_once(&fixture, card.id);
    assert_eq!(answer(&signed)[0], 14);

    // Without a gate nothing is listed or signed.
    let empty: crate::agent::ProgramsSlot = Arc::new(std::sync::RwLock::new(None));
    let ring = fixture.gate.inner.setup.keys.ring();
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    fixture
        .engine
        .handle()
        .spawn(crate::agent::server::serve_programs(
            server, 100, ring, empty,
        ));
    let plain = fixture.plain.clone();
    let rounds = spawn(&fixture, async move {
        (
            agent_round(&mut client, &[11]).await,
            agent_round(&mut client, &sign_request(&plain)).await,
        )
    });
    let (listed, refused) = answer(&rounds);
    assert_eq!(listed, [12, 0, 0, 0, 0]);
    assert_eq!(refused, [5]);
}

/// A gate with the fake process table and the profile web-01, on the runtime it is made in.
fn bare_gate(processes: Arc<FakeTable>) -> Gate {
    let folder = std::env::temp_dir();
    Gate::start(
        GateSetup {
            profiles: Arc::new(Mutex::new(vec![password_profile("web-01")])),
            agent: AgentView::fixed(AgentSnapshot::starting("a", "b")),
            keys: AgentKeys::fixed(Vec::new()),
            home: Some(folder.clone()),
            known_hosts: Some(folder.join("penssh-test-no-known-hosts")),
            own_pid: OWN,
            times: AccessTimes::default(),
            processes,
            signer: Arc::new(|_: &std::path::Path| Signer::Signed("Test signer".to_owned())),
            toasts: Arc::new(RecordedToasts::default()),
            front: FrontRequests::new(Arc::new(|| {})),
            notify: Arc::new(|| {}),
            secrets: Arc::new(MemorySecrets::default()),
            trusted: TrustedPrograms::new(
                vec![PathBuf::from(r"C:\Programs\penssh-cli.exe")],
                Some(PathBuf::from(r"C:\Programs\ssh.exe")),
            ),
        },
        tokio::runtime::Handle::current(),
    )
}

/// A runtime on this thread, so a test decides when the other tasks run.
fn one_thread_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Lets the other tasks of a one-thread runtime run what is ready, without letting time pass:
/// a task woken by a change finishes here, a task that sleeps until its next look does not.
async fn run_ready_tasks() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

#[test]
fn a_waiting_ticket_wakes_as_soon_as_it_is_answered() {
    one_thread_runtime().block_on(async {
        let gate = bare_gate(Arc::new(table()));
        let ticket = gate.state().new_ticket(Instant::now());
        let waiting = gate.clone();
        let waiter =
            tokio::spawn(async move { waiting.wait_ticket(ticket, Duration::from_secs(60)).await });
        // The waiter has looked once and waits now.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiter.is_finished());
        gate.state().finish_ticket(ticket, AccessResult::Allowed);
        run_ready_tasks().await;
        assert!(
            waiter.is_finished(),
            "woken by the answer, not by a later look"
        );
        assert_eq!(waiter.await.unwrap(), AccessResult::Allowed);
    });
}

#[test]
fn a_request_waiting_for_its_ssh_note_wakes_as_soon_as_it_comes() {
    one_thread_runtime().block_on(async {
        let gate = bare_gate(Arc::new(table()));
        let deadline = Instant::now() + Duration::from_secs(60);
        let waiting = gate.clone();
        let waiter =
            tokio::spawn(async move { waiting.wait_for_note(200, Some(40), deadline).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiter.is_finished());
        gate.state().note_ssh(
            200,
            Some(40),
            "id-web-01",
            Some("uptime".to_owned()),
            Instant::now(),
        );
        run_ready_tasks().await;
        assert!(
            waiter.is_finished(),
            "woken by the note, not by a later look"
        );
        assert_eq!(
            waiter.await.unwrap(),
            Some(("id-web-01".to_owned(), Some("uptime".to_owned())))
        );
        // A note for another process of the same id (another start time) is not it.
        let waiting = gate.clone();
        let other = Instant::now() + Duration::from_millis(300);
        assert_eq!(waiting.wait_for_note(200, Some(41), other).await, None);
    });
}

#[test]
fn watching_an_ssh_waits_on_the_process_instead_of_asking_whether_it_runs() {
    let fixture = fixture(Duration::from_secs(60));
    // It ends: the one wait on its process says so.
    let gate = fixture.gate.clone();
    let watched = spawn(&fixture, async move {
        gate.watch_ssh(190, 200, "web-01", None).await
    });
    wait_until("the wait on ssh 200", || {
        fixture
            .processes
            .exit_waits
            .load(std::sync::atomic::Ordering::SeqCst)
            == 1
    });
    fixture
        .processes
        .running
        .lock()
        .unwrap()
        .retain(|pid| *pid != 200);
    assert_eq!(answer(&watched), SshWatch::Ended);
    assert_eq!(
        fixture
            .processes
            .running_asked
            .load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the process was never polled"
    );

    // A prompt opens while it runs: the watch says so at once and stops its wait.
    let gate = fixture.gate.clone();
    let watched = spawn(&fixture, async move {
        gate.watch_ssh(190, 230, "web-01", None).await
    });
    wait_until("the wait on ssh 230", || {
        fixture
            .processes
            .exit_waits
            .load(std::sync::atomic::Ordering::SeqCst)
            == 2
    });
    let stops = &fixture.processes.exit_stops;
    let stopped_before = stops.stopped.load(std::sync::atomic::Ordering::SeqCst);
    let ended_before = stops.ended.load(std::sync::atomic::Ordering::SeqCst);
    fixture.gate.state().mark_prompt_opened(Some(230));
    assert_eq!(answer(&watched), SshWatch::Waiting);
    assert_eq!(
        fixture
            .processes
            .running_asked
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    // The wait on ssh 230, which still runs, was stopped, and its blocking thread returned.
    assert!(stops.stopped.load(std::sync::atomic::Ordering::SeqCst) > stopped_before);
    wait_until("the stopped wait returns", || {
        stops.ended.load(std::sync::atomic::Ordering::SeqCst) > ended_before
    });
}

#[test]
fn the_view_and_log_are_built_again_only_after_a_change() {
    let fixture = fixture(Duration::from_secs(60));
    let view = fixture.gate.view();
    let log = fixture.gate.log_lines();
    assert!(Arc::ptr_eq(&view, &fixture.gate.view()));
    assert!(Arc::ptr_eq(&log, &fixture.gate.log_lines()));
    // Only looking changes nothing.
    let _ = fixture.gate.state().ssh_note(200);
    assert!(Arc::ptr_eq(&view, &fixture.gate.view()));
    fixture
        .gate
        .state()
        .log("claude.exe", "web-01", "key plain", "test");
    let changed = fixture.gate.log_lines();
    assert!(!Arc::ptr_eq(&log, &changed));
    assert_eq!(changed[0].result, "test");
    assert!(!Arc::ptr_eq(&view, &fixture.gate.view()));
}

/// Stands in for the toast thread: it holds the callbacks until its sink is dropped.
struct ToastThread(std::sync::mpsc::Sender<ToastAction>);

impl ToastSink for ToastThread {
    fn act(&self, action: ToastAction) {
        let _ = self.0.send(action);
    }
}

fn with_toasts_on(engine: &Engine, agent: &KeyAgent, test_id: &str) -> OtherPrograms {
    let setup = OtherProgramsSetup {
        control_pipe: format!(r"\\.\pipe\penssh-test-control-{test_id}"),
        agent_pipe: format!(r"\\.\pipe\penssh-test-agent-{test_id}"),
        config_file: None,
        public_dir: None,
        home: None,
        system_ssh: None,
        own_pid: std::process::id(),
        known_hosts_command: None,
        copy_folder: None,
        toast_icon: None,
        access_times: AccessTimes::default(),
        secrets: Arc::new(MemorySecrets::default()),
    };
    let notify = Arc::new(|| {});
    OtherPrograms::start_with(engine, agent.link(), setup, notify, |callbacks| {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _held = callbacks;
            while receiver.recv().is_ok() {}
        });
        Arc::new(ToastThread(sender))
    })
}

fn keep_a_password(gate: &Gate, asking: &Requester) {
    let mut state = gate.state();
    let opened = state.open_card(
        CardRequest {
            requester: asking,
            profiles: vec![ProfileRef {
                id: "id-vault".to_owned(),
                name: "vault".to_owned(),
                user: "root".to_owned(),
                address: "root@vault.example.com".to_owned(),
            }],
            key: None,
            command: None,
            kind: CardKind::Access,
            needs_passphrase: false,
            needs_password: true,
            password_rejected: false,
            from_request: true,
            signer: None,
        },
        Instant::now(),
    );
    state.keep_password_for_card(opened.card, Secret::from("typed"), Instant::now());
}

#[test]
fn no_secret_outlives_the_app_when_toasts_are_on() {
    let test_id = crate::profiles::new_id(&[]);
    let engine = Engine::start().unwrap();
    let agent = KeyAgent::start_with_pipe(
        &engine,
        LockAfter::Hour1,
        &format!(r"\\.\pipe\penssh-test-keys-{test_id}"),
        None,
        Arc::new(|| {}),
    );
    let mut programs = with_toasts_on(&engine, &agent, &test_id);
    let AccessLink::Live(gate) = &programs.access else {
        panic!("a live gate");
    };
    let gate = gate.clone();
    let keys = agent.keys();
    let key = PrivateKey::from_openssh(ED25519_PLAIN).unwrap();
    keys.add_unlocked(PathBuf::from(r"C:\no such folder\key"), Arc::new(key));
    wait_until("the key", || !keys.unlocked().is_empty());
    let asking = table().requester(100, OWN);
    keep_a_password(&gate, &asking);
    let has_password = || {
        gate.state()
            .has_kept_password(&asking.program.grant_key(), "id-vault", Instant::now())
    };
    assert!(has_password());

    drop(engine);
    agent.wipe_keys();
    programs.send_access(AccessCommand::EndGrants);
    assert!(keys.unlocked().is_empty());
    assert!(!has_password());

    let weak = gate.downgrade();
    drop((gate, programs, agent, keys));
    assert!(weak.upgrade().is_none(), "something still holds the gate");
}
