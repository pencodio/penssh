//! Whether `~/.ssh/config` includes PenSSH's generated ssh config (docs/spec.md, Milestone 11,
//! "Add to ~/.ssh/config"): an `Include` line whose path is the generated config, in any
//! spelling (quoted or not, `~` or the full path, `/` or `\`, any case), that applies to every
//! host (outside a `Host` or `Match` block, or in `Host *` / `Match all`). `penssh status`
//! shows it; Settings uses it from step 5.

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

#[cfg(test)]
mod tests {
    use super::{included, text_includes};
    use std::path::Path;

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
}
