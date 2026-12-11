//! Whether `~/.ssh/config` includes PenSSH's generated ssh config (docs/spec.md, Milestone 11,
//! "Add to ~/.ssh/config"): an `Include` line whose path is the generated config, in any
//! spelling (quoted or not, `~` or the full path, `/` or `\`, any case), that applies to every
//! host (outside a `Host` or `Match` block, or in `Host *` / `Match all`). `penssh status`
//! shows it; Settings › Other programs shows it and adds the two lines ([`add_include`]).

use std::path::{Path, PathBuf};

/// Reads `~/.ssh/config` and tells whether it includes the generated config.
///
/// @param generated the generated config's full path.
/// @param home the user folder.
/// @return true or false (false also when the file is missing), or None when it cannot be read.
pub fn included(generated: &Path, home: &Path) -> Option<bool> {
    let file = home.join(".ssh").join("config");
    match std::fs::read(&file) {
        Ok(bytes) => Some(text_includes(
            &String::from_utf8_lossy(&bytes),
            generated,
            home,
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

/// Tells whether the text of an ssh config includes the generated config for every host.
///
/// @param text the text of `~/.ssh/config`.
/// @param generated the generated config's full path.
/// @param home the user folder (`~`; relative paths start in `~/.ssh`).
/// @return true when an `Include` that applies to every host names it.
pub fn text_includes(text: &str, generated: &Path, home: &Path) -> bool {
    let wanted = comparable(generated);
    let mut every_host = true;
    for line in text.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (keyword, value) = split_keyword(line);
        if keyword.eq_ignore_ascii_case("host") {
            every_host = words(value).iter().any(|pattern| pattern == "*");
            continue;
        }
        if keyword.eq_ignore_ascii_case("match") {
            every_host = value.trim().eq_ignore_ascii_case("all");
            continue;
        }
        if !every_host || !keyword.eq_ignore_ascii_case("include") {
            continue;
        }
        let found = words(value)
            .iter()
            .any(|word| comparable(&include_path(word, home)) == wanted);
        if found {
            return true;
        }
    }
    false
}

/// Splits a config line into its keyword and value: `Keyword value` or `Keyword=value`.
///
/// @param line the trimmed line.
/// @return the keyword and the rest.
fn split_keyword(line: &str) -> (&str, &str) {
    let end = line
        .find(|letter: char| letter.is_whitespace() || letter == '=')
        .unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    (keyword, rest.trim())
}

/// Splits a value into words as ssh does: spaces separate them, quotes keep spaces inside.
///
/// @param value the value.
/// @return the words, without their quotes.
fn words(value: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_word = false;
    for letter in value.chars() {
        match quote {
            Some(open) if letter == open => quote = None,
            Some(_) => current.push(letter),
            None if letter == '"' || letter == '\'' => {
                quote = Some(letter);
                in_word = true;
            }
            None if letter.is_whitespace() => {
                if in_word {
                    found.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            None => {
                current.push(letter);
                in_word = true;
            }
        }
    }
    if in_word {
        found.push(current);
    }
    found
}

/// The file an `Include` word names: `~` is the user folder, a relative path starts in
/// `~/.ssh`.
///
/// @param word the word.
/// @param home the user folder.
/// @return the path.
fn include_path(word: &str, home: &Path) -> PathBuf {
    let expanded = crate::paths::expand_tilde(word, Some(home));
    if expanded.is_absolute() {
        expanded
    } else {
        home.join(".ssh").join(expanded)
    }
}

/// A path in a form two spellings of the same file share: `\` only, lower case, no `.` or
/// `..` parts, no doubled `\`.
///
/// @param path the path.
/// @return the text to compare.
fn comparable(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("\\")
}

/// The comment line that goes above the `Include` (docs/spec.md, Milestone 11, "Add to
/// ~/.ssh/config").
pub const INCLUDE_COMMENT: &str = "# PenSSH profiles. Run \"penssh --help\" to learn more.";

/// The start of the error shown above the confirmation's buttons; the reason and a full stop
/// follow.
pub const ADD_FAILED_START: &str = "~/.ssh/config could not be changed: ";

/// How many times [`add_include`] tries to open the file while another program writes it.
const OPEN_ATTEMPTS: u32 = 5;

/// How long [`add_include`] waits between those tries.
const OPEN_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// `ERROR_SHARING_VIOLATION`: another program has the file open for writing.
const SHARING_VIOLATION: i32 = 32;

/// `FILE_SHARE_READ`: others may read the file while PenSSH changes it, not write it.
const SHARE_READ_ONLY: u32 = 1;

/// The UTF-8 byte order mark, which stays the file's first bytes.
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// The two lines that go at the top of `~/.ssh/config`, without line ends: the comment and
/// `Include "~/AppData/Local/penssh/ssh_config"` (the generated config with `/`, in the `~`
/// form under the user folder, quoted).
///
/// @param generated the generated config's full path.
/// @param home the user folder.
/// @return the lines, or why the path cannot go into an `Include` (ssh reads `[`, `]`, `*` and
///   `?` as a pattern; a `"` or a control character would end the value).
pub fn include_lines(generated: &Path, home: &Path) -> Result<[String; 2], String> {
    let text = crate::paths::contract_tilde(generated, Some(home)).replace('\\', "/");
    let unusable = text
        .chars()
        .any(|letter| matches!(letter, '"' | '[' | ']' | '*' | '?') || letter.is_control());
    if unusable {
        return Err(format!(
            "the path of PenSSH's ssh config ({}) has characters ssh reads as a pattern",
            generated.display()
        ));
    }
    Ok([INCLUDE_COMMENT.to_owned(), format!("Include \"{text}\"")])
}

/// The bytes of `~/.ssh/config` with the two lines at its top: before its first byte, after a
/// UTF-8 BOM if there is one, each line ending with the file's own line end (`\r\n` when its
/// first line ends so, else `\n`). Every other byte stays as it was.
///
/// @param old the file's bytes (empty for a missing file).
/// @param lines the two lines from [`include_lines`].
/// @param generated the generated config's full path.
/// @param home the user folder.
/// @return the new bytes, None when the file includes the generated config already, or why it
///   cannot be changed (a UTF-16 file, which ssh does not read).
pub fn bytes_with_include(
    old: &[u8],
    lines: &[String; 2],
    generated: &Path,
    home: &Path,
) -> Result<Option<Vec<u8>>, String> {
    if old.starts_with(&[0xFF, 0xFE]) || old.starts_with(&[0xFE, 0xFF]) {
        return Err("the file is saved as UTF-16, which ssh does not read".to_owned());
    }
    if text_includes(&String::from_utf8_lossy(old), generated, home) {
        return Ok(None);
    }
    let (bom, rest) = match old.strip_prefix(UTF8_BOM) {
        Some(rest) => (UTF8_BOM, rest),
        None => (&[][..], old),
    };
    let first_end = rest.iter().position(|&byte| byte == b'\n');
    let crlf = first_end
        .and_then(|at| at.checked_sub(1))
        .and_then(|before| rest.get(before))
        == Some(&b'\r');
    let line_end: &[u8] = if crlf { b"\r\n" } else { b"\n" };
    let mut new = Vec::with_capacity(old.len() + 128);
    new.extend_from_slice(bom);
    for line in lines {
        new.extend_from_slice(line.as_bytes());
        new.extend_from_slice(line_end);
    }
    new.extend_from_slice(rest);
    Ok(Some(new))
}

/// What [`add_include`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncludeAdded {
    /// The two lines were put at the top of the file.
    Added,
    /// The file was made with the two lines (and `~/.ssh` when it was missing).
    Created,
    /// The file included the generated config already; nothing was written.
    AlreadyThere,
}

/// Adds the two lines to the top of `~/.ssh/config` (Settings, "Add to ~/.ssh/config…"). The
/// file is written in place, so its ACL stays; while PenSSH reads and writes it, other programs
/// may read it but not write it. A missing file (and a missing `~/.ssh`) is made with an ACL for
/// the current user, SYSTEM and Administrators. Runs off the UI thread.
///
/// @param config_file `~/.ssh/config`.
/// @param generated the generated config's full path.
/// @param home the user folder.
/// @return what was done, or the error text for the dialog: "~/.ssh/config could not be
///   changed: <reason>."
pub fn add_include(
    config_file: &Path,
    generated: &Path,
    home: &Path,
) -> Result<IncludeAdded, String> {
    add_include_lines(config_file, generated, home)
        .map_err(|reason| format!("{ADD_FAILED_START}{reason}."))
}

/// [`add_include`] without the error's start.
///
/// @param config_file `~/.ssh/config`.
/// @param generated the generated config's full path.
/// @param home the user folder.
/// @return what was done, or the reason.
fn add_include_lines(
    config_file: &Path,
    generated: &Path,
    home: &Path,
) -> Result<IncludeAdded, String> {
    use std::io::{Read, Seek, SeekFrom, Write};

    let lines = include_lines(generated, home)?;
    let (mut file, created) = open_or_create(config_file)?;
    let mut old = Vec::new();
    file.read_to_end(&mut old)
        .map_err(|error| crate::errors::io_reason(&error))?;
    let Some(new) = bytes_with_include(&old, &lines, generated, home)? else {
        return Ok(IncludeAdded::AlreadyThere);
    };
    let length = u64::try_from(new.len()).unwrap_or(u64::MAX);
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(&new))
        .and_then(|()| file.set_len(length))
        .and_then(|()| file.sync_all())
        .map_err(|error| crate::errors::io_reason(&error))?;
    if created {
        Ok(IncludeAdded::Created)
    } else {
        Ok(IncludeAdded::Added)
    }
}

/// Opens `~/.ssh/config` for reading and writing, so that others may only read it meanwhile,
/// or makes it when it is missing. Tries again for a moment while another program writes it.
///
/// @param config_file the file.
/// @return the open file and whether it was made now, or the reason.
fn open_or_create(config_file: &Path) -> Result<(std::fs::File, bool), String> {
    use std::os::windows::fs::OpenOptionsExt;

    let mut attempt = 0;
    loop {
        attempt += 1;
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(SHARE_READ_ONLY)
            .open(config_file);
        let error = match opened {
            Ok(file) => return Ok((file, false)),
            Err(error) => error,
        };
        if error.kind() == std::io::ErrorKind::NotFound {
            match create_config_file(config_file) {
                Ok(file) => return Ok((file, true)),
                // Made by another program just now: open that one.
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists
                        && attempt < OPEN_ATTEMPTS => {}
                Err(error) => return Err(crate::errors::io_reason(&error)),
            }
        } else if error.raw_os_error() == Some(SHARING_VIOLATION) && attempt < OPEN_ATTEMPTS {
            std::thread::sleep(OPEN_WAIT);
        } else {
            return Err(open_failure(config_file, &error));
        }
    }
}

/// Makes `~/.ssh/config` (and `~/.ssh` when it is missing) with an ACL for the current user,
/// SYSTEM and Administrators, empty and open for reading and writing.
///
/// @param config_file the file.
/// @return the open file, or the error (`AlreadyExists` when another program made it first).
fn create_config_file(config_file: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;

    if let Some(folder) = config_file.parent()
        && !folder.exists()
    {
        std::fs::create_dir_all(folder)?;
        crate::agent::security::restrict_folder_to_user_system_admins(folder)?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(SHARE_READ_ONLY)
        .open(config_file)?;
    crate::agent::security::restrict_to_user_system_admins(config_file)?;
    Ok(file)
}

/// The reason an existing `~/.ssh/config` could not be opened for writing.
///
/// @param config_file the file.
/// @param error the error.
/// @return "the file is read-only" for a read-only file, the busy text while another program
///   writes it, else the system's reason.
fn open_failure(config_file: &Path, error: &std::io::Error) -> String {
    let read_only =
        std::fs::metadata(config_file).is_ok_and(|metadata| metadata.permissions().readonly());
    if read_only {
        return "the file is read-only".to_owned();
    }
    if error.raw_os_error() == Some(SHARING_VIOLATION) {
        return "another program is writing it; try again in a moment".to_owned();
    }
    crate::errors::io_reason(error)
}

#[cfg(test)]
mod tests {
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
}
