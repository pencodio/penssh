//! Unit tests of this module.

use super::AgentCore;
use crate::agent::keys::tests::{ED25519_ENCRYPTED, ED25519_PLAIN, RSA_PEM_ENCRYPTED};
use crate::agent::keys::{LOOSE_ACL_WARNING, NO_PASSPHRASE_WARNING};
use crate::agent::list::LockAfter;
use crate::agent::{
    AgentCommand, AgentStatus, KeyState, TerminalOutcome, TerminalRequest, UnlockedKey,
};
use crate::secrets::Secret;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        let path = std::env::temp_dir().join(format!(
            "penssh-test-agent-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("plain"), ED25519_PLAIN).unwrap();
        std::fs::write(path.join("locked"), ED25519_ENCRYPTED).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs a command and its decryption, as the engine loop does.
fn run(core: &mut AgentCore, command: AgentCommand, now: Instant) {
    let mut next = core.handle(command, now);
    while let Some(job) = next {
        let result = job.run();
        next = core.finish(job, result, now);
    }
}

#[test]
fn unlocks_locks_and_removes() {
    let folder = Folder::new();
    let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
    let now = Instant::now();

    // A key without a passphrase unlocks at once and is added once.
    run(
        &mut core,
        AgentCommand::AddAndUnlock(folder.0.join("plain")),
        now,
    );
    run(
        &mut core,
        AgentCommand::AddAndUnlock(folder.0.join("plain")),
        now,
    );
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert_eq!(snapshot.keys.len(), 1);
    assert_eq!(snapshot.keys[0].path, "~/plain");
    assert_eq!(snapshot.keys[0].type_label.as_deref(), Some("ED25519"));
    assert!(
        snapshot.keys[0]
            .warnings
            .contains(&NO_PASSPHRASE_WARNING.to_owned())
    );
    assert!(
        !snapshot.keys[0]
            .warnings
            .contains(&LOOSE_ACL_WARNING.to_owned())
    );
    assert_eq!(snapshot.unlocked_count(), 1);
    assert_eq!(core.ring().read().unwrap().len(), 1);

    // A key with a passphrase opens the dialog; a wrong one marks it.
    run(
        &mut core,
        AgentCommand::AddAndUnlock(folder.0.join("locked")),
        now,
    );
    let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    assert_eq!(prompt.name, "locked");
    assert!(!prompt.wrong);
    run(
        &mut core,
        AgentCommand::SubmitPassphrase {
            key: prompt.key.clone(),
            passphrase: Secret::from("nope"),
            remember: false,
        },
        now,
    );
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .unwrap()
            .wrong
    );
    run(
        &mut core,
        AgentCommand::SubmitPassphrase {
            key: prompt.key.clone(),
            passphrase: Secret::from("correct horse"),
            remember: false,
        },
        now,
    );
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert!(snapshot.prompt.is_none());
    assert_eq!(snapshot.unlocked_count(), 2);
    assert_eq!(core.ring().read().unwrap().len(), 2);

    // Lock, Lock all and Remove.
    run(&mut core, AgentCommand::Lock(prompt.key.clone()), now);
    assert_eq!(core.ring().read().unwrap().len(), 1);
    run(&mut core, AgentCommand::LockAll, now);
    assert!(core.ring().read().unwrap().is_empty());
    run(&mut core, AgentCommand::Remove(prompt.key), now);
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    let paths: Vec<&str> = snapshot.keys.iter().map(|key| key.path.as_str()).collect();
    assert_eq!(paths, ["~/plain"]);

    // The agent writes no key list.
    let files: Vec<String> = std::fs::read_dir(&folder.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!files.contains(&"keys.toml".to_owned()), "{files:?}");
    assert_eq!(files.len(), 2, "{files:?}");
}

#[test]
fn one_unlock_serves_every_file_with_the_same_key() {
    let folder = Folder::new();
    // Two profiles with the same key: one names the file, the other a copy of it.
    std::fs::write(folder.0.join("locked-copy"), ED25519_ENCRYPTED).unwrap();
    let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
    let now = Instant::now();

    run(
        &mut core,
        AgentCommand::AddAndUnlock(folder.0.join("locked")),
        now,
    );
    let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    run(
        &mut core,
        AgentCommand::SubmitPassphrase {
            key: prompt.key,
            passphrase: Secret::from("correct horse"),
            remember: false,
        },
        now,
    );
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert_eq!(snapshot.unlocked_count(), 1);
    let fingerprint = snapshot.keys[0].sha256.clone().unwrap();
    assert!(fingerprint.starts_with("SHA256:"));
    assert!(snapshot.is_unlocked(Some(&fingerprint), &folder.0.join("other")));
    assert!(!snapshot.is_unlocked(Some("SHA256:other"), &folder.0.join("locked")));

    // The second profile's file is the same key: no decryption, no dialog, no second key.
    let later = now + Duration::from_secs(60);
    for path in [
        folder.0.join("locked-copy"),
        folder.0.join("LOCKED"),
        folder.0.join("locked"),
    ] {
        assert!(
            core.handle(AgentCommand::AddAndUnlock(path), later)
                .is_none()
        );
    }
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert!(snapshot.prompt.is_none());
    assert_eq!(snapshot.keys.len(), 1);
    assert_eq!(snapshot.keys[0].path, "~/locked");
    // It keeps the lock time of its first unlock.
    assert_eq!(
        snapshot.keys[0].state,
        KeyState::Unlocked {
            locks_at: Some(now + Duration::from_secs(3600))
        }
    );
    assert_eq!(core.ring().read().unwrap().len(), 1);
}

#[test]
fn a_key_unlocked_by_an_sftp_window_is_found_by_its_fingerprint() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("plain-copy"), ED25519_PLAIN).unwrap();
    let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
    let now = Instant::now();
    let key = crate::agent::keys::unlock(ED25519_PLAIN, false, None).unwrap();
    let key = std::sync::Arc::new(key);

    run(
        &mut core,
        AgentCommand::AddUnlocked {
            path: folder.0.join("plain"),
            key: UnlockedKey(key.clone()),
        },
        now,
    );
    // The same key from another file, as another window unlocked it.
    run(
        &mut core,
        AgentCommand::AddUnlocked {
            path: folder.0.join("plain-copy"),
            key: UnlockedKey(key),
        },
        now + Duration::from_secs(30),
    );
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert_eq!(snapshot.keys.len(), 1);
    assert_eq!(snapshot.keys[0].path, "~/plain");
    assert_eq!(
        snapshot.keys[0].state,
        KeyState::Unlocked {
            locks_at: Some(now + Duration::from_secs(3600))
        }
    );
    // A profile naming the copy then needs no unlock.
    assert!(
        core.handle(AgentCommand::AddAndUnlock(folder.0.join("plain-copy")), now)
            .is_none()
    );
    assert_eq!(core.ring().read().unwrap().len(), 1);
}

#[test]
fn keys_lock_when_their_time_is_up() {
    let folder = Folder::new();
    let mut core = AgentCore::new(LockAfter::Minutes15, Some(folder.0.clone()), false);
    let start = Instant::now();
    // Nothing unlocked: the lock timer has nothing to wake for.
    assert_eq!(core.next_lock(), None);
    run(
        &mut core,
        AgentCommand::AddAndUnlock(folder.0.join("plain")),
        start,
    );
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert_eq!(snapshot.lock_after, LockAfter::Minutes15);
    assert_eq!(
        snapshot.keys[0].state,
        KeyState::Unlocked {
            locks_at: Some(start + Duration::from_secs(900))
        }
    );
    assert_eq!(snapshot.keys[0].minutes_left(start), Some(15));
    // The lock timer sleeps until that moment.
    assert_eq!(core.next_lock(), Some(start + Duration::from_secs(900)));
    assert!(!core.tick(start + Duration::from_secs(899)));
    assert!(core.tick(start + Duration::from_secs(900)));
    assert_eq!(
        core.snapshot("pipe", &AgentStatus::Running)
            .unlocked_count(),
        0
    );

    // Until PenSSH closes keeps it unlocked.
    run(
        &mut core,
        AgentCommand::SetLockAfter(LockAfter::Never),
        start,
    );
    run(&mut core, AgentCommand::Unlock("~/plain".to_owned()), start);
    assert!(!core.tick(start + Duration::from_secs(100_000)));
    assert_eq!(
        core.next_lock(),
        None,
        "a key that never locks needs no timer"
    );
    assert_eq!(
        core.snapshot("pipe", &AgentStatus::Running)
            .unlocked_count(),
        1
    );
}

#[test]
fn a_pem_key_without_a_pub_file_shows_unlocked_after_its_unlock() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("pem"), RSA_PEM_ENCRYPTED).unwrap();
    std::fs::write(folder.0.join("pem-copy"), RSA_PEM_ENCRYPTED).unwrap();
    let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
    let now = Instant::now();
    let file = folder.0.join("pem");

    run(&mut core, AgentCommand::AddAndUnlock(file.clone()), now);
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    // The fingerprint is unknown before the unlock.
    assert_eq!(snapshot.keys[0].sha256, None);
    assert!(!snapshot.is_unlocked(None, &file));
    let prompt = snapshot.prompt.unwrap();
    run(
        &mut core,
        AgentCommand::SubmitPassphrase {
            key: prompt.key,
            passphrase: Secret::from("correct horse"),
            remember: false,
        },
        now,
    );
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    // The dialog finds it by its file (its key info has no fingerprint).
    assert!(snapshot.is_unlocked(None, &file));
    let fingerprint = snapshot.keys[0].sha256.clone().unwrap();
    assert!(snapshot.is_unlocked(Some(&fingerprint), &file));

    // A copy of the same file needs its passphrase once to show its key; after that it is
    // the same unlocked key, not a second one.
    run(
        &mut core,
        AgentCommand::AddAndUnlock(folder.0.join("pem-copy")),
        now,
    );
    let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    run(
        &mut core,
        AgentCommand::SubmitPassphrase {
            key: prompt.key,
            passphrase: Secret::from("correct horse"),
            remember: false,
        },
        now,
    );
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert_eq!(snapshot.unlocked_count(), 1);
    assert!(snapshot.is_unlocked(None, &folder.0.join("pem-copy")));
    assert_eq!(core.ring().read().unwrap().len(), 1);
    // Locked, it keeps its fingerprint, and both files lock together.
    run(&mut core, AgentCommand::Lock("~/pem-copy".to_owned()), now);
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert_eq!(snapshot.unlocked_count(), 0);
    assert_eq!(
        snapshot.keys[0].sha256.as_deref(),
        Some(fingerprint.as_str())
    );
}

/// An agent core that writes public key files into the test folder.
fn terminal_core(folder: &Folder) -> AgentCore {
    AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false)
        .with_public_dir(Some(folder.0.join("public")))
}

/// A terminal request for a key file of the test folder.
fn request(folder: &Folder, id: u64, file: &str, profile: &str) -> AgentCommand {
    AgentCommand::UnlockForTerminal(TerminalRequest {
        id,
        key_file: folder.0.join(file),
        profile: profile.to_owned(),
    })
}

/// Takes the outcomes the UI would see.
fn outcomes(core: &AgentCore) -> Vec<(u64, TerminalOutcome)> {
    std::mem::take(&mut *core.outcomes().lock().unwrap())
}

/// The public file of a Ready outcome, checked to hold one public key line.
fn ready_file(outcome: &TerminalOutcome) -> PathBuf {
    let TerminalOutcome::Ready {
        identity_file: public_file,
    } = outcome
    else {
        panic!("not ready: {outcome:?}");
    };
    let text = std::fs::read_to_string(public_file).unwrap();
    assert!(text.starts_with("ssh-ed25519 AAAA"), "{text}");
    assert!(!text.contains("PRIVATE"), "{text}");
    public_file.clone()
}

#[test]
fn a_key_without_a_passphrase_is_ready_at_once() {
    let folder = Folder::new();
    let mut core = terminal_core(&folder);
    run(
        &mut core,
        request(&folder, 1, "plain", "web-01"),
        Instant::now(),
    );
    let done = outcomes(&core);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].0, 1);
    let file = ready_file(&done[0].1);
    assert!(file.starts_with(folder.0.join("public")));
    assert!(file.to_string_lossy().ends_with(".pub"));
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .is_none()
    );
    assert_eq!(core.ring().read().unwrap().len(), 1);

    // Unlocked now: the next terminal opens at once, without a decryption.
    assert!(
        core.handle(request(&folder, 2, "plain", "web-01"), Instant::now())
            .is_none()
    );
    let done = outcomes(&core);
    assert_eq!(ready_file(&done[0].1), file);
}

#[test]
fn a_locked_key_asks_once_for_every_profile_that_uses_it() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("locked-copy"), ED25519_ENCRYPTED).unwrap();
    let mut core = terminal_core(&folder);
    let now = Instant::now();
    run(&mut core, request(&folder, 1, "locked", "web-01"), now);
    // A second profile with the same key (another copy of the file) waits for the same
    // dialog.
    run(
        &mut core,
        request(&folder, 2, "locked-copy", "shop-staging"),
        now,
    );
    assert!(outcomes(&core).is_empty());
    let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    assert_eq!(prompt.profile.as_deref(), Some("web-01"));
    assert_eq!(prompt.name, "locked");

    // A wrong passphrase keeps the dialog open, marked, and starts nothing.
    run(
        &mut core,
        AgentCommand::SubmitPassphrase {
            key: prompt.key.clone(),
            passphrase: Secret::from("nope"),
            remember: false,
        },
        now,
    );
    let again = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    assert!(again.wrong);
    assert_eq!(again.profile.as_deref(), Some("web-01"));
    assert!(outcomes(&core).is_empty());

    run(
        &mut core,
        AgentCommand::SubmitPassphrase {
            key: prompt.key,
            passphrase: Secret::from("correct horse"),
            remember: false,
        },
        now,
    );
    let done = outcomes(&core);
    let ids: Vec<u64> = done.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [1, 2]);
    assert_eq!(ready_file(&done[0].1), ready_file(&done[1].1));
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert!(snapshot.prompt.is_none());
    assert_eq!(snapshot.unlocked_count(), 1);
}

#[test]
fn cancel_opens_no_terminal_and_asks_for_the_next_key() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("other-locked"), RSA_PEM_ENCRYPTED).unwrap();
    let mut core = terminal_core(&folder);
    let now = Instant::now();
    run(&mut core, request(&folder, 1, "locked", "web-01"), now);
    run(
        &mut core,
        request(&folder, 2, "other-locked", "storage"),
        now,
    );
    let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    assert_eq!(prompt.profile.as_deref(), Some("web-01"));

    run(&mut core, AgentCommand::CancelPrompt, now);
    assert_eq!(outcomes(&core), [(1, TerminalOutcome::Cancelled)]);
    // The other key's dialog follows.
    let next = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    assert_eq!(next.name, "other-locked");
    assert_eq!(next.profile.as_deref(), Some("storage"));
    run(&mut core, AgentCommand::CancelPrompt, now);
    assert_eq!(outcomes(&core), [(2, TerminalOutcome::Cancelled)]);
    assert_eq!(core.ring().read().unwrap().len(), 0);
}

#[test]
fn a_missing_key_file_fails_the_terminal() {
    let folder = Folder::new();
    let mut core = terminal_core(&folder);
    run(
        &mut core,
        request(&folder, 7, "gone", "web-01"),
        Instant::now(),
    );
    assert_eq!(
        outcomes(&core),
        [(7, TerminalOutcome::Failed("File not found".to_owned()))]
    );
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .is_none()
    );

    // A file that is not a key fails the same way.
    std::fs::write(folder.0.join("notes.txt"), "hello").unwrap();
    run(
        &mut core,
        request(&folder, 8, "notes.txt", "web-01"),
        Instant::now(),
    );
    let done = outcomes(&core);
    assert!(
        matches!(&done[0], (8, TerminalOutcome::Failed(reason)) if reason == "Not a private key file"),
        "{done:?}"
    );
}

#[test]
fn a_key_unlocked_by_an_sftp_window_starts_a_waiting_terminal() {
    let folder = Folder::new();
    let mut core = terminal_core(&folder);
    let now = Instant::now();
    run(&mut core, request(&folder, 3, "locked", "web-01"), now);
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .is_some()
    );
    let key = crate::agent::keys::unlock(
        ED25519_ENCRYPTED,
        true,
        Some(&Secret::from("correct horse")),
    )
    .unwrap();
    run(
        &mut core,
        AgentCommand::AddUnlocked {
            path: folder.0.join("locked"),
            key: UnlockedKey(std::sync::Arc::new(key)),
        },
        now,
    );
    let done = outcomes(&core);
    assert_eq!(done.len(), 1);
    ready_file(&done[0].1);
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .is_none()
    );
}

#[test]
fn removing_a_waiting_key_cancels_its_terminals_and_asks_for_the_next() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("other-locked"), RSA_PEM_ENCRYPTED).unwrap();
    let mut core = terminal_core(&folder);
    let now = Instant::now();
    run(&mut core, request(&folder, 1, "locked", "web-01"), now);
    run(
        &mut core,
        request(&folder, 2, "other-locked", "storage"),
        now,
    );
    let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    run(&mut core, AgentCommand::Remove(prompt.key), now);
    assert_eq!(outcomes(&core), [(1, TerminalOutcome::Cancelled)]);
    let next = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    assert_eq!(next.profile.as_deref(), Some("storage"));
}

#[test]
fn without_a_public_key_folder_the_terminal_uses_the_private_file() {
    let folder = Folder::new();
    let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
    run(
        &mut core,
        request(&folder, 4, "plain", "web-01"),
        Instant::now(),
    );
    assert_eq!(
        outcomes(&core),
        [(
            4,
            TerminalOutcome::Ready {
                identity_file: folder.0.join("plain")
            }
        )]
    );
    let message = core
        .snapshot("pipe", &AgentStatus::Running)
        .message
        .unwrap();
    assert!(message.contains("private key file instead"), "{message}");
}

#[test]
fn two_copies_of_a_pem_key_without_a_pub_file_ask_once() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("pem-a"), RSA_PEM_ENCRYPTED).unwrap();
    std::fs::write(folder.0.join("pem-b"), RSA_PEM_ENCRYPTED).unwrap();
    let mut core = terminal_core(&folder);
    let now = Instant::now();
    run(&mut core, request(&folder, 1, "pem-a", "web-01"), now);
    run(&mut core, request(&folder, 2, "pem-b", "shop-staging"), now);
    let prompt = core.snapshot("pipe", &AgentStatus::Running).prompt.unwrap();
    assert_eq!(prompt.name, "pem-a");
    run(
        &mut core,
        AgentCommand::SubmitPassphrase {
            key: prompt.key,
            passphrase: Secret::from("correct horse"),
            remember: false,
        },
        now,
    );
    let done = outcomes(&core);
    let ids: Vec<u64> = done.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [1, 2], "{done:?}");
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .is_none()
    );
}

#[test]
fn a_key_about_to_lock_stays_unlocked_for_its_terminal() {
    let folder = Folder::new();
    let mut core = terminal_core(&folder);
    let start = Instant::now();
    let hour = Duration::from_secs(3600);
    run(&mut core, request(&folder, 1, "plain", "web-01"), start);
    outcomes(&core);

    // With plenty of time left the lock time does not change.
    run(
        &mut core,
        request(&folder, 2, "plain", "web-01"),
        start + hour / 2,
    );
    outcomes(&core);
    assert!(core.tick(start + hour));
    assert_eq!(core.ring().read().unwrap().len(), 0);

    run(
        &mut core,
        request(&folder, 3, "plain", "web-01"),
        start + hour,
    );
    outcomes(&core);
    // Thirty seconds before it locks a terminal uses it: a whole hour starts again.
    let late = start + hour + hour - Duration::from_secs(30);
    run(&mut core, request(&folder, 4, "plain", "web-01"), late);
    assert!(matches!(
        outcomes(&core).as_slice(),
        [(4, TerminalOutcome::Ready { .. })]
    ));
    assert!(!core.tick(start + hour * 2 + Duration::from_secs(60)));
    assert_eq!(core.ring().read().unwrap().len(), 1);
    assert!(core.tick(late + hour));
}

#[test]
fn a_missing_file_cannot_be_unlocked() {
    let folder = Folder::new();
    let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
    run(
        &mut core,
        AgentCommand::AddAndUnlock(folder.0.join("gone")),
        Instant::now(),
    );
    let snapshot = core.snapshot("pipe", &AgentStatus::Running);
    assert_eq!(snapshot.keys[0].warnings, ["File not found"]);
    assert!(!snapshot.keys[0].can_unlock);
    assert_eq!(snapshot.unlocked_count(), 0);
}

/// Sends an unlock for another program and returns its answer.
fn unlock_for_program(
    core: &mut AgentCore,
    file: PathBuf,
    passphrase: Option<&str>,
) -> crate::agent::ProgramUnlock {
    let (reply, mut answer) = crate::agent::ProgramReply::new();
    run(
        core,
        AgentCommand::UnlockForProgram {
            key_file: file,
            passphrase: passphrase.map(Secret::from),
            remember: false,
            reply,
        },
        Instant::now(),
    );
    answer.try_recv().unwrap()
}

#[test]
fn another_programs_unlock_never_opens_the_dialog() {
    use crate::agent::ProgramUnlock;

    let folder = Folder::new();
    let mut core = AgentCore::new(LockAfter::Hour1, Some(folder.0.clone()), false);
    // A key without a passphrase opens at once; asked again, it is unlocked already.
    assert_eq!(
        unlock_for_program(&mut core, folder.0.join("plain"), None),
        ProgramUnlock::Unlocked
    );
    assert_eq!(
        unlock_for_program(&mut core, folder.0.join("plain"), None),
        ProgramUnlock::Unlocked
    );
    // A locked key without a saved passphrase needs one; the agent's own dialog stays shut.
    let locked = folder.0.join("locked");
    assert_eq!(
        unlock_for_program(&mut core, locked.clone(), None),
        ProgramUnlock::NeedsPassphrase
    );
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .is_none()
    );
    assert_eq!(
        unlock_for_program(&mut core, locked.clone(), Some("nope")),
        ProgramUnlock::WrongPassphrase
    );
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .is_none()
    );
    assert_eq!(
        unlock_for_program(&mut core, locked, Some("correct horse")),
        ProgramUnlock::Unlocked
    );
    assert_eq!(core.ring().read().unwrap().len(), 2);
    // A missing file says why.
    assert!(matches!(
        unlock_for_program(&mut core, folder.0.join("gone"), None),
        ProgramUnlock::Unreadable(_)
    ));
    assert!(
        core.snapshot("pipe", &AgentStatus::Running)
            .prompt
            .is_none()
    );
}
