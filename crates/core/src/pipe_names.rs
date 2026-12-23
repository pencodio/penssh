//! The names of PenSSH's named pipes (docs/spec.md, Milestone 11): the agent pipe for other
//! programs, the agent pipe of PenSSH's own terminals and the control pipe.
//!
//! Debug builds read `PENSSH_TEST_PIPE_SUFFIX` (letters and digits, at most 16; not a secret) and
//! add `-<suffix>` to every pipe name, so tests never talk to a PenSSH the user runs. Release
//! builds ignore it.

/// The variable tests set to give their processes pipes of their own.
pub const TEST_PIPE_SUFFIX_VARIABLE: &str = "PENSSH_TEST_PIPE_SUFFIX";

/// The longest test pipe suffix.
pub const MAX_TEST_PIPE_SUFFIX: usize = 16;

/// The Windows user name as it goes into a pipe name. Characters other than letters, digits,
/// `-`, `_` and `.` become `_`, so the name survives ssh's option parsing.
///
/// @param user the Windows user name.
/// @return the safe name.
pub fn safe_user(user: &str) -> String {
    user.chars()
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

/// The current Windows user name (`USERNAME`), or empty when it is not set.
///
/// @return the user name.
pub fn current_user() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

/// The test pipe suffix of this process: the value of `PENSSH_TEST_PIPE_SUFFIX` in a debug
/// build, when it is valid.
///
/// @return the suffix, or None (always None in a release build).
pub fn test_pipe_suffix() -> Option<String> {
    let value = std::env::var(TEST_PIPE_SUFFIX_VARIABLE).ok();
    test_pipe_suffix_from(value.as_deref(), cfg!(debug_assertions))
}

/// Checks a value of `PENSSH_TEST_PIPE_SUFFIX`.
///
/// @param value the variable's value, if set.
/// @param debug_build true in a debug build; a release build ignores the variable.
/// @return the suffix when the value is 1 to 16 ASCII letters and digits, else None.
pub fn test_pipe_suffix_from(value: Option<&str>, debug_build: bool) -> Option<String> {
    if !debug_build {
        return None;
    }
    let value = value?;
    let valid = !value.is_empty()
        && value.len() <= MAX_TEST_PIPE_SUFFIX
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric());
    valid.then(|| value.to_owned())
}

/// Adds the test pipe suffix to a pipe name.
///
/// @param name the pipe name.
/// @param suffix the test pipe suffix, if any.
/// @return `<name>-<suffix>`, or the name as it is.
pub fn with_suffix(name: String, suffix: Option<&str>) -> String {
    match suffix {
        Some(suffix) => format!("{name}-{suffix}"),
        None => name,
    }
}

/// The agent pipe for other programs: `\\.\pipe\penssh-agent-<user>[-<suffix>]`.
///
/// @param user the Windows user name.
/// @param suffix the test pipe suffix, if any.
/// @return the pipe name.
pub fn agent_pipe_for(user: &str, suffix: Option<&str>) -> String {
    let name = format!(r"\\.\pipe\{}-agent-{}", crate::APP_NAME, safe_user(user));
    with_suffix(name, suffix)
}

/// The control pipe: `\\.\pipe\penssh-control-<user>[-<suffix>]`.
///
/// @param user the Windows user name.
/// @param suffix the test pipe suffix, if any.
/// @return the pipe name.
pub fn control_pipe_for(user: &str, suffix: Option<&str>) -> String {
    let name = format!(r"\\.\pipe\{}-control-{}", crate::APP_NAME, safe_user(user));
    with_suffix(name, suffix)
}

/// The control pipe of this Windows user and process (with the test pipe suffix of a debug
/// build).
///
/// @return the pipe name.
pub fn control_pipe() -> String {
    control_pipe_for(&current_user(), test_pipe_suffix().as_deref())
}

/// The named mutex `penssh` holds while it checks for PenSSH, starts it and waits for its
/// control pipe, so two commands never start two PenSSH: `Local\penssh-start-<user>[-<suffix>]`.
///
/// @param user the Windows user name.
/// @param suffix the test pipe suffix, if any.
/// @return the mutex name.
pub fn start_mutex_for(user: &str, suffix: Option<&str>) -> String {
    let name = format!(r"Local\{}-start-{}", crate::APP_NAME, safe_user(user));
    with_suffix(name, suffix)
}

/// The start mutex of this Windows user and process (with the test pipe suffix of a debug
/// build).
///
/// @return the mutex name.
pub fn start_mutex() -> String {
    start_mutex_for(&current_user(), test_pipe_suffix().as_deref())
}

/// The named mutex a starting `penssh.exe` holds until its control pipe answers:
/// `Local\penssh-launch-<user>[-<suffix>]`. It is not the start mutex, because whoever starts
/// PenSSH holds that one while PenSSH starts.
pub fn launch_mutex_for(user: &str, suffix: Option<&str>) -> String {
    let name = format!(r"Local\{}-launch-{}", crate::APP_NAME, safe_user(user));
    with_suffix(name, suffix)
}

/// The launch mutex of this Windows user and process.
pub fn launch_mutex() -> String {
    launch_mutex_for(&current_user(), test_pipe_suffix().as_deref())
}

/// The named mutex around the file work of an update: `Global\penssh-update-<user>[-<suffix>]`.
/// Global, because the same user may run PenSSH in two Windows sessions.
///
/// @param user the Windows user name.
/// @param suffix the test pipe suffix, if any.
/// @return the mutex name.
pub fn update_mutex_for(user: &str, suffix: Option<&str>) -> String {
    let name = format!(r"Global\{}-update-{}", crate::APP_NAME, safe_user(user));
    with_suffix(name, suffix)
}

/// The update mutex of this Windows user and process (with the test pipe suffix of a debug
/// build).
///
/// @return the mutex name.
pub fn update_mutex() -> String {
    update_mutex_for(&current_user(), test_pipe_suffix().as_deref())
}

/// The agent pipe of PenSSH's own terminals: the pipe for other programs and 16 random hex
/// digits, made new at each start of PenSSH and never written to a file.
///
/// @param programs_pipe the agent pipe for other programs.
/// @return `<programs_pipe>-<16 hex digits>`.
pub fn terminal_pipe_for(programs_pipe: &str) -> String {
    format!("{programs_pipe}-{}", crate::profiles::new_id(&[]))
}

#[cfg(test)]
mod tests {
    use super::{
        agent_pipe_for, control_pipe_for, launch_mutex_for, start_mutex_for, terminal_pipe_for,
        test_pipe_suffix_from, update_mutex_for, with_suffix,
    };

    #[test]
    fn the_test_suffix_is_letters_and_digits_in_debug_builds_only() {
        assert_eq!(
            test_pipe_suffix_from(Some("t42abc"), true),
            Some("t42abc".to_owned())
        );
        assert_eq!(
            test_pipe_suffix_from(Some("0123456789abcdef"), true),
            Some("0123456789abcdef".to_owned())
        );
        // Too long, empty, or with other characters: ignored.
        assert_eq!(test_pipe_suffix_from(Some("0123456789abcdefg"), true), None);
        assert_eq!(test_pipe_suffix_from(Some(""), true), None);
        assert_eq!(test_pipe_suffix_from(Some("a-b"), true), None);
        assert_eq!(test_pipe_suffix_from(Some(r"a\b"), true), None);
        assert_eq!(test_pipe_suffix_from(Some("é1"), true), None);
        assert_eq!(test_pipe_suffix_from(None, true), None);
        // A release build ignores the variable.
        assert_eq!(test_pipe_suffix_from(Some("t42abc"), false), None);
    }

    #[test]
    fn every_pipe_gets_the_suffix() {
        assert_eq!(
            start_mutex_for("John Doe", None),
            r"Local\penssh-start-John_Doe"
        );
        assert_eq!(
            start_mutex_for("dev", Some("t1")),
            r"Local\penssh-start-dev-t1"
        );
        assert_eq!(agent_pipe_for("dev", None), r"\\.\pipe\penssh-agent-dev");
        assert_eq!(
            agent_pipe_for("dev", Some("t1")),
            r"\\.\pipe\penssh-agent-dev-t1"
        );
        assert_eq!(
            control_pipe_for("John Doe", None),
            r"\\.\pipe\penssh-control-John_Doe"
        );
        assert_eq!(
            control_pipe_for("dev", Some("t1")),
            r"\\.\pipe\penssh-control-dev-t1"
        );
        assert_eq!(with_suffix("name".to_owned(), None), "name");
    }

    #[test]
    fn a_starting_penssh_does_not_wait_for_the_program_that_starts_it() {
        assert_eq!(
            launch_mutex_for("dev", Some("t1")),
            r"Local\penssh-launch-dev-t1"
        );
        assert_ne!(launch_mutex_for("dev", None), start_mutex_for("dev", None));
    }

    #[test]
    fn a_test_never_shares_the_update_mutex_with_the_users_penssh() {
        assert_eq!(
            update_mutex_for("John Doe", None),
            r"Global\penssh-update-John_Doe"
        );
        assert_eq!(
            update_mutex_for("dev", Some("t1")),
            r"Global\penssh-update-dev-t1"
        );
    }

    #[test]
    fn the_terminal_pipe_is_the_programs_pipe_and_sixteen_random_hex_digits() {
        let programs = agent_pipe_for("dev", Some("t1"));
        let first = terminal_pipe_for(&programs);
        let second = terminal_pipe_for(&programs);
        let random = first
            .strip_prefix(&format!("{programs}-"))
            .expect("starts with the programs pipe");
        assert_eq!(random.len(), 16);
        assert!(
            random
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        );
        assert_ne!(first, second);
    }
}
