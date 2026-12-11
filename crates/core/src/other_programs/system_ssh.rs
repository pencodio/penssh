//! The ssh of Windows, `<System32>\OpenSSH\ssh.exe` (docs/spec.md, Milestone 11, "Only the ssh
//! of Windows"), and its version from `ssh -V`. `KnownHostsCommand` needs OpenSSH 8.5 or later;
//! with an older one the generated config leaves it out.

use std::path::{Path, PathBuf};

/// The OpenSSH version that added `KnownHostsCommand`.
pub const KNOWN_HOSTS_COMMAND_SINCE: SshVersion = SshVersion { major: 8, minor: 5 };

/// An OpenSSH version: 9.5 for `OpenSSH_for_Windows_9.5p1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SshVersion {
    pub major: u32,
    pub minor: u32,
}

impl SshVersion {
    /// Tells whether this ssh knows `KnownHostsCommand`.
    ///
    /// @return true from OpenSSH 8.5 on.
    pub fn has_known_hosts_command(self) -> bool {
        self >= KNOWN_HOSTS_COMMAND_SINCE
    }
}

/// Where the ssh of Windows lives: `OpenSSH\ssh.exe` in a System32 folder.
///
/// @param system_dir the System32 folder.
/// @return the path, whether or not the file exists.
pub fn path_in(system_dir: &Path) -> PathBuf {
    system_dir.join("OpenSSH").join("ssh.exe")
}

/// The ssh of Windows on this PC, by its full path. Never the first `ssh.exe` on `PATH`: Git's
/// ssh cannot use PenSSH's agent pipe.
///
/// @return the path, or None when the OpenSSH Client of Windows is not installed.
pub fn find() -> Option<PathBuf> {
    let system_dir = crate::terminal::system_directory()?;
    let path = path_in(&system_dir);
    path.is_file().then_some(path)
}

/// Reads the version from the text `ssh -V` prints: `OpenSSH_for_Windows_9.5p1, LibreSSL 3.8.2`
/// or `OpenSSH_8.1p1, …`.
///
/// @param text what `ssh -V` printed (it prints to standard error).
/// @return the version, or None when the text names none.
pub fn parse_version(text: &str) -> Option<SshVersion> {
    let start = text.find("OpenSSH_")?;
    let rest = text.get(start + "OpenSSH_".len()..)?;
    // "for_Windows_9.5p1": the version is the first part that starts with a digit.
    let version = rest
        .split('_')
        .find(|part| part.starts_with(|character: char| character.is_ascii_digit()))?;
    let mut numbers = version.split('.');
    let major = leading_number(numbers.next()?)?;
    let minor = numbers.next().and_then(leading_number).unwrap_or(0);
    Some(SshVersion { major, minor })
}

/// The number at the start of a text: 5 for `5p1,`.
///
/// @param text the text.
/// @return the number, or None when it does not start with a digit.
fn leading_number(text: &str) -> Option<u32> {
    let digits: String = text
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// Runs `ssh -V` and reads its version. It starts a process, so run it off the UI thread.
///
/// @param ssh the ssh program, by its full path.
/// @return the version, or None when it did not run or printed no version.
pub fn version_of(ssh: &Path) -> Option<SshVersion> {
    use std::os::windows::process::CommandExt;

    // No console window flashes up from the GUI app.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let output = std::process::Command::new(ssh)
        .arg("-V")
        .stdin(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stdout));
    parse_version(&text)
}

#[cfg(test)]
mod tests {
    use super::{SshVersion, parse_version, path_in, version_of};
    use std::path::Path;

    #[test]
    fn reads_the_version_ssh_prints() {
        assert_eq!(
            parse_version("OpenSSH_for_Windows_9.5p1, LibreSSL 3.8.2\r\n"),
            Some(SshVersion { major: 9, minor: 5 })
        );
        assert_eq!(
            parse_version("OpenSSH_for_Windows_8.1p1, LibreSSL 3.0.2"),
            Some(SshVersion { major: 8, minor: 1 })
        );
        assert_eq!(
            parse_version("OpenSSH_8.5p1 Ubuntu-1, OpenSSL 1.1.1f"),
            Some(SshVersion { major: 8, minor: 5 })
        );
        assert_eq!(
            parse_version("OpenSSH_10.0p2, OpenSSL 3.5.0"),
            Some(SshVersion {
                major: 10,
                minor: 0
            })
        );
        assert_eq!(parse_version("ssh: command not found"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn known_hosts_command_needs_8_5() {
        assert!(!SshVersion { major: 8, minor: 1 }.has_known_hosts_command());
        assert!(!SshVersion { major: 7, minor: 9 }.has_known_hosts_command());
        assert!(SshVersion { major: 8, minor: 5 }.has_known_hosts_command());
        assert!(SshVersion { major: 8, minor: 9 }.has_known_hosts_command());
        assert!(
            SshVersion {
                major: 10,
                minor: 0
            }
            .has_known_hosts_command()
        );
    }

    #[test]
    fn the_ssh_of_windows_is_in_system32_openssh() {
        assert_eq!(
            path_in(Path::new(r"C:\Windows\System32")),
            Path::new(r"C:\Windows\System32\OpenSSH\ssh.exe")
        );
        assert_eq!(version_of(Path::new(r"Z:\no\such\ssh.exe")), None);
    }
}
