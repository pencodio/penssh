//! Unit tests of this module.

use super::{
    AccessResult, AccessState, AccessTimes, AllowScope, CardKind, CardRequest, GrantCheck,
    HostKeyDecision, KeyRef, PasswordAsk, ProfileRef, SshOutcome, ToastAction,
};
use crate::other_programs::process::{ChainLink, Program, Requester};
use crate::secrets::Secret;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn requester(path: &str, ssh_pid: Option<u32>) -> Requester {
    let name = path.rsplit('\\').next().unwrap().to_owned();
    Requester {
        client: 100,
        links: vec![
            ChainLink {
                pid: 100,
                name: "ssh.exe".to_owned(),
            },
            ChainLink {
                pid: 80,
                name: name.clone(),
            },
        ],
        ended: false,
        own: false,
        program: Program {
            name,
            path: Some(path.to_owned()),
            pid: Some(80),
            started: None,
            command_line: Some("claude --resume".to_owned()),
        },
        ssh_pid,
        ssh_command_line: None,
        started_by_penssh: false,
    }
}

fn profile(name: &str, user: &str) -> ProfileRef {
    ProfileRef {
        id: format!("id-{name}"),
        name: name.to_owned(),
        user: user.to_owned(),
        address: format!("{user}@{name}.example.com"),
    }
}

fn key(fingerprint: &str) -> KeyRef {
    KeyRef {
        name: "servers_ed25519".to_owned(),
        file: PathBuf::from(r"C:\keys\servers_ed25519"),
        fingerprint: fingerprint.to_owned(),
        type_label: Some("ED25519".to_owned()),
    }
}

fn card_request(
    requester: &Requester,
    profiles: Vec<ProfileRef>,
    kind: CardKind,
    needs_passphrase: bool,
) -> CardRequest<'_> {
    CardRequest {
        requester,
        kind,
        profiles,
        key: Some(key("SHA256:a")),
        command: None,
        needs_passphrase,
        needs_password: false,
        password_rejected: false,
        from_request: false,
        signer: None,
    }
}

const CLAUDE: &str = r"C:\Tools\claude.exe";

fn claude_key() -> String {
    CLAUDE.to_lowercase()
}

#[test]
fn a_grant_for_one_profile_never_covers_another() {
    for scope in [AllowScope::Hour, AllowScope::UntilClose] {
        let mut state = AccessState::new(AccessTimes::default());
        let now = Instant::now();
        let asking = requester(CLAUDE, None);
        let web = vec![profile("web-01", "deploy")];
        let opened = state.open_card(
            card_request(&asking, web.clone(), CardKind::Access, false),
            now,
        );
        state.allow(opened.card, scope, now);
        assert!(matches!(
            state.check_grants(&claude_key(), &web, now),
            GrantCheck::Allowed(_)
        ));
        // The same program, another profile; another program, the same profile.
        assert_eq!(
            state.check_grants(&claude_key(), &[profile("shop", "deploy")], now),
            GrantCheck::NotAllowed
        );
        assert_eq!(
            state.check_grants(r"c:\tools\other.exe", &web, now),
            GrantCheck::NotAllowed
        );
        // Both profiles must be covered when the key could be for either.
        assert_eq!(
            state.check_grants(
                &claude_key(),
                &[profile("web-01", "deploy"), profile("shop", "deploy")],
                now
            ),
            GrantCheck::NotAllowed
        );
    }
}

#[test]
fn allow_once_remembers_nothing_an_hour_ends_and_lock_all_ends_every_grant() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, None);
    let web = vec![profile("web-01", "deploy")];
    let mut opened = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    state.allow(opened.card, AllowScope::Once, now);
    assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Allowed);
    assert_eq!(state.log_lines()[0].result, "allowed once");
    assert_eq!(
        state.check_grants(&claude_key(), &web, now),
        GrantCheck::NotAllowed
    );

    let opened = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    state.allow(opened.card, AllowScope::Hour, now);
    assert_eq!(state.log_lines()[0].result, "allowed for 1 hour");
    let grant = state.check_grants(&claude_key(), &web, now + Duration::from_secs(3599));
    let GrantCheck::Allowed(text) = grant else {
        panic!("{grant:?}");
    };
    assert!(text.starts_with("used, allowed until "), "{text}");
    assert!(state.view().grants[0].until.is_some());
    assert_eq!(
        state.check_grants(&claude_key(), &web, now + Duration::from_secs(3601)),
        GrantCheck::NotAllowed
    );

    // Until PenSSH closes lasts until Lock all.
    let opened = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    state.allow(opened.card, AllowScope::UntilClose, now);
    assert_eq!(state.log_lines()[0].result, "allowed until PenSSH closes");
    assert_eq!(
        state.check_grants(&claude_key(), &web, now + Duration::from_secs(86_400)),
        GrantCheck::Allowed("used, allowed until PenSSH closes".to_owned())
    );
    assert_eq!(state.view().grants.len(), 1);
    assert_eq!(state.view().grants[0].until, None);
    assert_eq!(state.view().programs_allowed(), 1);
    state.end_grants();
    assert_eq!(
        state.check_grants(&claude_key(), &web, now),
        GrantCheck::NotAllowed
    );
    assert!(state.view().grants.is_empty());
}

#[test]
fn a_typed_password_is_kept_for_its_requests_only_and_lock_all_wipes_it() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, Some(100));
    let db = vec![profile("db", "root")];
    let password_card = |needs_password: bool| CardRequest {
        key: None,
        needs_password,
        ..card_request(&asking, db.clone(), CardKind::Access, false)
    };

    // One request waits: the password is kept for it alone.
    let mut opened = state.open_card(password_card(true), now);
    let view = state.view();
    assert!(view.cards[0].needs_password);
    assert_eq!(
        state.card_password(opened.card),
        Some((CardKind::Access, true, "id-db".to_owned()))
    );
    state.keep_password_for_card(opened.card, Secret::from("typed"), now);
    state.allow(opened.card, AllowScope::Once, now);
    assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Allowed);
    assert_eq!(state.log_lines()[0].result, "allowed once");
    assert!(state.has_kept_password(&claude_key(), "id-db", now));
    let taken = state.take_password(&claude_key(), "id-db", now).unwrap();
    assert_eq!(taken.expose(), "typed");
    assert!(state.take_password(&claude_key(), "id-db", now).is_none());

    // An Allow once of `penssh request` is not used up by looking at it.
    let mut opened = state.open_card(
        CardRequest {
            from_request: true,
            ..password_card(true)
        },
        now,
    );
    state.keep_password_for_card(opened.card, Secret::from("typed"), now);
    state.allow(opened.card, AllowScope::Once, now);
    assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Allowed);
    for _ in 0..2 {
        assert!(matches!(
            state.peek_grants(&claude_key(), &db, now),
            GrantCheck::Allowed(_)
        ));
    }
    // It covers the next connection, for ten minutes at most.
    assert!(state.has_kept_password(&claude_key(), "id-db", now));
    assert!(!state.has_kept_password(
        &claude_key(),
        "id-db",
        now + AccessTimes::default().once + Duration::from_secs(1)
    ));

    // Lock all wipes kept passwords with the grants.
    let opened = state.open_card(
        CardRequest {
            from_request: true,
            ..password_card(true)
        },
        now,
    );
    state.keep_password_for_card(opened.card, Secret::from("typed"), now);
    state.allow(opened.card, AllowScope::UntilClose, now);
    state.end_grants();
    assert!(!state.has_kept_password(&claude_key(), "id-db", now));

    // The password prompt: Cancel is no password, and so is no answer.
    let mut opened = state.open_card(
        CardRequest {
            kind: CardKind::Password,
            password_rejected: true,
            ..password_card(false)
        },
        now,
    );
    assert_eq!(state.view().cards[0].title(), "Password for db");
    assert!(state.view().cards[0].password_rejected);
    state.cancel_password(opened.card);
    assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::NoPassword);
    assert_eq!(state.log_lines()[0].result, "cancelled");
    let opened = state.open_card(
        CardRequest {
            kind: CardKind::Password,
            ..password_card(false)
        },
        now,
    );
    assert_eq!(
        state.stop_waiting(opened.card, opened.waiter),
        AccessResult::NoPassword
    );
    // A key card is not a password card.
    let opened = state.open_card(
        card_request(&asking, db.clone(), CardKind::Access, false),
        now,
    );
    assert_eq!(state.card_password(opened.card), None);

    // What became of an ssh's password request is kept a while.
    state.note_password_ask(100, PasswordAsk::Given, now);
    assert_eq!(state.password_ask(100, now), Some(PasswordAsk::Given));
    assert_eq!(state.password_ask(101, now), None);
}

#[test]
fn deny_holds_for_a_minute_and_hiding_denies_nothing() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, None);
    let web = vec![profile("web-01", "deploy")];
    let mut opened = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    state.set_hidden(true);
    assert!(state.view().hidden);
    assert!(
        opened.answer.try_recv().is_err(),
        "hiding answered the card"
    );
    assert_eq!(
        state.check_grants(&claude_key(), &web, now),
        GrantCheck::NotAllowed
    );
    state.deny(opened.card, now);
    assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Denied);
    assert_eq!(
        state.check_grants(&claude_key(), &web, now + Duration::from_secs(12)),
        GrantCheck::DeniedRecently(Duration::from_secs(12))
    );
    // Another profile is not held.
    assert_eq!(
        state.check_grants(&claude_key(), &[profile("shop", "deploy")], now),
        GrantCheck::NotAllowed
    );
    assert_eq!(
        state.check_grants(&claude_key(), &web, now + Duration::from_secs(61)),
        GrantCheck::NotAllowed
    );
    let log = state.log_lines();
    assert_eq!(log[0].result, "denied");
    assert_eq!(log[0].what, "key servers_ed25519");
    assert_eq!(log[0].program, "claude.exe");
    assert_eq!(log[0].profile, "web-01");
}

#[test]
fn a_new_card_shows_the_hidden_dialog_again() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, None);
    state.open_card(
        card_request(
            &asking,
            vec![profile("web-01", "deploy")],
            CardKind::Access,
            false,
        ),
        now,
    );
    state.set_hidden(true);
    // A request that joins a card leaves it hidden; a new card shows it.
    state.open_card(
        card_request(
            &asking,
            vec![profile("web-01", "deploy")],
            CardKind::Access,
            false,
        ),
        now,
    );
    assert!(state.view().hidden);
    state.open_card(
        card_request(
            &asking,
            vec![profile("shop", "deploy")],
            CardKind::Access,
            false,
        ),
        now,
    );
    assert!(!state.view().hidden);
}

#[test]
fn requests_for_the_same_program_and_profile_share_a_card_and_time_out_one_by_one() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, None);
    let web = vec![profile("web-01", "deploy")];
    let first = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    let mut second = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now + Duration::from_secs(30),
    );
    assert!(first.new_card);
    assert!(!second.new_card);
    assert_eq!(first.card, second.card);
    assert_eq!(state.view().cards[0].requests, 2);
    // Another profile, or another program, gets its own card.
    let other = requester(r"C:\Tools\cursor.exe", None);
    let third = state.open_card(card_request(&other, web, CardKind::Access, false), now);
    let fourth = state.open_card(
        card_request(
            &asking,
            vec![profile("shop", "deploy")],
            CardKind::Access,
            false,
        ),
        now,
    );
    assert!(third.new_card && fourth.new_card);
    assert_eq!(state.view().cards.len(), 3);
    assert_eq!(state.view().repeated_programs(), ["claude.exe"]);

    // The first request stops waiting; the card stays for the second.
    assert_eq!(
        state.stop_waiting(first.card, first.waiter),
        AccessResult::NoAnswer
    );
    assert!(!state.view().cards[0].stopped_waiting);
    assert_eq!(state.waiting_requests(), 3);
    state.allow(first.card, AllowScope::Once, now + Duration::from_secs(40));
    assert_eq!(second.answer.try_recv().unwrap(), AccessResult::Allowed);
    assert_eq!(state.view().cards.len(), 2);
}

#[test]
fn a_card_stays_ten_minutes_and_a_late_allow_counts_for_the_next_try() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, None);
    let web = vec![profile("web-01", "deploy")];
    let opened = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    let after_wait = now + Duration::from_secs(60);
    state.stop_waiting(opened.card, opened.waiter);
    assert!(state.view().cards[0].stopped_waiting);
    assert!(!state.tick(after_wait + Duration::from_secs(599)));
    assert_eq!(state.view().cards.len(), 1);
    // Allow once now covers the next request within 10 minutes, once.
    let clicked = after_wait + Duration::from_secs(599);
    state.allow(opened.card, AllowScope::Once, clicked);
    let later = clicked + Duration::from_secs(599);
    assert_eq!(
        state.check_grants(&claude_key(), &web, later),
        GrantCheck::Allowed("used, allowed once".to_owned())
    );
    assert_eq!(
        state.check_grants(&claude_key(), &web, later),
        GrantCheck::NotAllowed
    );

    // Unanswered, the card goes as "no answer" after its 10 minutes.
    let opened = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    state.stop_waiting(opened.card, opened.waiter);
    assert!(state.tick(after_wait + Duration::from_secs(600)));
    assert!(state.view().cards.is_empty());
    assert_eq!(state.log_lines()[0].result, "no answer");

    // A late Allow once ends after its 10 minutes when no request came.
    let opened = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    state.stop_waiting(opened.card, opened.waiter);
    state.allow(opened.card, AllowScope::Once, now);
    assert_eq!(
        state.check_grants(&claude_key(), &web, now + Duration::from_secs(601)),
        GrantCheck::NotAllowed
    );
}

#[test]
fn a_locked_key_times_out_as_locked_and_one_unlock_serves_every_card() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, None);
    let other = requester(r"C:\Tools\cursor.exe", None);
    let first = state.open_card(
        card_request(
            &asking,
            vec![profile("web-01", "deploy")],
            CardKind::Access,
            true,
        ),
        now,
    );
    let mut unlock = state.open_card(
        card_request(
            &other,
            vec![profile("web-01", "deploy")],
            CardKind::Unlock,
            false,
        ),
        now,
    );
    assert_eq!(
        state.stop_waiting(first.card, first.waiter),
        AccessResult::Locked
    );
    assert_eq!(state.locked_fingerprints(), ["SHA256:a"]);
    state.key_unlocked("SHA256:a");
    let view = state.view();
    // The access card keeps only its buttons; the unlock prompt is answered.
    assert_eq!(view.cards.len(), 1);
    assert!(!view.cards[0].needs_passphrase);
    assert_eq!(unlock.answer.try_recv().unwrap(), AccessResult::Allowed);
    assert_eq!(state.log_lines()[0].result, "unlocked");
    assert!(state.locked_fingerprints().is_empty());

    // Unanswered after its 10 minutes, a card with a passphrase goes as "key locked".
    let opened = state.open_card(
        card_request(
            &asking,
            vec![profile("shop", "deploy")],
            CardKind::Access,
            true,
        ),
        now,
    );
    state.stop_waiting(opened.card, opened.waiter);
    state.tick(now + Duration::from_secs(660));
    assert_eq!(state.log_lines()[0].result, "key locked");
}

#[test]
fn cancel_in_the_unlock_prompt_fails_with_a_locked_key() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, Some(100));
    state.note_ssh(100, Some(30), "id-web-01", None, now);
    let mut opened = state.open_card(
        card_request(
            &asking,
            vec![profile("web-01", "deploy")],
            CardKind::Unlock,
            false,
        ),
        now,
    );
    state.cancel_unlock(opened.card);
    assert_eq!(opened.answer.try_recv().unwrap(), AccessResult::Locked);
    assert_eq!(
        state.ssh_note(100).unwrap().outcome,
        Some(SshOutcome::Locked {
            key: "servers_ed25519".to_owned()
        })
    );
    assert_eq!(state.log_lines()[0].result, "cancelled");
}

#[test]
fn root_makes_allow_once_the_primary_and_titles_name_the_users() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, None);
    state.open_card(
        card_request(
            &asking,
            vec![profile("web-01", "deploy"), profile("shop", "deploy")],
            CardKind::Access,
            false,
        ),
        now,
    );
    state.open_card(
        card_request(
            &asking,
            vec![profile("db", "root")],
            CardKind::Access,
            false,
        ),
        now,
    );
    let view = state.view();
    assert_eq!(
        view.cards[0].title(),
        "Allow access to web-01 or shop (deploy)"
    );
    assert!(!view.cards[0].root);
    assert_eq!(view.cards[1].title(), "Allow access to db (root)");
    assert!(view.cards[1].root);
    assert_eq!(view.cards[0].chain, "ssh.exe \u{2190} claude.exe");
    assert_eq!(view.waiting(), 2);
}

#[test]
fn one_toast_is_shown_replaced_and_removed() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, None);
    let web = vec![profile("web-01", "deploy")];
    let first = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    let one = "claude.exe wants to log in to web-01 (deploy) \u{2014} confirm in PenSSH";
    assert_eq!(
        state.toast_change(),
        Some(ToastAction::Show {
            text: one.to_owned(),
            sound: true
        })
    );
    // A request that joins the card changes nothing.
    state.open_card(card_request(&asking, web, CardKind::Access, false), now);
    assert_eq!(state.toast_change(), None);
    let second = state.open_card(
        card_request(
            &asking,
            vec![profile("shop", "deploy")],
            CardKind::Access,
            false,
        ),
        now,
    );
    assert_eq!(
        state.toast_change(),
        Some(ToastAction::Show {
            text: "2 access requests waiting \u{2014} confirm in PenSSH".to_owned(),
            sound: true
        })
    );
    // One answered: replaced silently.
    state.deny(second.card, now);
    assert_eq!(
        state.toast_change(),
        Some(ToastAction::Show {
            text: one.to_owned(),
            sound: false
        })
    );
    state.deny(first.card, now);
    assert_eq!(state.toast_change(), Some(ToastAction::Remove));
    assert_eq!(state.toast_change(), None);
}

#[test]
fn host_key_dialogs_are_shared_and_answered() {
    use russh::keys::ssh_key::PublicKey;

    let key = PublicKey::from_openssh(
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl",
    )
    .unwrap();
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let asking = requester(CLAUDE, Some(100));
    state.note_ssh(100, Some(30), "id-web-01", None, now);
    let first = state.open_host_key(&asking, "web-01.example.com", 22, &key, None, now);
    let mut second = state.open_host_key(&asking, "web-01.example.com", 22, &key, None, now);
    assert_eq!(first.card, second.card);
    assert_eq!(state.view().host_keys.len(), 1);
    assert_eq!(state.view().host_keys[0].key_type, "ED25519");
    assert_eq!(
        state.toast_change(),
        Some(ToastAction::Show {
            text: "claude.exe is connecting to web-01.example.com, whose host key PenSSH does not know \u{2014} check it in PenSSH".to_owned(),
            sound: true
        })
    );
    // The first ssh stops waiting; it is told the key was not trusted.
    state.host_key_stop_waiting(first.card, first.waiter);
    assert_eq!(
        state.ssh_note(100).unwrap().outcome,
        Some(SshOutcome::HostKeyNotTrusted {
            host: "web-01.example.com:22".to_owned()
        })
    );
    assert!(!state.view().host_keys[0].stopped_waiting);
    state.finish_host_key(
        first.card,
        &HostKeyDecision::Trusted("web-01.example.com ssh-ed25519 AAAA".to_owned()),
        "trusted",
    );
    assert!(matches!(
        second.answer.try_recv().unwrap(),
        HostKeyDecision::Trusted(_)
    ));
    let log = &state.log_lines()[0];
    assert_eq!(log.what, "host key of web-01.example.com:22");
    assert_eq!(log.result, "trusted");
    assert!(state.view().host_keys.is_empty());
}

#[test]
fn the_log_keeps_five_hundred_lines_and_clears() {
    let mut state = AccessState::new(AccessTimes::default());
    for index in 0..510 {
        state.log("claude.exe", "web-01", "key a", &format!("line {index}"));
    }
    let log = state.log_lines();
    assert_eq!(log.len(), 500);
    assert_eq!(log[0].result, "line 509");
    state.clear_log();
    assert!(state.log_lines().is_empty());
    // The toast problem is logged once per run.
    state.log_toast_problem("Windows notifications are off for PenSSH");
    state.log_toast_problem("Windows notifications are off for PenSSH");
    assert_eq!(state.log_lines().len(), 1);
}

#[test]
fn the_timer_runs_only_while_something_can_run_out() {
    let mut state = AccessState::new(AccessTimes::default());
    let now = Instant::now();
    let tick = Duration::from_millis(250);
    // Nothing open, nothing to run out: the timer sleeps until a change.
    assert_eq!(state.next_tick(now, tick), None);

    // An open card: every tick.
    let asking = requester(CLAUDE, None);
    let web = vec![profile("web-01", "deploy")];
    let opened = state.open_card(
        card_request(&asking, web.clone(), CardKind::Access, false),
        now,
    );
    assert_eq!(state.next_tick(now, tick), Some(now + tick));

    // Allowed for 1 hour: the card is gone, and the timer wakes when the grant ends.
    state.allow(opened.card, AllowScope::Hour, now);
    assert_eq!(
        state.next_tick(now, tick),
        Some(now + Duration::from_secs(3600))
    );

    // A grant until PenSSH closes never runs out.
    state.end_grants();
    let opened = state.open_card(card_request(&asking, web, CardKind::Access, false), now);
    state.allow(opened.card, AllowScope::UntilClose, now);
    assert_eq!(state.next_tick(now, tick), None);

    // A ticket is dropped after the outcome time: the timer wakes then.
    let ticket = state.new_ticket(now);
    assert_eq!(
        state.next_tick(now, tick),
        Some(now + AccessTimes::default().outcome_keep)
    );
    state.finish_ticket(ticket, AccessResult::Allowed);
}
