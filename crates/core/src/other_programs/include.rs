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
mod tests;
