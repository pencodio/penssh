//! Unit tests of the copy of the `penssh` command, in temp folders.

use super::{
    APP_NOTE, ASKPASS, AppNote, COPY_COMMAND, CopyOutcome, CopySources, SOURCE_COMMAND, install,
    read_app_note, remove,
};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime};

/// A temp folder with an app folder (`penssh.exe`, `penssh-cli.exe`, `penssh-askpass.exe`) and a
/// copy folder that does not exist yet; removed on drop.
struct Setup {
    root: PathBuf,
    app_exe: PathBuf,
    sources: CopySources,
    folder: PathBuf,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn setup() -> Setup {
    let root = std::env::temp_dir().join(format!(
        "penssh-test-command-copy-{}",
        crate::profiles::new_id(&[])
    ));
    let app_folder = root.join("PenSSH");
    std::fs::create_dir_all(&app_folder).unwrap();
    let app_exe = app_folder.join("penssh.exe");
    std::fs::write(&app_exe, b"app").unwrap();
    let sources = CopySources::next_to(&app_exe);
    std::fs::write(&sources.command, b"first command").unwrap();
    std::fs::write(&sources.askpass, b"first askpass").unwrap();
    Setup {
        folder: root.join("local").join("penssh").join("cli"),
        root,
        app_exe,
        sources,
    }
}

impl Setup {
    fn install(&self) -> Result<CopyOutcome, String> {
        install(&self.sources, &self.folder, &self.app_exe)
    }

    fn copy(&self) -> PathBuf {
        self.folder.join(COPY_COMMAND)
    }

    /// The names in the copy folder, sorted.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.folder)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

fn modified(file: &Path) -> SystemTime {
    std::fs::metadata(file).unwrap().modified().unwrap()
}

fn set_modified(file: &Path, time: SystemTime) {
    File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

#[test]
fn install_makes_both_copies_and_the_note_then_leaves_them_alone() {
    let setup = setup();
    assert_eq!(setup.install(), Ok(CopyOutcome::Copied));
    assert_eq!(std::fs::read(setup.copy()).unwrap(), b"first command");
    assert_eq!(
        std::fs::read(setup.folder.join(ASKPASS)).unwrap(),
        b"first askpass"
    );
    assert_eq!(
        std::fs::read_to_string(setup.folder.join(APP_NOTE)).unwrap(),
        format!("{}\r\n", setup.app_exe.display())
    );
    assert_eq!(
        read_app_note(&setup.copy()),
        AppNote::Found(setup.app_exe.clone())
    );
    assert_eq!(modified(&setup.copy()), modified(&setup.sources.command));

    // Nothing is written the second time.
    let before = [
        modified(&setup.copy()),
        modified(&setup.folder.join(ASKPASS)),
        modified(&setup.folder.join(APP_NOTE)),
    ];
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(setup.install(), Ok(CopyOutcome::Unchanged));
    let after = [
        modified(&setup.copy()),
        modified(&setup.folder.join(ASKPASS)),
        modified(&setup.folder.join(APP_NOTE)),
    ];
    assert_eq!(before, after);
    assert_eq!(setup.names(), [APP_NOTE, ASKPASS, COPY_COMMAND]);
}

#[test]
fn the_same_bytes_under_another_time_count_as_current_and_other_bytes_are_copied() {
    let setup = setup();
    setup.install().unwrap();
    let later = SystemTime::now() + Duration::from_secs(60);
    set_modified(&setup.sources.command, later);
    assert_eq!(setup.install(), Ok(CopyOutcome::Unchanged));
    assert_eq!(
        modified(&setup.copy()),
        later,
        "the copy gets the source's time"
    );

    // Same size, other bytes.
    std::fs::write(&setup.sources.command, b"other command").unwrap();
    set_modified(&setup.sources.command, later);
    set_modified(&setup.copy(), later + Duration::from_secs(5));
    assert_eq!(setup.install(), Ok(CopyOutcome::Copied));
    assert_eq!(std::fs::read(setup.copy()).unwrap(), b"other command");
    assert_eq!(setup.names(), [APP_NOTE, ASKPASS, COPY_COMMAND]);
}

/// Windows' `cmd.exe`, a real program to stand in for a running copy.
fn cmd_exe() -> PathBuf {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(system_root).join("System32").join("cmd.exe")
}

/// A running copy: `cmd.exe` waiting on an open stdin, as a `penssh ssh` in a terminal would.
struct Running(Child);

impl Running {
    fn start(program: &Path) -> Running {
        let child = Command::new(program)
            .args(["/d", "/q"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Running(child)
    }

    fn stop(mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_copy_in_use_is_renamed_and_its_old_file_goes_at_the_next_install() {
    let setup = setup();
    std::fs::copy(cmd_exe(), &setup.sources.command).unwrap();
    setup.install().unwrap();
    let running = Running::start(&setup.copy());
    std::fs::write(&setup.sources.command, b"updated command").unwrap();
    assert_eq!(setup.install(), Ok(CopyOutcome::ReplacedInUse));
    assert_eq!(std::fs::read(setup.copy()).unwrap(), b"updated command");
    let old = setup.folder.join("penssh.exe.old");
    assert!(old.is_file());
    // Still running: it stays.
    assert_eq!(setup.install(), Ok(CopyOutcome::Unchanged));
    assert!(old.is_file());
    running.stop();
    assert_eq!(setup.install(), Ok(CopyOutcome::Unchanged));
    assert!(!old.exists());
    assert_eq!(setup.names(), [APP_NOTE, ASKPASS, COPY_COMMAND]);
}

#[test]
fn a_missing_source_is_named_and_nothing_changes() {
    let setup = setup();
    setup.install().unwrap();
    std::fs::write(&setup.sources.command, b"newer command").unwrap();
    std::fs::remove_file(&setup.sources.askpass).unwrap();
    assert_eq!(
        setup.install(),
        Err("penssh-askpass.exe is missing next to penssh.exe".to_owned())
    );
    assert_eq!(std::fs::read(setup.copy()).unwrap(), b"first command");
    std::fs::remove_file(&setup.sources.command).unwrap();
    assert_eq!(
        setup.install(),
        Err(format!("{SOURCE_COMMAND} is missing next to penssh.exe"))
    );
    assert_eq!(setup.names(), [APP_NOTE, ASKPASS, COPY_COMMAND]);

    // Into a folder that does not exist yet: it is not made.
    let empty = setup.root.join("other");
    assert!(install(&setup.sources, &empty, &setup.app_exe).is_err());
    assert!(!empty.exists());
}

#[test]
fn remove_takes_everything_away_and_renames_a_running_copy() {
    let setup = setup();
    setup.install().unwrap();
    std::fs::write(setup.folder.join("penssh.exe.new"), b"left over").unwrap();
    assert_eq!(remove(&setup.folder), Ok(()));
    assert!(!setup.folder.exists());
    // Nothing to remove.
    assert_eq!(remove(&setup.folder), Ok(()));

    std::fs::copy(cmd_exe(), &setup.sources.command).unwrap();
    setup.install().unwrap();
    let running = Running::start(&setup.copy());
    assert_eq!(remove(&setup.folder), Ok(()));
    assert!(!setup.copy().exists(), "terminals no longer find it");
    assert_eq!(setup.names(), ["penssh.exe.old"]);
    running.stop();
    assert_eq!(remove(&setup.folder), Ok(()));
    assert!(!setup.folder.exists());
}

#[test]
fn the_note_names_an_app_only_when_it_is_a_full_path_to_another_penssh_exe() {
    let setup = setup();
    std::fs::create_dir_all(&setup.folder).unwrap();
    let copy = setup.copy();
    std::fs::write(&copy, b"copy").unwrap();
    let note = setup.folder.join(APP_NOTE);
    let with_note = |text: &str| {
        std::fs::write(&note, text).unwrap();
        read_app_note(&copy)
    };

    assert_eq!(read_app_note(&copy), AppNote::NoNote);
    assert_eq!(
        with_note(&format!("{}\r\n", setup.app_exe.display())),
        AppNote::Found(setup.app_exe.clone())
    );
    // Any case of the file name, no line end.
    let upper = setup.app_exe.with_file_name("PENSSH.EXE");
    assert_eq!(
        with_note(&upper.display().to_string()),
        AppNote::Found(upper)
    );
    assert_eq!(with_note(""), AppNote::NoNote);
    assert_eq!(with_note("\r\n"), AppNote::NoNote);
    assert_eq!(with_note("PenSSH\\penssh.exe\r\n"), AppNote::NoNote);
    assert_eq!(
        with_note(&format!("{}\r\n", setup.sources.command.display())),
        AppNote::NoNote
    );
    assert_eq!(
        with_note(&format!("{}\r\n", copy.display())),
        AppNote::NoNote
    );
    let gone = setup.root.join("Moved").join("penssh.exe");
    assert_eq!(
        with_note(&format!("{}\r\n", gone.display())),
        AppNote::Gone(gone)
    );
}
