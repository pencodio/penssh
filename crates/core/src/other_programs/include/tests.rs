//! Unit tests of this module.

use super::{
    IncludeAdded, add_include, bytes_with_include, include_lines, included, text_includes,
};
use std::path::{Path, PathBuf};

const HOME: &str = r"C:\Users\dev";
const GENERATED: &str = r"C:\Users\dev\AppData\Local\penssh\ssh_config";

fn includes(text: &str) -> bool {
    text_includes(text, Path::new(GENERATED), Path::new(HOME))
}

#[test]
fn any_spelling_of_the_generated_config_counts() {
    for text in [
        "# PenSSH profiles. Run \"penssh --help\" to learn more.\nInclude \"~/AppData/Local/penssh/ssh_config\"\n",
        "Include ~/AppData/Local/penssh/ssh_config\n",
        "include=C:/Users/DEV/AppData/Local/PenSSH/ssh_config\r\n",
        "Include \"C:\\Users\\dev\\AppData\\Local\\penssh\\ssh_config\"\n",
        "Include config.d/* ../AppData/Local/penssh/./ssh_config\n",
        "\u{feff}Include ~/AppData/Local/penssh/ssh_config\n",
        "Host *\n  Include ~/AppData/Local/penssh/ssh_config\n",
        "Host web\n  User x\nMatch all\nInclude ~/AppData/Local/penssh/ssh_config\n",
    ] {
        assert!(includes(text), "{text}");
    }
}

#[test]
fn an_include_through_wildcards_counts() {
    for text in [
        "Include ~/AppData/Local/penssh/*\n",
        "Include ~/AppData/Local/*/ssh_?onfig\n",
        "Include C:/Users/dev/AppData/Local/penssh/ssh*\n",
    ] {
        assert!(includes(text), "{text}");
    }
    for text in [
        // `*` does not cross a folder.
        "Include ~/AppData/*\n",
        "Include ~/AppData/Local/penssh/ssh_config?\n",
        "Include ~/AppData/Local/other/*\n",
    ] {
        assert!(!includes(text), "{text}");
    }
}

/// A file in memory whose writes or growth can fail.
struct FakeFile {
    bytes: Vec<u8>,
    position: usize,
    /// The next write fails after this many more bytes (once).
    fail_after: Option<usize>,
    /// Growing the file fails (a full disk).
    disk_full: bool,
}

impl std::io::Write for FakeFile {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let mut buffer = buffer;
        if let Some(left) = self.fail_after {
            if left == 0 {
                self.fail_after = None;
                return Err(std::io::Error::other("the device is not ready"));
            }
            buffer = &buffer[..buffer.len().min(left)];
            self.fail_after = Some(left - buffer.len());
        }
        let end = self.position + buffer.len();
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
        }
        self.bytes[self.position..end].copy_from_slice(buffer);
        self.position = end;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for FakeFile {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let std::io::SeekFrom::Start(at) = to else {
            panic!("only seeks from the start");
        };
        self.position = usize::try_from(at).unwrap();
        Ok(at)
    }
}

impl super::Contents for FakeFile {
    fn set_length(&mut self, length: u64) -> std::io::Result<()> {
        let length = usize::try_from(length).unwrap();
        if self.disk_full && length > self.bytes.len() {
            return Err(std::io::Error::other(
                "there is not enough space on the disk",
            ));
        }
        self.bytes.resize(length, 0);
        Ok(())
    }

    fn flush_to_disk(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn fake(old: &[u8]) -> FakeFile {
    FakeFile {
        bytes: old.to_vec(),
        position: 0,
        fail_after: None,
        disk_full: false,
    }
}

#[test]
fn a_change_that_fails_halfway_puts_the_old_text_back() {
    let old = b"Host web\n  User deploy\n";
    let new = with_include(old).unwrap();
    // Written whole.
    let mut file = fake(old);
    super::replace_contents(&mut file, old, &new).unwrap();
    assert_eq!(file.bytes, new);
    // A write error after a few bytes: the old text is back.
    let mut file = fake(old);
    file.fail_after = Some(10);
    let failure = super::replace_contents(&mut file, old, &new).unwrap_err();
    assert!(failure.restored);
    assert_eq!(failure.error.to_string(), "the device is not ready");
    assert_eq!(file.bytes, old);
    // A full disk fails before any byte changes.
    let mut file = fake(old);
    file.disk_full = true;
    let failure = super::replace_contents(&mut file, old, &new).unwrap_err();
    assert!(failure.restored);
    assert_eq!(file.bytes, old);
}

#[test]
fn a_copy_left_by_an_earlier_try_stops_the_change() {
    let home = Home::new();
    std::fs::create_dir_all(home.folder.join(".ssh")).unwrap();
    std::fs::write(home.config(), "Host web\n").unwrap();
    let copy = home.folder.join(".ssh").join("config.penssh-old");
    std::fs::write(&copy, "Host older\n").unwrap();
    assert_eq!(
        home.add(),
        Err("~/.ssh/config could not be changed: ~/.ssh/config.penssh-old is left from an earlier try; check it, then delete it.".to_owned())
    );
    assert_eq!(
        std::fs::read_to_string(home.config()).unwrap(),
        "Host web\n"
    );
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "Host older\n");
    std::fs::remove_file(&copy).unwrap();
    assert_eq!(home.add(), Ok(IncludeAdded::Added));
    assert!(!copy.exists());

    // After a killed write the file may start with the Include already: the copy still
    // stops Add, so it is not taken as set up.
    std::fs::write(&copy, "Host web\n").unwrap();
    assert!(super::old_copy_left(&home.config()));
    assert!(
        home.add()
            .unwrap_err()
            .contains("config.penssh-old is left")
    );
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "Host web\n");
}

#[test]
fn wildcards_written_to_be_slow_finish_at_once() {
    let started = std::time::Instant::now();
    let many_stars = format!("Include ~/{}\n", "*".repeat(100_000));
    assert!(!includes(&many_stars));
    let one_part = format!("Include ~/AppData/Local/penssh/{}\n", "*".repeat(100_000));
    assert!(includes(&one_part));
    let backtracking = format!("Include ~/AppData/Local/penssh/{}b\n", "*a".repeat(30));
    assert!(!includes(&backtracking));
    let long_name = format!("Include ~/AppData/Local/{}*b\n", "*a".repeat(30));
    assert!(!includes(&long_name));
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn a_folder_made_by_someone_else_meanwhile_is_left_alone() {
    let home = Home::new();
    let folder = home.folder.join(".ssh");
    std::fs::create_dir(&folder).unwrap();
    let restricted = std::cell::Cell::new(false);
    super::make_folder(&folder, &|_folder: &Path| {
        restricted.set(true);
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    })
    .unwrap();
    assert!(!restricted.get());
    assert!(folder.is_dir());
}

#[test]
fn a_new_folder_whose_acl_fails_is_removed_again() {
    let home = Home::new();
    let folder = home.folder.join(".ssh");
    let failed = super::make_folder(&folder, &|_folder: &Path| {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    });
    assert!(failed.is_err());
    assert!(!folder.exists());
    // The next try makes it and sets its ACL.
    let restricted = std::cell::Cell::new(false);
    super::make_folder(&folder, &|_folder: &Path| {
        restricted.set(true);
        Ok(())
    })
    .unwrap();
    assert!(folder.is_dir());
    assert!(restricted.get());
}

#[test]
fn other_files_comments_and_host_blocks_do_not_count() {
    for text in [
        "",
        "# Include ~/AppData/Local/penssh/ssh_config\n",
        "Include ~/AppData/Local/penssh/ssh_config.old\n",
        "Host web-01\n  Include ~/AppData/Local/penssh/ssh_config\n",
        "Match host web\n  Include ~/AppData/Local/penssh/ssh_config\n",
        "IncludeX ~/AppData/Local/penssh/ssh_config\n",
    ] {
        assert!(!includes(text), "{text}");
    }
}

#[test]
fn a_missing_file_is_not_included() {
    let folder = std::env::temp_dir().join(format!(
        "penssh-test-include-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(folder.join(".ssh")).unwrap();
    let generated = folder
        .join("AppData")
        .join("Local")
        .join("penssh")
        .join("ssh_config");
    assert_eq!(included(&generated, &folder), Some(false));
    std::fs::write(
        folder.join(".ssh").join("config"),
        "Include \"~/AppData/Local/penssh/ssh_config\"\n",
    )
    .unwrap();
    assert_eq!(included(&generated, &folder), Some(true));
    let _ = std::fs::remove_dir_all(folder);
}

const LINES_LF: &str = "# PenSSH profiles. Run \"penssh --help\" to learn more.\nInclude \"~/AppData/Local/penssh/ssh_config\"\n";
const LINES_CRLF: &str = "# PenSSH profiles. Run \"penssh --help\" to learn more.\r\nInclude \"~/AppData/Local/penssh/ssh_config\"\r\n";

fn lines() -> [String; 2] {
    include_lines(Path::new(GENERATED), Path::new(HOME)).unwrap()
}

fn with_include(old: &[u8]) -> Option<Vec<u8>> {
    bytes_with_include(old, &lines(), Path::new(GENERATED), Path::new(HOME)).unwrap()
}

/// A temporary user folder with the generated config's path under it.
struct Home {
    folder: PathBuf,
}

impl Home {
    fn new() -> Home {
        let folder = std::env::temp_dir().join(format!(
            "penssh-test-include-add-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&folder).unwrap();
        Home { folder }
    }

    fn config(&self) -> PathBuf {
        self.folder.join(".ssh").join("config")
    }

    fn generated(&self) -> PathBuf {
        self.folder
            .join("AppData")
            .join("Local")
            .join("penssh")
            .join("ssh_config")
    }

    fn add(&self) -> Result<IncludeAdded, String> {
        add_include(&self.config(), &self.generated(), &self.folder)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // Also removes read-only files.
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn the_two_lines_are_the_spec_text() {
    assert_eq!(
        lines(),
        [
            "# PenSSH profiles. Run \"penssh --help\" to learn more.".to_owned(),
            "Include \"~/AppData/Local/penssh/ssh_config\"".to_owned(),
        ]
    );
    // Outside the user folder the full path is written, with `/`.
    let elsewhere = include_lines(Path::new(r"D:\Data\penssh\ssh_config"), Path::new(HOME));
    assert_eq!(
        elsewhere.unwrap()[1],
        "Include \"D:/Data/penssh/ssh_config\""
    );
    // ssh would read these as a pattern.
    let pattern = include_lines(
        Path::new(r"C:\Users\dev\[x]\penssh\ssh_config"),
        Path::new(HOME),
    );
    assert!(pattern.unwrap_err().contains("reads as a pattern"));
}

#[test]
fn the_lines_go_first_and_nothing_else_changes() {
    // An empty file gets the two lines only.
    assert_eq!(with_include(b"").unwrap(), LINES_LF.as_bytes());
    // `\n` files.
    let old = b"Host web\n  User deploy\n";
    let mut expected = LINES_LF.as_bytes().to_vec();
    expected.extend_from_slice(old);
    assert_eq!(with_include(old).unwrap(), expected);
    // `\r\n` files, and bytes that are not UTF-8 stay as they are.
    let old = b"Host caf\xe9\r\n  User deploy\r\n\n";
    let mut expected = LINES_CRLF.as_bytes().to_vec();
    expected.extend_from_slice(old);
    assert_eq!(with_include(old).unwrap(), expected);
    // A file without a line end.
    let old = b"Host web";
    let mut expected = LINES_LF.as_bytes().to_vec();
    expected.extend_from_slice(old);
    assert_eq!(with_include(old).unwrap(), expected);
    // The UTF-8 BOM stays first.
    let old = b"\xef\xbb\xbfHost web\r\n";
    let mut expected = b"\xef\xbb\xbf".to_vec();
    expected.extend_from_slice(LINES_CRLF.as_bytes());
    expected.extend_from_slice(b"Host web\r\n");
    assert_eq!(with_include(old).unwrap(), expected);
}

#[test]
fn an_include_in_another_spelling_writes_nothing() {
    assert_eq!(
        with_include(b"Host web\n  User x\n\nMatch all\ninclude C:/USERS/dev/AppData/Local/penssh/ssh_config\n"),
        None
    );
    // Inside a Host block it does not count, so the lines are added.
    assert!(with_include(b"Host web\n  Include ~/AppData/Local/penssh/ssh_config\n").is_some());
}

#[test]
fn a_utf16_file_is_refused() {
    let refused = bytes_with_include(
        b"\xff\xfeH\0o\0",
        &lines(),
        Path::new(GENERATED),
        Path::new(HOME),
    );
    assert_eq!(
        refused.unwrap_err(),
        "the file is saved as UTF-16, which ssh does not read"
    );
}

#[test]
fn a_missing_file_and_folder_are_made_for_this_account_only() {
    let home = Home::new();
    // Everyone may write in the user folder, so a folder made there would inherit that.
    crate::agent::security::open_folder_to_everyone(&home.folder).unwrap();
    assert_eq!(home.add(), Ok(IncludeAdded::Created));
    assert_eq!(std::fs::read_to_string(home.config()).unwrap(), LINES_LF);
    assert!(!crate::agent::security::file_readable_by_others(&home.config()).unwrap());
    // A file made later in the new folder inherits its ACL.
    let later = home.folder.join(".ssh").join("known_hosts");
    std::fs::write(&later, "x").unwrap();
    assert!(!crate::agent::security::file_readable_by_others(&later).unwrap());
    assert_eq!(included(&home.generated(), &home.folder), Some(true));
    // A second Add writes nothing.
    assert_eq!(home.add(), Ok(IncludeAdded::AlreadyThere));
    assert_eq!(std::fs::read_to_string(home.config()).unwrap(), LINES_LF);
}

#[test]
fn an_existing_file_is_changed_in_place_and_keeps_its_acl() {
    let home = Home::new();
    std::fs::create_dir_all(home.folder.join(".ssh")).unwrap();
    std::fs::write(home.config(), "Host web\r\n  User deploy\r\n").unwrap();
    // A loose ACL is the user's choice: PenSSH writes in place and keeps it.
    crate::agent::security::open_file_to_everyone(&home.config()).unwrap();
    assert_eq!(home.add(), Ok(IncludeAdded::Added));
    assert_eq!(
        std::fs::read_to_string(home.config()).unwrap(),
        format!("{LINES_CRLF}Host web\r\n  User deploy\r\n")
    );
    assert!(crate::agent::security::file_readable_by_others(&home.config()).unwrap());
    // No temporary file is left next to it.
    let names: Vec<String> = std::fs::read_dir(home.folder.join(".ssh"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["config"]);
}

#[test]
fn a_read_only_file_is_left_alone_with_its_reason() {
    let home = Home::new();
    std::fs::create_dir_all(home.folder.join(".ssh")).unwrap();
    std::fs::write(home.config(), "Host web\n").unwrap();
    let mut permissions = std::fs::metadata(home.config()).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(home.config(), permissions).unwrap();
    assert_eq!(
        home.add(),
        Err("~/.ssh/config could not be changed: the file is read-only.".to_owned())
    );
    assert_eq!(
        std::fs::read_to_string(home.config()).unwrap(),
        "Host web\n"
    );
}

#[test]
fn a_file_another_program_writes_waits_for_it_or_says_so() {
    use std::os::windows::fs::OpenOptionsExt;

    let home = Home::new();
    std::fs::create_dir_all(home.folder.join(".ssh")).unwrap();
    std::fs::write(home.config(), "Host web\n").unwrap();
    // Held open for writing with no sharing the whole time: PenSSH gives up.
    let held = std::fs::OpenOptions::new()
        .write(true)
        .share_mode(0)
        .open(home.config())
        .unwrap();
    assert_eq!(
        home.add(),
        Err("~/.ssh/config could not be changed: another program is writing it; try again in a moment.".to_owned())
    );
    // Let go while PenSSH waits: it goes on.
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        drop(held);
    });
    assert_eq!(home.add(), Ok(IncludeAdded::Added));
    release.join().unwrap();
    assert_eq!(
        std::fs::read_to_string(home.config()).unwrap(),
        format!("{LINES_LF}Host web\n")
    );
}
