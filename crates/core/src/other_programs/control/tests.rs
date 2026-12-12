//! Unit tests of this module.

use super::{
    ANSWER_TIME, ControlAnswer, ControlError, ControlPipe, ControlRequest, ControlState,
    FrameError, FrontRequests, HostKeyResult, MAX_MESSAGE, NOT_SUPPORTED_YET, ask, ask_blocking,
    ask_over, ask_with_owner, pipe_taken, read_message, serve_connection, write_message,
};
use crate::agent::{AgentSnapshot, AgentStatus, AgentView, KeyState, KeyView};
use crate::other_programs::control::PongAnswer;
use crate::other_programs::system_ssh::SshVersion;
use crate::profiles::{Login, Profile};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn profile(name: &str, login: Login, key_file: &str) -> Profile {
    Profile {
        id: format!("id-{name}"),
        name: name.to_owned(),
        host: format!("{}.example.com", name.to_lowercase().replace(' ', "-")),
        port: 2222,
        user: "deploy".to_owned(),
        login,
        key_file: key_file.to_owned(),
        proxy_jump: String::new(),
        terminal: None,
        remote_folder: String::new(),
    }
}

fn key(name: &str, sha256: &str, state: KeyState) -> KeyView {
    KeyView {
        id: format!("~/.ssh/{name}"),
        name: name.to_owned(),
        path: format!("~/.ssh/{name}"),
        type_label: None,
        fingerprint: None,
        sha256: Some(sha256.to_owned()),
        file: PathBuf::from(name),
        state,
        warnings: Vec::new(),
        can_unlock: true,
    }
}

fn state(known_hosts: Option<PathBuf>) -> ControlState {
    let mut snapshot = AgentSnapshot::starting("pipe", "pipe-terminal");
    snapshot.status = AgentStatus::Running;
    snapshot.keys = vec![
        key(
            "servers_ed25519",
            "SHA256:one",
            KeyState::Unlocked {
                locks_at: Some(Instant::now() + Duration::from_secs(47 * 60 - 10)),
            },
        ),
        key(
            "copy_of_it",
            "SHA256:one",
            KeyState::Unlocked { locks_at: None },
        ),
        key("locked", "SHA256:two", KeyState::Locked),
        key(
            "forever",
            "SHA256:three",
            KeyState::Unlocked { locks_at: None },
        ),
    ];
    ControlState {
        profiles: Arc::new(Mutex::new(vec![
            profile("web-01", Login::Key, "~/.ssh/servers_ed25519"),
            profile("Shop staging", Login::Key, ""),
            profile("DB (backup)", Login::Password, ""),
        ])),
        agent: AgentView::fixed(snapshot),
        ssh_config: Some(PathBuf::from(
            r"C:\Users\dev\AppData\Local\penssh\ssh_config",
        )),
        known_hosts,
        home: None,
        version: "0.2.0".to_owned(),
        pid: 4812,
        front: FrontRequests::new(Arc::new(|| {})),
        gate: None,
        ssh_version: super::no_ssh_version(),
    }
}

#[test]
fn messages_are_tagged_json() {
    let request = serde_json::to_string(&ControlRequest::Profile {
        host: "web-01".to_owned(),
    })
    .unwrap();
    assert_eq!(request, r#"{"request":"profile","host":"web-01"}"#);
    assert_eq!(
        serde_json::to_string(&ControlRequest::Status).unwrap(),
        r#"{"request":"status"}"#
    );
    let answer = serde_json::to_string(&ControlAnswer::HostKey {
        result: HostKeyResult::NotTrusted,
        line: None,
    })
    .unwrap();
    assert_eq!(answer, r#"{"answer":"host_key","result":"not_trusted"}"#);
    let host_key: ControlRequest = serde_json::from_str(
        r#"{"request":"host_key","reason":"HOSTNAME","host":"h","port":22,"key_type":"ssh-ed25519","key":"AAAA"}"#,
    )
    .unwrap();
    assert!(matches!(host_key, ControlRequest::HostKey { port: 22, .. }));
}

#[test]
fn access_host_key_and_ssh_messages_are_tagged_json() {
    use super::{AccessAnswer, AccessAnswerResult};
    use crate::other_programs::access::SshOutcome;

    let waiting = ControlAnswer::Access(AccessAnswer {
        result: AccessAnswerResult::Waiting,
        ticket: Some(7),
        program: "claude.exe".to_owned(),
        profile: "web-01".to_owned(),
        key: None,
    });
    assert_eq!(
        serde_json::to_string(&waiting).unwrap(),
        r#"{"answer":"access","result":"waiting","ticket":7,"program":"claude.exe","profile":"web-01"}"#
    );
    let trusted = ControlAnswer::HostKey {
        result: HostKeyResult::Trusted,
        line: Some("h ssh-ed25519 AAAA".to_owned()),
    };
    assert_eq!(
        serde_json::to_string(&trusted).unwrap(),
        r#"{"answer":"host_key","result":"trusted","line":"h ssh-ed25519 AAAA"}"#
    );
    let outcome = ControlAnswer::SshOutcome {
        outcome: Some(SshOutcome::Locked {
            key: "servers_ed25519".to_owned(),
        }),
    };
    let text = serde_json::to_string(&outcome).unwrap();
    assert_eq!(
        text,
        r#"{"answer":"ssh_outcome","outcome":{"kind":"locked","key":"servers_ed25519"}}"#
    );
    assert_eq!(
        serde_json::from_str::<ControlAnswer>(&text).unwrap(),
        outcome
    );
    let started: ControlRequest =
        serde_json::from_str(r#"{"request":"ssh_started","ssh_pid":5,"host":"web-01"}"#).unwrap();
    assert_eq!(
        started,
        ControlRequest::SshStarted {
            ssh_pid: 5,
            host: "web-01".to_owned(),
            command: None
        }
    );
}

#[test]
fn password_and_status_messages_are_tagged_json_and_the_password_is_hex() {
    use super::{
        AllowedAnswer, HostNeed, HostStatusAnswer, PasswordRefusal, PasswordText, wiped_json,
    };
    use crate::secrets::Secret;

    let request: ControlRequest =
        serde_json::from_str(r#"{"request":"password","profile":"id-db"}"#).unwrap();
    assert_eq!(
        request,
        ControlRequest::Password {
            profile: "id-db".to_owned()
        }
    );
    let request: ControlRequest =
        serde_json::from_str(r#"{"request":"host_status","host":"web-01"}"#).unwrap();
    assert_eq!(
        request,
        ControlRequest::HostStatus {
            host: "web-01".to_owned()
        }
    );

    // The password goes as the hex of its UTF-8 bytes, quotes and all.
    let password = ControlAnswer::Password {
        password: PasswordText::new(&Secret::from("p\u{e4}ss\"1")),
    };
    let bytes = wiped_json(&password).unwrap();
    assert_eq!(
        std::str::from_utf8(&bytes).unwrap(),
        r#"{"answer":"password","password":"70c3a473732231"}"#
    );
    assert_eq!(serde_json::to_vec(&password).unwrap(), *bytes);
    let back: ControlAnswer = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(back, password);
    match back {
        ControlAnswer::Password { password } => {
            assert_eq!(password.bytes(), "p\u{e4}ss\"1".as_bytes());
            assert_eq!(format!("{password:?}"), "PasswordText(hidden)");
        }
        other => panic!("{other:?}"),
    }
    for broken in [r#""7""#, r#""zz""#, "12"] {
        let text = format!(r#"{{"answer":"password","password":{broken}}}"#);
        assert!(
            serde_json::from_str::<ControlAnswer>(&text).is_err(),
            "{text}"
        );
    }

    let refused = ControlAnswer::PasswordRefused {
        reason: PasswordRefusal::NoPassword,
        profile: "db".to_owned(),
    };
    assert_eq!(
        serde_json::to_string(&refused).unwrap(),
        r#"{"answer":"password_refused","reason":"no_password","profile":"db"}"#
    );
    let host = ControlAnswer::HostStatus(HostStatusAnswer {
        host: "web-01".to_owned(),
        program: "claude.exe".to_owned(),
        needs: vec![HostNeed::Approval, HostNeed::Unlock, HostNeed::Password],
        key: None,
    });
    let text = serde_json::to_string(&host).unwrap();
    assert_eq!(
        text,
        r#"{"answer":"host_status","host":"web-01","program":"claude.exe","needs":["approval","unlock","password"]}"#
    );
    assert_eq!(serde_json::from_str::<ControlAnswer>(&text).unwrap(), host);

    // A status from an older PenSSH has no `included` or `once`.
    let grant: AllowedAnswer =
        serde_json::from_str(r#"{"program":"claude.exe","profile":"db","until":null}"#).unwrap();
    assert!(!grant.once);
}

#[test]
fn open_asks_the_app_to_come_to_the_front_once() {
    assert_eq!(
        serde_json::to_string(&ControlRequest::Open).unwrap(),
        r#"{"request":"open"}"#
    );
    assert_eq!(
        serde_json::to_string(&ControlAnswer::Opened).unwrap(),
        r#"{"answer":"opened"}"#
    );
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = woken.clone();
    let mut control = state(None);
    control.front = FrontRequests::new(Arc::new(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    assert!(!control.front.take());
    assert_eq!(control.answer(ControlRequest::Open), ControlAnswer::Opened);
    assert_eq!(control.answer(ControlRequest::Open), ControlAnswer::Opened);
    assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 2);
    // Two requests before the app looks are one.
    assert!(control.front.take());
    assert!(!control.front.take());
}

#[test]
fn a_message_round_trips_and_the_limit_holds_both_ways() {
    runtime().block_on(async {
        let (mut client, mut server) = tokio::io::duplex(4 * MAX_MESSAGE);
        let largest = vec![b'x'; MAX_MESSAGE];
        write_message(&mut client, &largest).await.unwrap();
        assert_eq!(*read_message(&mut server).await.unwrap(), largest);

        // Over the limit: nothing is written.
        let too_long = vec![b'x'; MAX_MESSAGE + 1];
        assert!(write_message(&mut client, &too_long).await.is_err());

        // A length over the limit is refused before its bytes are read.
        let length = u32::try_from(MAX_MESSAGE + 1).unwrap();
        client.write_all(&length.to_le_bytes()).await.unwrap();
        match read_message(&mut server).await {
            Err(FrameError::TooLong(length)) => assert_eq!(length, MAX_MESSAGE + 1),
            other => panic!("expected TooLong, got {other:?}"),
        }
    });
    runtime().block_on(async {
        // A stream that ends inside a message is an error, not a short message.
        let (mut client, mut server) = tokio::io::duplex(1024);
        client.write_all(&10_u32.to_le_bytes()).await.unwrap();
        client.write_all(b"abc").await.unwrap();
        drop(client);
        assert!(matches!(
            read_message(&mut server).await,
            Err(FrameError::Io(_))
        ));
    });
}

#[test]
fn ping_and_status_tell_the_ssh_version_penssh_knows() {
    assert_eq!(
        serde_json::to_string(&ControlRequest::Ping).unwrap(),
        r#"{"request":"ping"}"#
    );
    // Not checked yet (PenSSH just started).
    let mut control = state(None);
    assert_eq!(
        control.answer(ControlRequest::Ping),
        ControlAnswer::Pong(PongAnswer {
            pid: 4812,
            ssh_version: None
        })
    );
    control.ssh_version = Arc::new(|| Some(SshVersion { major: 9, minor: 5 }));
    let pong = control.answer(ControlRequest::Ping);
    let text = serde_json::to_string(&pong).unwrap();
    assert_eq!(
        text,
        r#"{"answer":"pong","pid":4812,"ssh_version":{"major":9,"minor":5}}"#
    );
    assert_eq!(serde_json::from_str::<ControlAnswer>(&text).unwrap(), pong);
    let ControlAnswer::Status(status) = control.answer(ControlRequest::Status) else {
        panic!("expected a status");
    };
    assert_eq!(status.ssh_version, Some(SshVersion { major: 9, minor: 5 }));
    // An answer without the field reads as not known.
    let older: PongAnswer = serde_json::from_str(r#"{"pid":1}"#).unwrap();
    assert_eq!(older.ssh_version, None);
}

#[test]
fn status_lists_each_unlocked_key_once() {
    let ControlAnswer::Status(status) = state(None).answer(ControlRequest::Status) else {
        panic!("expected a status");
    };
    assert_eq!(status.version, "0.2.0");
    assert_eq!(status.pid, 4812);
    assert_eq!(
        status.ssh_config.as_deref(),
        Some(r"C:\Users\dev\AppData\Local\penssh\ssh_config")
    );
    let names: Vec<&str> = status.keys.iter().map(|key| key.name.as_str()).collect();
    assert_eq!(names, ["servers_ed25519", "forever"]);
    assert_eq!(status.keys[0].locks_in_minutes, Some(47));
    assert_eq!(status.keys[0].fingerprint.as_deref(), Some("SHA256:one"));
    assert_eq!(status.keys[1].locks_in_minutes, None);
}

#[test]
fn a_profile_is_found_by_alias_or_name() {
    let state = state(None);
    let ControlAnswer::Profile(web) = state.answer(ControlRequest::Profile {
        host: "WEB-01".to_owned(),
    }) else {
        panic!("expected web-01");
    };
    assert_eq!(web.id, "id-web-01");
    assert_eq!(web.host, "web-01");
    assert_eq!(web.hostname, "web-01.example.com");
    assert_eq!(web.port, 2222);
    assert_eq!(web.login, Login::Key);
    assert!(web.has_key);

    let ControlAnswer::Profile(shop) = state.answer(ControlRequest::Profile {
        host: "shop staging".to_owned(),
    }) else {
        panic!("expected Shop staging");
    };
    assert_eq!(shop.host, "shop-staging");
    assert!(!shop.has_key);

    let ControlAnswer::Profile(backup) = state.answer(ControlRequest::Profile {
        host: "db-backup".to_owned(),
    }) else {
        panic!("expected DB (backup)");
    };
    assert_eq!(backup.login, Login::Password);
    assert!(backup.has_key);

    assert_eq!(
        state.answer(ControlRequest::Profile {
            host: "nothing".to_owned()
        }),
        ControlAnswer::NoProfile {
            host: "nothing".to_owned()
        }
    );
    // The JSON names the login as the profile file does.
    let json = serde_json::to_string(&ControlAnswer::Profile(backup)).unwrap();
    assert!(json.contains(r#""login":"password""#), "{json}");
    assert!(json.starts_with(r#"{"answer":"profile","#), "{json}");
}

#[test]
fn access_is_not_answered_yet_but_an_unknown_host_says_so() {
    let state = state(None);
    assert_eq!(
        state.answer(ControlRequest::Access {
            host: "web-01".to_owned()
        }),
        ControlAnswer::NotSupported {
            message: NOT_SUPPORTED_YET.to_owned()
        }
    );
    assert_eq!(
        state.answer(ControlRequest::Access {
            host: "nothing".to_owned()
        }),
        ControlAnswer::NoProfile {
            host: "nothing".to_owned()
        }
    );
}

#[test]
fn a_host_key_is_known_only_when_known_hosts_has_it() {
    let folder = std::env::temp_dir().join(format!(
        "penssh-test-control-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let known_hosts = folder.join("known_hosts");
    let key =
        crate::agent::keys::unlock(crate::agent::keys::tests::ED25519_PLAIN, false, None).unwrap();
    let public = key.public_key().clone();
    crate::ssh::host_keys::learn(&known_hosts, "web-01.example.com", 22, &public).unwrap();
    let line = public.to_openssh().unwrap();
    let (key_type, base64) = line.split_once(' ').unwrap();
    let base64 = base64.split(' ').next().unwrap();
    let request = |host: &str, port: u16| ControlRequest::HostKey {
        reason: "HOSTNAME".to_owned(),
        host: host.to_owned(),
        port,
        key_type: key_type.to_owned(),
        key: base64.to_owned(),
    };
    let state = state(Some(known_hosts.clone()));
    assert_eq!(
        state.answer(request("web-01.example.com", 22)),
        ControlAnswer::HostKey {
            result: HostKeyResult::Known,
            line: None
        }
    );
    assert_eq!(
        state.answer(request("web-01.example.com", 2222)),
        ControlAnswer::HostKey {
            result: HostKeyResult::NotTrusted,
            line: None
        }
    );
    assert_eq!(
        state.answer(request("other.example.com", 22)),
        ControlAnswer::HostKey {
            result: HostKeyResult::NotTrusted,
            line: None
        }
    );
    assert!(matches!(
        state.answer(ControlRequest::HostKey {
            reason: "HOSTNAME".to_owned(),
            host: "h".to_owned(),
            port: 22,
            key_type: "ssh-ed25519".to_owned(),
            key: "not base64".to_owned(),
        }),
        ControlAnswer::BadRequest { .. }
    ));
    // ssh passes `[host]:port` for other ports: a key saved for that port is known.
    crate::ssh::host_keys::learn(&known_hosts, "web-01.example.com", 2222, &public).unwrap();
    assert_eq!(
        state.answer(request("[web-01.example.com]:2222", 2222)),
        ControlAnswer::HostKey {
            result: HostKeyResult::Known,
            line: None
        }
    );
    // Patterns, lists and line ends are not host names.
    for bad in [
        "*",
        "a,b",
        "@cert-authority",
        "web 01",
        "web-01\nx",
        "[web-01]:2223",
    ] {
        assert_eq!(
            state.answer(request(bad, 2222)),
            ControlAnswer::BadRequest {
                message: "The host name is not valid.".to_owned()
            },
            "{bad:?}"
        );
    }
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_connection_gets_one_answer_and_bad_requests_are_told_so() {
    runtime().block_on(async {
        let (mut client, server) = tokio::io::duplex(4 * MAX_MESSAGE);
        let served = tokio::spawn(serve_connection(server, state(None), ANSWER_TIME, 0));
        let answer = ask_over(&mut client, &ControlRequest::Status)
            .await
            .unwrap();
        assert!(matches!(answer, ControlAnswer::Status(_)));
        served.await.unwrap();
        // The server closed the connection after its one answer.
        let mut rest = Vec::new();
        client.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());

        let (mut client, server) = tokio::io::duplex(4 * MAX_MESSAGE);
        let served = tokio::spawn(serve_connection(server, state(None), ANSWER_TIME, 0));
        write_message(&mut client, br#"{"request":"fly"}"#)
            .await
            .unwrap();
        let answer = read_message(&mut client).await.unwrap();
        let answer: ControlAnswer = serde_json::from_slice(&answer).unwrap();
        assert!(
            matches!(answer, ControlAnswer::BadRequest { .. }),
            "{answer:?}"
        );
        served.await.unwrap();
    });
}

#[test]
fn a_request_over_the_limit_or_too_slow_gets_no_answer() {
    runtime().block_on(async {
        let (mut client, server) = tokio::io::duplex(1024);
        let served = tokio::spawn(serve_connection(server, state(None), ANSWER_TIME, 0));
        let length = u32::try_from(MAX_MESSAGE + 1).unwrap();
        client.write_all(&length.to_le_bytes()).await.unwrap();
        served.await.unwrap();
        let mut rest = Vec::new();
        client.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());

        // A client that sends nothing is closed after the request time.
        let (mut client, server) = tokio::io::duplex(1024);
        let started = Instant::now();
        let served = tokio::spawn(serve_connection(
            server,
            state(None),
            Duration::from_millis(100),
            0,
        ));
        served.await.unwrap();
        assert!(started.elapsed() < ANSWER_TIME);
        let mut rest = Vec::new();
        client.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
    });
    // A request over the limit is not even sent.
    let huge = ControlRequest::Profile {
        host: "x".repeat(MAX_MESSAGE),
    };
    let pipe = format!(
        r"\\.\pipe\penssh-test-control-{}",
        crate::profiles::new_id(&[])
    );
    let runtime = runtime();
    runtime.block_on(async {
        let pipe_server = ControlPipe::create(&pipe).unwrap();
        tokio::spawn(pipe_server.run(state(None)));
        assert_eq!(
            ask(&pipe, &huge, ANSWER_TIME).await,
            Err(ControlError::TooLong)
        );
    });
}

#[test]
fn the_pipe_answers_and_refuses_a_second_server() {
    let pipe = format!(
        r"\\.\pipe\penssh-test-control-{}",
        crate::profiles::new_id(&[])
    );
    // Nobody has the pipe yet.
    assert!(!pipe_taken(&pipe));
    assert_eq!(
        ask_blocking(&pipe, &ControlRequest::Status, ANSWER_TIME),
        Err(ControlError::NotRunning)
    );
    // The server runs on an engine thread, as in the app.
    let engine = crate::engine::Engine::start().unwrap();
    let handle = engine.handle().clone();
    let entered = handle.enter();
    let pipe_server = ControlPipe::create(&pipe).unwrap();
    assert!(ControlPipe::create(&pipe).is_err());
    drop(entered);
    handle.spawn(pipe_server.run(state(None)));
    // Several clients one after the other, each on its own connection.
    for _ in 0..3 {
        let answer = ask_blocking(&pipe, &ControlRequest::Status, ANSWER_TIME).unwrap();
        let ControlAnswer::Status(status) = answer else {
            panic!("expected a status, got {answer:?}");
        };
        assert_eq!(status.pid, 4812);
    }
    let answer = ask_blocking(
        &pipe,
        &ControlRequest::Profile {
            host: "web-01".to_owned(),
        },
        ANSWER_TIME,
    )
    .unwrap();
    assert!(matches!(answer, ControlAnswer::Profile(_)));
    assert!(pipe_taken(&pipe));
    // A pipe owned by another account (SYSTEM here) is not this user's PenSSH: nothing is
    // sent to it.
    let runtime = runtime();
    assert_eq!(
        runtime.block_on(ask_with_owner(
            &pipe,
            &ControlRequest::Status,
            ANSWER_TIME,
            "S-1-5-18"
        )),
        Err(ControlError::NotOwnPipe)
    );
    let owner = crate::agent::security::UserSid::current()
        .unwrap()
        .to_sddl()
        .unwrap();
    assert!(matches!(
        runtime.block_on(ask_with_owner(
            &pipe,
            &ControlRequest::Status,
            ANSWER_TIME,
            &owner
        )),
        Ok(ControlAnswer::Status(_))
    ));
}
