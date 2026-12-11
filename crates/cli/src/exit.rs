//! The exit codes of `penssh` (docs/spec.md, Milestone 11, `penssh --help`, "Exit codes") and
//! the failures that end a command with one of them. Every exit of PenSSH's own (2 to 12) ends
//! with a line on stderr that starts with `penssh: `.

/// What `penssh` tells its caller with its exit code. The help's table is built from this list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// 0: done; for `ssh`, the exit code is ssh's.
    Done,
    /// 2: wrong arguments, or an ssh option PenSSH sets itself.
    WrongArguments,
    /// 3: PenSSH is not running, or could not be started.
    NotRunning,
    /// 4: no profile with that name.
    NoProfile,
    /// 5: the ssh of Windows was not found.
    NoSsh,
    /// 6: the profile cannot log in.
    CannotLogIn,
    /// 7: profiles.toml cannot be read.
    ProfilesUnreadable,
    /// 8: the key is still locked.
    KeyLocked,
    /// 9: the user denied this program access to the profile.
    Denied,
    /// 10: the host key was not trusted in PenSSH.
    HostKeyNotTrusted,
    /// 11: the user has not answered the prompt yet.
    NoAnswer,
    /// 12: the user must approve or unlock in PenSSH first.
    NeedsUser,
}

impl Exit {
    /// Every exit code, in the order of the help's table.
    pub const ALL: [Exit; 12] = [
        Exit::Done,
        Exit::WrongArguments,
        Exit::NotRunning,
        Exit::NoProfile,
        Exit::NoSsh,
        Exit::CannotLogIn,
        Exit::ProfilesUnreadable,
        Exit::KeyLocked,
        Exit::Denied,
        Exit::HostKeyNotTrusted,
        Exit::NoAnswer,
        Exit::NeedsUser,
    ];

    /// The process exit code.
    ///
    /// @return 0, or 2 to 12.
    pub fn code(self) -> i32 {
        match self {
            Exit::Done => 0,
            Exit::WrongArguments => 2,
            Exit::NotRunning => 3,
            Exit::NoProfile => 4,
            Exit::NoSsh => 5,
            Exit::CannotLogIn => 6,
            Exit::ProfilesUnreadable => 7,
            Exit::KeyLocked => 8,
            Exit::Denied => 9,
            Exit::HostKeyNotTrusted => 10,
            Exit::NoAnswer => 11,
            Exit::NeedsUser => 12,
        }
    }

    /// What the code means, as the help's table says it.
    ///
    /// @return one line of text.
    pub fn meaning(self) -> &'static str {
        match self {
            Exit::Done => {
                "done; for \"ssh\", the exit code is ssh's (the remote command's, or 255)"
            }
            Exit::WrongArguments => "wrong arguments, or an ssh option PenSSH sets itself",
            Exit::NotRunning => {
                "PenSSH is not running (status, request), or could not be started (ssh)"
            }
            Exit::NoProfile => "no profile with that name",
            Exit::NoSsh => "the ssh of Windows not found (install the OpenSSH Client of Windows)",
            Exit::CannotLogIn => "the profile cannot log in (no key, or its key cannot be read)",
            Exit::ProfilesUnreadable => "profiles.toml cannot be read",
            Exit::KeyLocked => {
                "ssh, request: the key is still locked; the user has to unlock it in PenSSH"
            }
            Exit::Denied => "ssh, request: the user denied this program access to the profile",
            Exit::HostKeyNotTrusted => "ssh: the host key was not trusted in PenSSH",
            Exit::NoAnswer => "ssh, request: the user has not answered the prompt yet",
            Exit::NeedsUser => "status <host>: the user must approve or unlock in PenSSH first",
        }
    }
}

/// A command that ends with one of PenSSH's own exit codes and its `penssh: ` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The exit code.
    pub exit: Exit,
    /// The line after `penssh: `.
    pub message: String,
}

impl Failure {
    /// Makes a failure.
    ///
    /// @param exit the exit code.
    /// @param message the line after `penssh: `.
    /// @return the failure.
    pub fn new(exit: Exit, message: impl Into<String>) -> Failure {
        Failure {
            exit,
            message: message.into(),
        }
    }
}

/// What a command ends with: the exit code to return (0, or ssh's), or a failure.
pub type Outcome = Result<i32, Failure>;

#[cfg(test)]
mod tests {
    use super::Exit;

    #[test]
    fn the_codes_are_zero_and_two_to_twelve_in_order() {
        let codes: Vec<i32> = Exit::ALL.iter().map(|exit| exit.code()).collect();
        assert_eq!(codes, vec![0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        for exit in Exit::ALL {
            assert!(exit.meaning().is_ascii(), "{exit:?}");
        }
    }
}
