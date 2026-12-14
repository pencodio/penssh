//! Real compress and extract on the server (docs/spec.md, Milestone 12, "Tests"), through a
//! whole SFTP window's task, the way the app drives it: commands in, snapshots out.
//!
//! Run with `cargo test -p penssh-core --test archive_real -- --ignored --test-threads=1
//! --nocapture`. The tests unlock `~/.ssh/servers_rsa` in the built-in agent and connect to
//! `cayhost-buondua` from `~/.ssh/config`. They work only in `~/tmp/penssh-test-<random>` on the
//! server, which they create and remove (with `ssh.exe`), and they use a temporary
//! `known_hosts` file and no Credential Manager.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "the helpers of a test stop it on the first failure"
)]

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use penssh_core::agent::{AgentCommand, KeyAgent, LockAfter};
use penssh_core::archive::ArchiveTools;
use penssh_core::engine::Engine;
use penssh_core::places::{Places, PlacesData};
use penssh_core::sftp::{Folder, ListKind, SftpCommand, SftpHandle, SftpSnapshot, Side};
use penssh_core::ssh::plan::{self, LoginPlan, Plan};
use penssh_core::ssh::{Prompt, PromptAnswer, Settings};
use penssh_core::transfer::queue::{QueueRow, RowState};

/// The server the tests work on.
const HOST: &str = "cayhost-buondua";
/// A modified time the test files get: 2021-03-04 05:06:07 UTC.
const OLD_TIME: u64 = 1_614_834_367;
/// The plain files of the test folder.
const PLAIN_FILES: usize = 300;

/// A connected test window, its engine and agent, and its folder on the server. The handle is
/// dropped before the engine, as in the app.
struct Window {
    handle: SftpHandle,
    _agent: KeyAgent,
    _engine: Engine,
    /// `~/tmp/penssh-test-<random>` on the server.
    remote: Folder,
    /// A temporary local folder.
    local: PathBuf,
    known_hosts: PathBuf,
}

impl Drop for Window {
    fn drop(&mut self) {
        let name = self.remote.parts.last().cloned().unwrap_or_default();
        if name.starts_with("penssh-test-") {
            let _ = Command::new("ssh.exe")
                .args([
                    "-o",
                    "BatchMode=yes",
                    HOST,
                    &format!("rm -rf -- ~/tmp/{name}"),
                ])
                .output();
        }
        let _ = std::fs::remove_dir_all(&self.local);
        let _ = std::fs::remove_file(&self.known_hosts);
    }
}

/// Builds the plan for `cayhost-buondua`, logging in with the unlocked key only.
///
/// @return the plan.
fn test_plan() -> Plan {
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let home = penssh_core::paths::home_dir().unwrap();
    let config = penssh_core::profiles::ssh_config::SshConfig::load(
        &ssh_dir.join("config"),
        &ssh_dir,
        Some(&home),
    );
    let user = plan::windows_user();
    let mut test_plan = plan::for_config_host(HOST, &config.hosts, &user).unwrap();
    for hop in &mut test_plan.hops {
        hop.login = LoginPlan::Config {
            identity_files: Vec::new(),
        };
        hop.password_target = None;
    }
    test_plan
}

/// Waits until the window's snapshot passes a check.
///
/// @param handle the window.
/// @param seconds how long to wait.
/// @param what what is waited for, for the failure message.
/// @param check the check.
/// @return the snapshot that passed.
fn wait_for(
    handle: &SftpHandle,
    seconds: u64,
    what: &str,
    check: impl Fn(&SftpSnapshot) -> bool,
) -> SftpSnapshot {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        let snapshot = handle.snapshot();
        if check(&snapshot) {
            return snapshot;
        }
        if Instant::now() > deadline {
            let log: Vec<&str> = snapshot.log.iter().map(|line| line.text.as_str()).collect();
            panic!(
                "timed out waiting for {what}; rows {:?}; log {log:#?}",
                snapshot.queue
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Opens a window on the test server and makes the remote test folder.
///
/// @return the window.
fn open_window() -> Window {
    let ssh_dir = penssh_core::paths::ssh_dir().unwrap();
    let engine = Engine::start().unwrap();
    let id = penssh_core::profiles::new_id(&[]);
    let pipe = format!(r"\\.\pipe\penssh-test-archive-{id}");
    let mut agent =
        KeyAgent::start_with_pipe(&engine, LockAfter::default(), &pipe, None, Arc::new(|| {}));
    agent.send(AgentCommand::AddAndUnlock(ssh_dir.join("servers_rsa")));
    let deadline = Instant::now() + Duration::from_secs(20);
    while agent.snapshot().unlocked_count() != 1 {
        assert!(Instant::now() < deadline, "servers_rsa did not unlock");
        std::thread::sleep(Duration::from_millis(100));
    }
    let known_hosts = std::env::temp_dir().join(format!("penssh-test-known-hosts-{id}"));
    let local = std::env::temp_dir().join(format!("penssh-test-archive-{id}"));
    std::fs::create_dir_all(&local).unwrap();
    let settings = Settings {
        known_hosts: known_hosts.clone(),
        credentials: false,
        home: penssh_core::paths::home_dir(),
        settings_file: None,
        tar_stream: true,
        journal: None,
        edit_temp: Some(local.join("opened")),
        open_copies: false,
        places: Places::in_memory(PlacesData::default()),
    };
    let mut handle = SftpHandle::start(
        &engine,
        test_plan(),
        agent.keys(),
        settings,
        Arc::new(|| {}),
    );
    let asked = wait_for(
        &handle,
        30,
        "the host key prompt or a listing",
        |snapshot| snapshot.prompt.is_some() || snapshot.remote.listing.is_some(),
    );
    if let Some(prompt) = asked.prompt {
        assert!(matches!(prompt.prompt, Prompt::HostKeyNew { .. }));
        handle.send(SftpCommand::Answer {
            serial: prompt.serial,
            answer: PromptAnswer::TrustHostKey { save: true },
        });
    }
    let listed = wait_for(&handle, 30, "the start folder", |snapshot| {
        snapshot.remote.listing.is_some()
    });
    let mut remote = listed.remote.home.unwrap();
    let name = format!("penssh-test-{id}");
    remote_shell(&format!("mkdir -p -- ~/tmp/{name}"));
    remote.parts.push("tmp".to_owned());
    remote.parts.push(name);
    Window {
        handle,
        _agent: agent,
        _engine: engine,
        remote,
        local,
        known_hosts,
    }
}

/// Runs a command on the test server with `ssh.exe` and gives its output, trimmed.
///
/// @param command the command.
/// @return its output.
fn remote_shell(command: &str) -> String {
    let output = Command::new("ssh.exe")
        .args(["-o", "BatchMode=yes", HOST, command])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ssh {command} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Waits until no archive row runs or waits and gives the rows.
///
/// @param window the window.
/// @param seconds how long to wait.
/// @return the snapshot.
fn wait_finished(window: &Window, seconds: u64) -> SftpSnapshot {
    wait_for(
        &window.handle,
        seconds,
        "the archive rows to end",
        |snapshot| {
            !snapshot.queue.is_empty()
                && snapshot
                    .queue
                    .iter()
                    .all(|row| matches!(row.state, RowState::Done | RowState::Failed))
        },
    )
}

/// Sends a command, waits until its row is Done and clears it.
///
/// @param window the window.
/// @param command a Compress or Extract command.
/// @param seconds how long to wait.
/// @return the row.
fn run_done(window: &mut Window, command: SftpCommand, seconds: u64) -> QueueRow {
    window.handle.send(command);
    let snapshot = wait_finished(window, seconds);
    let row = snapshot.queue.first().cloned().unwrap();
    let log: Vec<&str> = snapshot.log.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(row.state, RowState::Done, "{row:?}; log {log:#?}");
    window.handle.send(SftpCommand::ClearFinished);
    wait_for(&window.handle, 10, "an empty queue", |snapshot| {
        snapshot.queue.is_empty()
    });
    row
}

/// The remote test folder as a quoted shell path.
///
/// @param window the window.
/// @return `'/home/…/tmp/penssh-test-…'`.
fn quoted(window: &Window) -> String {
    format!("'{}'", window.remote.text())
}

/// A folder below the remote test folder.
///
/// @param window the window.
/// @param name the folder's name.
/// @return the folder.
fn below(window: &Window, name: &str) -> Folder {
    let mut folder = window.remote.clone();
    folder.parts.push(name.to_owned());
    folder
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn the_probe_finds_the_servers_tools() {
    let window = open_window();
    let snapshot = wait_for(&window.handle, 30, "the tools probe", |snapshot| {
        snapshot.archive_tools != ArchiveTools::Unknown
    });
    println!("archive tools: {:?}", snapshot.archive_tools);
    let line = snapshot
        .log
        .iter()
        .find(|line| line.text.starts_with("Archive tools on the server"))
        .map(|line| line.text.clone());
    println!("log: {line:?}");
    assert!(line.is_some(), "the probe has its Log line");
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn compress_and_extract_a_folder_with_links_and_odd_names_on_the_server() {
    let mut window = open_window();
    let snapshot = wait_for(&window.handle, 30, "the tools probe", |snapshot| {
        snapshot.archive_tools != ArchiveTools::Unknown
    });
    let ArchiveTools::Found(tools) = snapshot.archive_tools else {
        panic!("the server runs no commands");
    };
    assert!(tools.tar && tools.gzip, "the test server has tar and gzip");
    let root = quoted(&window);
    // 300 small files, a link, a name with ', one starting with -, one with a backslash, a
    // non-ASCII one, and a subfolder; all with an old time.
    remote_shell(&format!(
        "cd {root} && mkdir -p site/sub && cd site && i=1; while [ $i -le {PLAIN_FILES} ]; do \
         printf 'file %s\\n' $i > f$i.txt; i=$((i+1)); done && printf q > \"it's.txt\" && \
         printf d > ./-dash.txt && printf b > 'back\\slash.txt' && printf a > \
         \"$(printf '\\341\\272\\242nh.txt')\" && printf o > sub/old.txt && ln -s f1.txt link && \
         touch -h -d @{OLD_TIME} -- * sub/old.txt sub"
    ));
    let files = PLAIN_FILES + 6;
    let remote = window.remote.clone();
    let mut formats = vec!["site.tar.gz"];
    if tools.zip && tools.unzip {
        formats.push("site.zip");
    } else {
        println!("zip or unzip is missing: only .tar.gz is tested");
    }
    for archive in &formats {
        let row = run_done(
            &mut window,
            SftpCommand::Compress {
                side: Side::Remote,
                folder: remote.clone(),
                names: vec!["site".to_owned()],
                archive: (*archive).to_owned(),
            },
            120,
        );
        assert_eq!(row.name, format!("Compress to {archive} ({files} files)"));
        assert_eq!(row.note, "on the server");
    }
    let listed = remote_shell(&format!("ls -A {root}"));
    assert!(
        !listed.contains("penssh-part"),
        "no part file is left: {listed}"
    );
    // The server's own tools list every name.
    let tar_names = remote_shell(&format!(
        "cd {root} && tar --quoting-style=literal -tzf site.tar.gz"
    ));
    let odd = [
        "site/it's.txt",
        "site/-dash.txt",
        "site/back\\slash.txt",
        "site/Ảnh.txt",
        "site/link",
        "site/sub/old.txt",
        "site/f300.txt",
    ];
    for name in odd {
        assert!(
            tar_names.lines().any(|line| line == format!("./{name}")),
            "{name} is in the .tar.gz: {tar_names}"
        );
    }
    assert_eq!(
        tar_names
            .lines()
            .filter(|line| !line.ends_with('/'))
            .count(),
        files
    );
    if formats.len() == 2 {
        let zip_names = remote_shell(&format!("cd {root} && unzip -Z1 site.zip"));
        for name in odd {
            assert!(
                zip_names.lines().any(|line| line == name),
                "{name} is in the .zip: {zip_names}"
            );
        }
    }

    // Extract each into a new folder, then into the same folder again.
    for archive in &formats {
        let out = below(&window, &format!("out-{}", archive.replace('.', "-")));
        for round in 0..2 {
            let row = run_done(
                &mut window,
                SftpCommand::Extract {
                    side: Side::Remote,
                    folder: remote.clone(),
                    names: vec![(*archive).to_owned()],
                    into: Some(out.clone()),
                },
                120,
            );
            println!("{archive} round {round}: {} · {}", row.name, row.note);
            if archive.ends_with(".tar.gz") {
                if round == 0 {
                    assert_eq!(row.name, format!("Extract {archive} ({files} files)"));
                    assert_eq!(row.note, "on the server");
                } else {
                    assert_eq!(
                        row.note,
                        format!("on the server · kept {files} files that already existed"),
                        "the second run keeps every file"
                    );
                }
            }
        }
        let place = format!("'{}'", out.text());
        let facts = remote_shell(&format!(
            "cd {place}/site && stat -c %Y sub/old.txt f1.txt && test -L link && echo link && \
             cat 'back\\slash.txt' \"it's.txt\" ./-dash.txt && echo && find . -type f | wc -l"
        ));
        let lines: Vec<&str> = facts.lines().collect();
        assert_eq!(
            lines,
            vec![
                OLD_TIME.to_string().as_str(),
                OLD_TIME.to_string().as_str(),
                "link",
                "bqd",
                (files - 1).to_string().as_str(),
            ],
            "{archive}: times, the link and the names are kept"
        );
    }
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn cancel_of_a_compress_kills_the_tool_and_leaves_no_part_file() {
    let mut window = open_window();
    wait_for(&window.handle, 30, "the tools probe", |snapshot| {
        snapshot.archive_tools != ArchiveTools::Unknown
    });
    let root = quoted(&window);
    remote_shell(&format!("head -c 209715200 /dev/urandom > {root}/big.bin"));
    let remote = window.remote.clone();
    window.handle.send(SftpCommand::Compress {
        side: Side::Remote,
        folder: remote,
        names: vec!["big.bin".to_owned()],
        archive: "big.tar.gz".to_owned(),
    });
    let running = wait_for(&window.handle, 30, "the compress to run", |snapshot| {
        snapshot
            .queue
            .first()
            .is_some_and(|row| row.state == RowState::Running)
    });
    let row = running.queue[0].id;
    // The tool's process id, as the server knows it.
    let deadline = Instant::now() + Duration::from_secs(10);
    let pid = loop {
        let found = remote_shell("pgrep -f 'big.tar.gz.penssh-par[t]' || true");
        if let Some(pid) = found.lines().next() {
            break pid.trim().to_owned();
        }
        assert!(Instant::now() < deadline, "tar did not start");
        std::thread::sleep(Duration::from_millis(100));
    };
    window.handle.send(SftpCommand::CancelRow { row });
    let snapshot = wait_for(&window.handle, 10, "the row to go", |snapshot| {
        snapshot.queue.is_empty()
    });
    assert!(
        snapshot
            .log
            .iter()
            .any(|line| line.text.starts_with("Cancelled Compress to big.tar.gz")),
        "the Log says so"
    );
    // The job deletes the part file once the tool ended (at most 2 s after the kill).
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let listed = remote_shell(&format!("ls -A {root}"));
        let alive = remote_shell(&format!("kill -0 {pid} 2>/dev/null && echo alive || true"));
        if !listed.contains("penssh-part") && !listed.contains("big.tar.gz") && alive.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "left: {listed}; process {pid}: {alive}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn an_archive_with_an_escaping_member_writes_nothing_outside_the_destination() {
    let mut window = open_window();
    let snapshot = wait_for(&window.handle, 30, "the tools probe", |snapshot| {
        snapshot.archive_tools != ArchiveTools::Unknown
    });
    let ArchiveTools::Found(tools) = snapshot.archive_tools else {
        panic!("the server runs no commands");
    };
    let root = quoted(&window);
    // A tar made on the server with -P keeps the `../escape.txt` member as it is.
    remote_shell(&format!(
        "cd {root} && mkdir -p maker dest && printf bad > escape.txt && cd maker && tar -cPf \
         ../evil.tar ../escape.txt && cd .. && rm escape.txt && tar -tf evil.tar"
    ));
    // A zip with the same member, made here and uploaded.
    let zip_path = window.local.join("evil.zip");
    {
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("../escape.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"bad").unwrap();
        writer
            .start_file("inside.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"good").unwrap();
        writer.finish().unwrap();
    }
    let remote = window.remote.clone();
    window.handle.send(SftpCommand::Upload {
        paths: vec![zip_path],
        to: remote.clone(),
    });
    wait_finished(&window, 60);
    window.handle.send(SftpCommand::ClearFinished);
    wait_for(&window.handle, 10, "an empty queue", |snapshot| {
        snapshot.queue.is_empty()
    });
    let mut archives = vec!["evil.tar"];
    if tools.unzip {
        archives.push("evil.zip");
    }
    for archive in archives {
        let mut inner = below(&window, "dest");
        inner.parts.push("in".to_owned());
        window.handle.send(SftpCommand::Extract {
            side: Side::Remote,
            folder: remote.clone(),
            names: vec![archive.to_owned()],
            into: Some(inner),
        });
        // The tools refuse the member; the row may end Done or Failed.
        let name = format!("Extract {archive}");
        let snapshot = wait_for(&window.handle, 60, "the extract to end", |snapshot| {
            snapshot.queue.iter().any(|row| {
                row.name.starts_with(&name)
                    && matches!(row.state, RowState::Done | RowState::Failed)
            })
        });
        let row = snapshot
            .queue
            .iter()
            .find(|row| row.name.starts_with(&name))
            .unwrap();
        println!("{archive}: {:?} {} · {}", row.state, row.name, row.note);
        let outside = remote_shell(&format!(
            "ls -A {root}/dest; test -e {root}/escape.txt && echo ESCAPED || true"
        ));
        assert!(
            !outside.contains("escape.txt") && !outside.contains("ESCAPED"),
            "{archive} wrote outside the destination: {outside}"
        );
    }
}

/// Waits until a pane shows a folder whose names pass a check.
///
/// @param window the window.
/// @param local true for the local pane.
/// @param folder the folder.
/// @param what what is waited for, for the failure message.
/// @param check the check on the names of the listing.
/// @return the snapshot that passed.
fn wait_listed(
    window: &Window,
    local: bool,
    folder: &Folder,
    what: &str,
    check: impl Fn(&[&str]) -> bool,
) -> SftpSnapshot {
    wait_for(&window.handle, 20, what, |snapshot| {
        snapshot
            .pane(local)
            .listing
            .as_ref()
            .is_some_and(|listing| {
                let names: Vec<&str> = listing
                    .entries
                    .iter()
                    .map(|entry| entry.name.as_str())
                    .collect();
                listing.folder == *folder && check(&names)
            })
    })
}

/// Runs archive jobs and checks that the pane is listed again after each (docs/spec.md,
/// Milestone 12, "When a job ends"): a compress selects the new archive; Extract here, Extract
/// to… a new subfolder, and several archives into the pane's folder or a new subfolder show the
/// new folders.
///
/// @param window the window.
/// @param side the pane.
/// @param folder the folder the pane shows; it holds the folders site and other.
/// @param remove deletes an entry of the folder by name.
/// @param copy copies an archive of the folder to a new name.
fn check_refreshes(
    window: &mut Window,
    side: Side,
    folder: &Folder,
    remove: &dyn Fn(&str),
    copy: &dyn Fn(&str, &str),
) {
    let local = side == Side::Local;
    let below_shown = |name: &str| {
        let mut inner = folder.clone();
        inner.parts.push(name.to_owned());
        inner
    };
    window.handle.send(SftpCommand::List {
        local,
        folder: folder.clone(),
        kind: ListKind::Open,
    });
    wait_listed(window, local, folder, "the test folder", |names| {
        names.contains(&"site") && names.contains(&"other")
    });
    for (name, archive) in [("site", "site.tar.gz"), ("other", "other.tar.gz")] {
        run_done(
            window,
            SftpCommand::Compress {
                side,
                folder: folder.clone(),
                names: vec![name.to_owned()],
                archive: archive.to_owned(),
            },
            60,
        );
        let snapshot = wait_listed(window, local, folder, "the new archive", |names| {
            names.contains(&archive)
        });
        let listing = snapshot.pane(local).listing.clone().unwrap();
        assert_eq!(
            listing.select.as_deref(),
            Some(archive),
            "the archive is selected"
        );
    }
    remove("other");
    copy("site.tar.gz", "a.tar.gz");
    copy("site.tar.gz", "b.tar.gz");
    window.handle.send(SftpCommand::List {
        local,
        folder: folder.clone(),
        kind: ListKind::Refresh,
    });
    wait_listed(window, local, folder, "the copies", |names| {
        !names.contains(&"other") && names.contains(&"b.tar.gz")
    });

    run_done(
        window,
        SftpCommand::Extract {
            side,
            folder: folder.clone(),
            names: vec!["other.tar.gz".to_owned()],
            into: None,
        },
        60,
    );
    wait_listed(window, local, folder, "other after Extract here", |names| {
        names.contains(&"other")
    });
    // Extract to… a new subfolder, as the dialog starts for one archive.
    run_done(
        window,
        SftpCommand::Extract {
            side,
            folder: folder.clone(),
            names: vec!["site.tar.gz".to_owned()],
            into: Some(below_shown("one")),
        },
        60,
    );
    wait_listed(window, local, folder, "one after Extract to…", |names| {
        names.contains(&"one")
    });
    // Several archives into the pane's folder, as the dialog starts for them.
    window.handle.send(SftpCommand::Extract {
        side,
        folder: folder.clone(),
        names: vec!["a.tar.gz".to_owned(), "b.tar.gz".to_owned()],
        into: Some(folder.clone()),
    });
    wait_finished(window, 60);
    window.handle.send(SftpCommand::ClearFinished);
    wait_listed(
        window,
        local,
        folder,
        "a and b after Extract to…",
        |names| names.contains(&"a") && names.contains(&"b"),
    );
    // Several archives into a new subfolder.
    window.handle.send(SftpCommand::Extract {
        side,
        folder: folder.clone(),
        names: vec!["a.tar.gz".to_owned(), "b.tar.gz".to_owned()],
        into: Some(below_shown("many")),
    });
    wait_finished(window, 60);
    window.handle.send(SftpCommand::ClearFinished);
    wait_listed(window, local, folder, "many after Extract to…", |names| {
        names.contains(&"many")
    });
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn the_remote_pane_is_listed_again_after_each_archive_job() {
    let mut window = open_window();
    wait_for(&window.handle, 30, "the tools probe", |snapshot| {
        snapshot.archive_tools != ArchiveTools::Unknown
    });
    let root = quoted(&window);
    remote_shell(&format!(
        "cd {root} && mkdir site other && printf s > site/s.txt && printf o > other/o.txt"
    ));
    let folder = window.remote.clone();
    let remove = |name: &str| {
        remote_shell(&format!("rm -rf -- {root}/{name}"));
    };
    let copy = |from: &str, to: &str| {
        remote_shell(&format!("cp -- {root}/{from} {root}/{to}"));
    };
    check_refreshes(&mut window, Side::Remote, &folder, &remove, &copy);
}

#[test]
#[ignore = "needs ~/.ssh/servers_rsa and the cayhost-buondua server"]
fn the_local_pane_is_listed_again_after_each_archive_job() {
    let mut window = open_window();
    let root = window.local.clone();
    for (name, file) in [("site", "s.txt"), ("other", "o.txt")] {
        std::fs::create_dir_all(root.join(name)).unwrap();
        std::fs::write(root.join(name).join(file), name).unwrap();
    }
    let folder = Folder::from_local_path(&root).unwrap();
    let remove = |name: &str| std::fs::remove_dir_all(root.join(name)).unwrap();
    let copy = |from: &str, to: &str| {
        std::fs::copy(root.join(from), root.join(to)).unwrap();
    };
    check_refreshes(&mut window, Side::Local, &folder, &remove, &copy);
}
