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
            .any(|word| pattern_matches(&comparable(&include_path(word, home)), &wanted));
        if found {
            return true;
        }
    }
    false
}

/// Tells whether an `Include` path, which may hold ssh's wildcards, names a file: `*` stands for
/// any letters and `?` for one, neither across a `\`. (`[…]` classes are not followed: such an
/// Include counts as not naming the file.)
///
/// @param pattern the Include's path in its comparable form.
/// @param path the file's path in its comparable form.
/// @return true when it matches.
fn pattern_matches(pattern: &str, path: &str) -> bool {
    let pattern_parts: Vec<&str> = pattern.split('\\').collect();
    let path_parts: Vec<&str> = path.split('\\').collect();
    pattern_parts.len() == path_parts.len()
        && pattern_parts
            .iter()
            .zip(&path_parts)
            .all(|(pattern_part, path_part)| part_matches(pattern_part, path_part))
}

/// Matches one folder or file name against one part of a pattern, without recursion: on a
/// mismatch it goes back to the last `*` and lets it take one more letter, so even text written
/// to be hard takes at most (pattern length × name length) steps.
///
/// @param pattern the pattern part (`*` and `?` are wildcards).
/// @param name the name.
/// @return true when it matches.
fn part_matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    let mut at_pattern = 0;
    let mut at_name = 0;
    // The position after the last `*`, and the name position it was tried from.
    let mut last_star: Option<(usize, usize)> = None;
    while at_name < name.len() {
        match (pattern.get(at_pattern), name.get(at_name)) {
            (Some('*'), _) => {
                at_pattern += 1;
                last_star = Some((at_pattern, at_name));
            }
            (Some('?'), _) => {
                at_pattern += 1;
                at_name += 1;
            }
            (Some(wanted), Some(letter)) if wanted == letter => {
                at_pattern += 1;
                at_name += 1;
            }
            _ => match last_star {
                Some((after_star, tried_from)) => {
                    at_pattern = after_star;
                    at_name = tried_from + 1;
                    last_star = Some((after_star, tried_from + 1));
                }
                None => return false,
            },
        }
    }
    pattern
        .get(at_pattern..)
        .is_some_and(|rest| rest.iter().all(|letter| *letter == '*'))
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
    use std::io::Read;

    let lines = include_lines(generated, home)?;
    // First: after a killed write the file may already start with the Include.
    if old_copy_left(config_file) {
        return Err(old_copy_left_reason(config_file));
    }
    let (mut file, created) = open_or_create(config_file)?;
    let mut old = Vec::new();
    file.read_to_end(&mut old)
        .map_err(|error| crate::errors::io_reason(&error))?;
    let Some(new) = bytes_with_include(&old, &lines, generated, home)? else {
        return Ok(IncludeAdded::AlreadyThere);
    };
    let copy = if old.is_empty() {
        None
    } else {
        Some(keep_old_copy(config_file, &old)?)
    };
    match replace_contents(&mut file, &old, &new) {
        Ok(()) => {}
        Err(failure) => {
            let reason = crate::errors::io_reason(&failure.error);
            if failure.restored || copy.is_none() {
                if let Some(copy) = copy {
                    // Best effort: the file has its old text again.
                    let _ = std::fs::remove_file(copy);
                }
                return Err(reason);
            }
            return Err(format!(
                "{reason}; its old text is in ~/.ssh/{}",
                old_copy_name(config_file)
            ));
        }
    }
    if let Some(copy) = copy {
        // Best effort: the change is written; the copy is only for a crash halfway.
        let _ = std::fs::remove_file(copy);
    }
    if created {
        Ok(IncludeAdded::Created)
    } else {
        Ok(IncludeAdded::Added)
    }
}

/// The end of the name of the copy of the old text, next to `~/.ssh/config`.
pub const OLD_COPY_SUFFIX: &str = ".penssh-old";

/// The name of the copy of the old text: `config.penssh-old`.
///
/// @param config_file the file.
/// @return the file name.
fn old_copy_name(config_file: &Path) -> String {
    let name = config_file.file_name().map_or_else(
        || "config".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    format!("{name}{OLD_COPY_SUFFIX}")
}

/// Tells whether a copy of the old text is left next to `~/.ssh/config` by a change that did not
/// finish (PenSSH was killed halfway, or the old text could not be written back). Settings shows
/// it, and Add refuses until the user deleted it.
///
/// @param config_file `~/.ssh/config`.
/// @return true when `config.penssh-old` is there.
pub fn old_copy_left(config_file: &Path) -> bool {
    config_file
        .with_file_name(old_copy_name(config_file))
        .exists()
}

/// The reason Add refuses while a copy is left.
///
/// @param config_file `~/.ssh/config`.
/// @return "~/.ssh/config.penssh-old is left from an earlier try; check it, then delete it".
pub fn old_copy_left_reason(config_file: &Path) -> String {
    format!(
        "~/.ssh/{} is left from an earlier try; check it, then delete it",
        old_copy_name(config_file)
    )
}

/// Writes the old text to `config.penssh-old` next to the file, with an ACL for the current user,
/// SYSTEM and Administrators, so that a PenSSH killed halfway through the change leaves the
/// user's text behind. A copy left by such an earlier try is never overwritten.
///
/// @param config_file the file.
/// @param old the file's bytes before the change.
/// @return the copy's path, or the reason.
fn keep_old_copy(config_file: &Path, old: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;

    let copy = config_file.with_file_name(old_copy_name(config_file));
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&copy);
    let mut file = match made {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(old_copy_left_reason(config_file));
        }
        Err(error) => return Err(crate::errors::io_reason(&error)),
    };
    let written = crate::agent::security::restrict_to_user_system_admins(&copy)
        .and_then(|()| file.write_all(old))
        .and_then(|()| file.sync_all());
    if let Err(error) = written {
        drop(file);
        // Best effort: nothing was changed yet.
        let _ = std::fs::remove_file(&copy);
        return Err(crate::errors::io_reason(&error));
    }
    Ok(copy)
}

/// A file whose whole content can be replaced: the real file, or a fake in tests.
trait Contents: std::io::Write + std::io::Seek {
    /// Sets the file's length.
    ///
    /// @param length the new length in bytes.
    /// @return the error, if any.
    fn set_length(&mut self, length: u64) -> std::io::Result<()>;

    /// Waits until the written bytes are on the disk.
    ///
    /// @return the error, if any.
    fn flush_to_disk(&mut self) -> std::io::Result<()>;
}

impl Contents for std::fs::File {
    fn set_length(&mut self, length: u64) -> std::io::Result<()> {
        self.set_len(length)
    }

    fn flush_to_disk(&mut self) -> std::io::Result<()> {
        self.sync_all()
    }
}

/// Why [`replace_contents`] failed.
#[derive(Debug)]
struct ReplaceFailure {
    /// The error of the change.
    error: std::io::Error,
    /// True when the old bytes were written back.
    restored: bool,
}

/// Replaces a file's content in place. The file is first made as long as the new content, so a
/// full disk fails before any byte changes; when writing fails later, the old content is written
/// back.
///
/// @param file the open file.
/// @param old its content now.
/// @param new the new content.
/// @return the failure, if any.
fn replace_contents(file: &mut dyn Contents, old: &[u8], new: &[u8]) -> Result<(), ReplaceFailure> {
    let changed = write_whole(file, new);
    let Err(error) = changed else {
        return Ok(());
    };
    let restored = write_whole(file, old).is_ok();
    Err(ReplaceFailure { error, restored })
}

/// Writes the whole content of a file: its length first, then the bytes from the start.
///
/// @param file the open file.
/// @param bytes the content.
/// @return the error, if any.
fn write_whole(file: &mut dyn Contents, bytes: &[u8]) -> std::io::Result<()> {
    let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    file.set_length(length)?;
    file.seek(std::io::SeekFrom::Start(0))?;
    file.write_all(bytes)?;
    file.flush_to_disk()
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

    if let Some(folder) = config_file.parent() {
        make_folder(
            folder,
            &crate::agent::security::restrict_folder_to_user_system_admins,
        )?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(SHARE_READ_ONLY)
        .open(config_file)?;
    if let Err(error) = crate::agent::security::restrict_to_user_system_admins(config_file) {
        drop(file);
        // Best effort: an empty file without its ACL would be taken as the user's own next time.
        let _ = std::fs::remove_file(config_file);
        return Err(error);
    }
    Ok(file)
}

/// Makes `~/.ssh` when it is missing and gives it its ACL. When the ACL cannot be set, the new
/// folder is removed again, so the next try makes it anew instead of taking it as the user's.
///
/// @param folder the folder.
/// @param restrict sets the folder's ACL.
/// @return the error, if any.
fn make_folder(
    folder: &Path,
    restrict: &dyn Fn(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::create_dir(folder) {
        Ok(()) => {}
        // Made by the user or another program: not PenSSH's to change or remove.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error),
    }
    if let Err(error) = restrict(folder) {
        // Best effort: the folder was made just now and is empty.
        let _ = std::fs::remove_dir(folder);
        return Err(error);
    }
    Ok(())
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
}
