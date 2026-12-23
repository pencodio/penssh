//! PenSSH updating itself for real on this PC (docs/spec.md, Milestone 19, "Tests"): two real
//! `penssh.exe`, a server on 127.0.0.1 in place of GitHub, the real restart, watch and undo.
//!
//! Run it with `scripts/test-update.ps1`, which builds both versions. It opens windows. Every
//! PenSSH it starts has its own folders under `target\tmp`, pipes and mutexes, which is checked
//! before the first one starts, and only processes whose exe is in those folders are ended.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "the helpers of a test stop it on the first failure"
)]

use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use penssh_core::other_programs::command_copy;
use penssh_core::other_programs::control::{ControlAnswer, ControlRequest, ask_blocking};
use penssh_core::other_programs::process::image_path_of;
use penssh_core::pipe_names::{TEST_PIPE_SUFFIX_VARIABLE, control_pipe_for, current_user};
use penssh_core::update::FILES;
use penssh_core::update::local_test::{ISOLATION_ARGUMENT, SERVER_VARIABLE};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    TerminateProcess, WaitForSingleObject,
};

const NEW_VERSION: &str = "99.0.0";
const OWN_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Where `scripts/test-update.ps1` put the exes of both versions, in `old` and `new`.
const EXES_VARIABLE: &str = "PENSSH_UPDATE_TEST_EXES";
const DETACHED_PROCESS: u32 = 0x0000_0008;
const START_LIMIT: Duration = Duration::from_secs(90);
/// Up to 10 s for the pipe, 10 s after the exit, and the start of the old version.
const UPDATE_LIMIT: Duration = Duration::from_secs(90);

type ReleaseFiles = Vec<(&'static str, Vec<u8>)>;

/// What a release holds under the seven names. Only `penssh.exe` runs in this test.
fn release_files(age: &str, penssh_exe: &[u8]) -> ReleaseFiles {
    FILES
        .iter()
        .map(|name| match *name {
            "penssh.exe" => (*name, penssh_exe.to_vec()),
            _ => (*name, format!("{age} {name}").into_bytes()),
        })
        .collect()
}

fn zip_of(files: &ReleaseFiles) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_level(Some(1));
    for (name, bytes) in files {
        let path = format!("penssh-{NEW_VERSION}-windows-x64/{name}");
        writer.start_file(path, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// GitHub as the updater sees it: the answer about the latest release, the redirect and the zip.
struct Server {
    port: u16,
    closing: Arc<AtomicBool>,
}

impl Server {
    fn start(zip: Arc<[u8]>, digest: String) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let closing = Arc::new(AtomicBool::new(false));
        let is_closing = closing.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if is_closing.load(Ordering::SeqCst) {
                    return;
                }
                // A client that goes away in the middle is the business of the updater.
                let _ = stream.and_then(|stream| answer(stream, &zip, &digest));
            }
        });
        Server { port, closing }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn answer(mut stream: TcpStream, zip: &[u8], digest: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let request = lines.next().transpose()?.unwrap_or_default();
    for line in lines {
        if line?.is_empty() {
            break;
        }
    }
    let name = format!("penssh-{NEW_VERSION}-windows-x64.zip");
    let zip_path = format!("/pencodio/penssh/releases/download/v{NEW_VERSION}/{name}");
    let path = request.split(' ').nth(1).unwrap_or_default();
    let (status, header, body) = if path == "/repos/pencodio/penssh/releases/latest" {
        let release = serde_json::json!({
            "tag_name": format!("v{NEW_VERSION}"),
            "draft": false,
            "prerelease": false,
            "assets": [{
                "name": name,
                "browser_download_url": format!("https://github.com{zip_path}"),
                "size": zip.len(),
                "digest": format!("sha256:{digest}"),
            }],
        });
        ("200 OK", "", release.to_string().into_bytes())
    } else if path == zip_path {
        let to = "Location: https://release-assets.githubusercontent.com/zip?sig=a%2Fb\r\n";
        ("302 Found", to, Vec::new())
    } else if path == "/zip?sig=a%2Fb" {
        ("200 OK", "", zip.to_vec())
    } else {
        ("404 Not Found", "", Vec::new())
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{header}Connection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

/// One user with one installed PenSSH of the old version, apart from everything else on this PC.
struct Pc {
    name: &'static str,
    root: PathBuf,
    suffix: String,
    server: Server,
    old_files: ReleaseFiles,
}

impl Pc {
    fn new(name: &'static str, old_exe: &[u8], server: Server) -> Pc {
        let suffix = penssh_core::profiles::new_id(&[]);
        let root = test_root().join(format!("update-test-{name}-{suffix}"));
        for folder in ["app/LICENSES", "home/.ssh", "roaming", "local", "temp"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let old_files = release_files("old", old_exe);
        for (file, bytes) in &old_files {
            std::fs::write(root.join("app").join(file), bytes).unwrap();
        }
        let pc = Pc {
            name,
            root,
            suffix,
            server,
            old_files,
        };
        pc.refuse_without_isolation();
        pc
    }

    fn exe(&self) -> PathBuf {
        self.root.join("app").join("penssh.exe")
    }

    fn command_of(&self, exe: &Path) -> Command {
        let mut command = Command::new(exe);
        command
            .current_dir(self.root.join("app"))
            .env("USERPROFILE", self.root.join("home"))
            .env("APPDATA", self.root.join("roaming"))
            .env("LOCALAPPDATA", self.root.join("local"))
            .env("TEMP", self.root.join("temp"))
            .env("TMP", self.root.join("temp"))
            .env(TEST_PIPE_SUFFIX_VARIABLE, &self.suffix)
            .env(
                SERVER_VARIABLE,
                format!("http://127.0.0.1:{}", self.server.port),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS);
        command
    }

    /// Stops the test unless every name and folder of this PenSSH is its own.
    fn refuse_without_isolation(&self) {
        // A build without the feature would start a window at the question below, and a release
        // build would do so with the pipes of the user's PenSSH.
        assert!(
            has_the_feature(&std::fs::read(self.exe()).unwrap()),
            "penssh.exe is not a build for this test"
        );
        let mut asking = self
            .command_of(&self.exe())
            .arg(ISOLATION_ARGUMENT)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let ended = wait_until(Duration::from_secs(30), || {
            asking.try_wait().unwrap().is_some()
        });
        if !ended {
            asking.kill().unwrap();
            panic!("penssh.exe did not say what it shares");
        }
        let output = asking.wait_with_output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let root = self.root.display().to_string();
        let own_ending = format!("-{}", self.suffix);
        let (mut folders, mut names) = (0, 0);
        for line in text.lines() {
            let (kind, value) = line.split_once(' ').unwrap();
            match kind {
                "folder" => {
                    assert!(value.starts_with(&root), "not isolated: {line}");
                    folders += 1;
                }
                "name" => {
                    assert!(value.ends_with(&own_ending), "not isolated: {line}");
                    names += 1;
                }
                "port" => assert_eq!(value, self.server.port.to_string(), "{line}"),
                "version" => assert_eq!(value, OWN_VERSION, "{line}"),
                _ => panic!("unknown: {line}"),
            }
        }
        assert_eq!((folders, names), (4, 5), "{text}");
    }

    fn start(&self) -> Child {
        self.command_of(&self.exe()).spawn().unwrap()
    }

    /// The version and process id of the PenSSH that has the control pipe.
    fn who_answers(&self) -> Option<(String, u32)> {
        let pipe = control_pipe_for(&current_user(), Some(&self.suffix));
        match ask_blocking(&pipe, &ControlRequest::Status, Duration::from_secs(2)) {
            Ok(ControlAnswer::Status(status)) => Some((status.version, status.pid)),
            _ => None,
        }
    }

    fn wait_for_answer(&self, version: &str, not_from: u32) -> u32 {
        let mut found = 0;
        self.wait(
            "an answer on the control pipe",
            UPDATE_LIMIT,
            || match self.who_answers() {
                Some((answering, pid)) if answering == version && pid != not_from => {
                    found = pid;
                    true
                }
                _ => false,
            },
        );
        found
    }

    fn wait(&self, what: &str, limit: Duration, done: impl FnMut() -> bool) {
        assert!(
            wait_until(limit, done),
            "{}: timed out waiting for {what}; files {:?}; note {:?}; running {:?}; log\n{}",
            self.name,
            self.file_names(),
            std::fs::read_to_string(self.note()),
            self.processes(),
            self.log()
        );
    }

    fn note(&self) -> PathBuf {
        self.root.join(r"local\penssh\update\pending.json")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root.join(r"local\penssh\update-test.log")).unwrap_or_default()
    }

    /// When a PenSSH of the version first wrote a line with the text, in milliseconds since 1970.
    fn logged_at(&self, version: &str, text: &str) -> Option<i64> {
        self.log().lines().find_map(|line| {
            let mut parts = line.splitn(4, '\t');
            let at = parts.next()?.parse().ok()?;
            let _pid = parts.next()?;
            (parts.next()? == version && parts.next()?.contains(text)).then_some(at)
        })
    }

    fn file_names(&self) -> Vec<String> {
        let app = self.root.join("app");
        let mut names = Vec::new();
        for folder in ["", "LICENSES/"] {
            for entry in std::fs::read_dir(app.join(folder)).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                if name != "LICENSES" {
                    names.push(format!("{folder}{name}"));
                }
            }
        }
        names.sort();
        names
    }

    fn has_exactly(&self, files: &ReleaseFiles) -> bool {
        let mut names: Vec<&str> = files.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        self.file_names() == names
            && files.iter().all(|(name, bytes)| {
                std::fs::read(self.root.join("app").join(name)).is_ok_and(|found| found == *bytes)
            })
    }

    fn processes(&self) -> Vec<(u32, String)> {
        let root = self.root.display().to_string().to_lowercase();
        process_ids()
            .into_iter()
            .filter_map(|pid| Some((pid, image_path_of(pid)?)))
            .filter(|(_, image)| image.to_lowercase().starts_with(&root))
            .collect()
    }

    fn end_processes(&self) {
        // An old PenSSH that watches would start another one, so look until none is left.
        let begun = Instant::now();
        while !self.processes().is_empty() && begun.elapsed() < Duration::from_secs(20) {
            for (pid, image) in self.processes() {
                end_process(pid, &image);
            }
        }
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.end_processes();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn test_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(r"..\..\target\tmp");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap().display().to_string();
    // Not every program knows the \\?\ form.
    PathBuf::from(root.strip_prefix(r"\\?\").unwrap_or(&root))
}

fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let begun = Instant::now();
    while !done() {
        if begun.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

fn has_the_feature(exe: &[u8]) -> bool {
    exe.windows(SERVER_VARIABLE.len())
        .any(|part| part == SERVER_VARIABLE.as_bytes())
}

fn process_ids() -> Vec<u32> {
    // SAFETY: a plain call; the returned handle is owned below.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    assert_ne!(raw, INVALID_HANDLE_VALUE);
    // SAFETY: `raw` is a valid handle that nothing else owns.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap(),
        ..PROCESSENTRY32W::default()
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot is open and `entry` has its size set.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &raw mut entry) } != 0;
    while more {
        found.push(entry.th32ProcessID);
        // SAFETY: the snapshot is open and `entry` has its size set.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &raw mut entry) } != 0;
    }
    found
}

/// Ends a process if it still runs that exe.
fn end_process(pid: u32, image: &str) {
    let rights = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    // SAFETY: a plain call; the returned handle is owned below.
    let raw = unsafe { OpenProcess(rights, 0, pid) };
    if raw.is_null() {
        return;
    }
    // SAFETY: `raw` is a valid handle that nothing else owns.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    // While the handle is open, Windows gives the process id to no other process.
    if image_path_of(pid).as_deref() != Some(image) {
        return;
    }
    // SAFETY: the handle is open and has the right to terminate.
    unsafe { TerminateProcess(process.as_raw_handle(), 1) };
    // SAFETY: the handle is open and has the right to wait.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 5_000) };
}

struct Exes {
    old: Vec<u8>,
    new: Vec<u8>,
    command: Vec<u8>,
    ends_at_once: Vec<u8>,
}

fn sha256_of(zip: &[u8]) -> String {
    Sha256::digest(zip)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn good_update(exes: &Exes, zip: Arc<[u8]>, new_files: &ReleaseFiles) {
    let digest = sha256_of(&zip);
    let pc = Pc::new("good", &exes.old, Server::start(zip, digest));
    let mut old = pc.start();
    let new_pid = pc.wait_for_answer(NEW_VERSION, old.id());
    pc.wait("the banner of the new version", START_LIMIT, || {
        pc.logged_at(NEW_VERSION, "Updated").is_some()
    });
    pc.wait("the end of the old PenSSH", UPDATE_LIMIT, || {
        old.try_wait().unwrap().is_some()
    });
    assert!(old.wait().unwrap().success(), "{}", pc.log());
    pc.wait("the clean-up", UPDATE_LIMIT, || {
        pc.has_exactly(new_files) && !pc.note().exists()
    });
    assert_eq!(pc.who_answers(), Some((NEW_VERSION.to_owned(), new_pid)));
    assert_eq!(pc.processes().len(), 1, "one PenSSH is left");
    let clicked = pc.logged_at(OWN_VERSION, "restart clicked").unwrap();
    let replaced = pc.logged_at(OWN_VERSION, "installed").unwrap();
    let shown = pc.logged_at(NEW_VERSION, "Updated").unwrap();
    println!(
        "good: {} ms from Restart to the new window, {} of them to replace the files",
        shown - clicked,
        replaced - clicked
    );
}

/// A terminal runs `penssh open` while no PenSSH has the control pipe.
fn command_in_the_gap(exes: &Exes, zip: Arc<[u8]>, new_files: &ReleaseFiles) {
    let digest = sha256_of(&zip);
    let pc = Pc::new("command", &exes.old, Server::start(zip, digest));
    let command_exe = pc.root.join("command").join("penssh.exe");
    std::fs::create_dir(pc.root.join("command")).unwrap();
    std::fs::write(&command_exe, &exes.command).unwrap();
    std::fs::write(
        command_exe.with_file_name(command_copy::APP_NOTE),
        pc.exe().display().to_string(),
    )
    .unwrap();
    let mut old = pc.start();
    pc.wait("the replaced files", START_LIMIT, || {
        pc.logged_at(OWN_VERSION, "restart clicked").is_some()
            && std::fs::read(pc.exe()).is_ok_and(|found| found == exes.new)
    });
    pc.wait("the free control pipe", START_LIMIT, || {
        pc.who_answers().is_none()
    });
    let mut command = pc.command_of(&command_exe).arg("open").spawn().unwrap();
    pc.wait_for_answer(NEW_VERSION, old.id());
    pc.wait("the end of the old PenSSH", UPDATE_LIMIT, || {
        old.try_wait().unwrap().is_some()
    });
    pc.wait("the end of the command", UPDATE_LIMIT, || {
        command.try_wait().unwrap().is_some()
    });
    assert!(command.wait().unwrap().success());
    pc.wait("the clean-up", UPDATE_LIMIT, || {
        pc.has_exactly(new_files) && !pc.note().exists()
    });
    let running = pc.processes();
    assert_eq!(running.len(), 1, "{running:?}\n{}", pc.log());
}

fn new_version_that_ends_at_once(exes: &Exes) {
    let zip: Arc<[u8]> = zip_of(&release_files("new", &exes.ends_at_once)).into();
    let digest = sha256_of(&zip);
    let pc = Pc::new("bad", &exes.old, Server::start(zip, digest));
    let mut first = pc.start();
    let reason = format!("PenSSH {NEW_VERSION} ended with exit code 1.");
    pc.wait("the banner about the undo", UPDATE_LIMIT, || {
        pc.logged_at(OWN_VERSION, &reason).is_some()
    });
    pc.wait_for_answer(OWN_VERSION, first.id());
    pc.wait("the end of the first PenSSH", UPDATE_LIMIT, || {
        first.try_wait().unwrap().is_some()
    });
    pc.wait("the clean-up", UPDATE_LIMIT, || {
        pc.has_exactly(&pc.old_files) && !pc.note().exists()
    });
    assert_eq!(pc.processes().len(), 1, "one PenSSH is left");
}

fn wrong_digest(exes: &Exes, zip: Arc<[u8]>) {
    let pc = Pc::new("digest", &exes.old, Server::start(zip, "0a".repeat(32)));
    let mut only = pc.start();
    pc.wait("the refusal", START_LIMIT, || {
        pc.logged_at(OWN_VERSION, "does not match the SHA-256")
            .is_some()
    });
    assert!(pc.has_exactly(&pc.old_files), "{:?}", pc.file_names());
    assert!(!pc.note().exists());
    let still_answers = Some((OWN_VERSION.to_owned(), only.id()));
    assert_eq!(pc.who_answers(), still_answers);
    assert!(only.try_wait().unwrap().is_none());
}

fn timed(name: &str, case: impl FnOnce()) {
    let begun = Instant::now();
    case();
    println!("{name}: ok after {:.1} s", begun.elapsed().as_secs_f32());
}

#[test]
#[ignore = "opens windows and needs two builds; run scripts/test-update.ps1"]
fn penssh_replaces_itself_and_goes_back_when_the_new_version_does_not_start() {
    let Some(folder) = std::env::var_os(EXES_VARIABLE).map(PathBuf::from) else {
        panic!("run scripts/test-update.ps1, which builds the two versions");
    };
    let read = |name: &str| std::fs::read(folder.join(name)).unwrap();
    let exes = Exes {
        old: read(r"old\penssh.exe"),
        new: read(r"new\penssh.exe"),
        command: read(r"old\penssh-cli.exe"),
        ends_at_once: read(r"new\penssh-askpass.exe"),
    };
    assert!(
        has_the_feature(&exes.new),
        "new\\penssh.exe is another build"
    );
    let new_files = release_files("new", &exes.new);
    let zip: Arc<[u8]> = zip_of(&new_files).into();
    println!("the zip has {} bytes", zip.len());
    std::thread::scope(|cases| {
        cases.spawn(|| timed("good", || good_update(&exes, zip.clone(), &new_files)));
        cases.spawn(|| {
            timed("command", || {
                command_in_the_gap(&exes, zip.clone(), &new_files);
            });
        });
        cases.spawn(|| timed("bad", || new_version_that_ends_at_once(&exes)));
        cases.spawn(|| timed("digest", || wrong_digest(&exes, zip.clone())));
    });
}
