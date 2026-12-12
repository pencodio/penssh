//! The ssh of Windows, `<System32>\OpenSSH\ssh.exe` (docs/spec.md, Milestone 11, "Only the ssh
//! of Windows"), and its version from `ssh -V`. `KnownHostsCommand` needs OpenSSH 8.5 or later;
//! with an older one the generated config leaves it out.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The OpenSSH version that added `KnownHostsCommand`.
pub const KNOWN_HOSTS_COMMAND_SINCE: SshVersion = SshVersion { major: 8, minor: 5 };

/// The OpenSSH version that added `SSH_ASKPASS_REQUIRE`: an older ssh asks for a password on the
/// console and never runs `penssh-askpass`.
pub const ASKPASS_REQUIRE_SINCE: SshVersion = SshVersion { major: 8, minor: 4 };

/// An OpenSSH version: 9.5 for `OpenSSH_for_Windows_9.5p1`. On the control pipe it is
/// `{"major":9,"minor":5}`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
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

    /// Tells whether this ssh knows `SSH_ASKPASS_REQUIRE=force`, so it asks `penssh-askpass` for
    /// passwords.
    ///
    /// @return true from OpenSSH 8.4 on.
    pub fn has_askpass_require(self) -> bool {
        self >= ASKPASS_REQUIRE_SINCE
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

/// How long `ssh -V` may take before it is given up (and killed).
pub const VERSION_TIME: Duration = Duration::from_secs(5);

/// Runs `ssh -V` and reads its version, giving up after [`VERSION_TIME`]. It starts a process,
/// so run it off the UI thread.
///
/// @param ssh the ssh program, by its full path.
/// @return the version, or None when it did not run, took too long or printed no version.
pub fn version_of(ssh: &Path) -> Option<SshVersion> {
    let text = output_within(ssh, &["-V"], VERSION_TIME)?;
    parse_version(&text)
}

/// Runs a program and returns what it printed, unless it takes too long: then it is killed.
///
/// @param program the program, by its full path.
/// @param args its arguments.
/// @param limit how long it may run.
/// @return standard error and standard output, or None when it did not start or ran too long.
fn output_within(program: &Path, args: &[&str], limit: Duration) -> Option<String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;

    // No console window flashes up from the GUI app.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    // The pipes are read on threads of their own, so a full pipe never blocks the program.
    let readers: Vec<std::thread::JoinHandle<Vec<u8>>> = [
        child
            .stderr
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
        child
            .stdout
            .take()
            .map(|pipe| Box::new(pipe) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|mut pipe| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            bytes
        })
    })
    .collect();
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut text = String::new();
    for reader in readers {
        if let Ok(bytes) = reader.join() {
            text.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{SshVersion, output_within, parse_version, path_in, version_of};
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
    fn askpass_require_needs_8_4() {
        assert!(!SshVersion { major: 8, minor: 1 }.has_askpass_require());
        assert!(!SshVersion { major: 7, minor: 9 }.has_askpass_require());
        assert!(SshVersion { major: 8, minor: 4 }.has_askpass_require());
        assert!(SshVersion { major: 9, minor: 5 }.has_askpass_require());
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

    #[test]
    fn a_program_that_runs_too_long_is_given_up() {
        let system = crate::terminal::system_directory().unwrap();
        let ping = system.join("PING.EXE");
        let started = std::time::Instant::now();
        let output = output_within(
            &ping,
            &["-n", "30", "127.0.0.1"],
            std::time::Duration::from_millis(300),
        );
        assert_eq!(output, None);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        // One that ends in time gives what it printed.
        let output = output_within(&ping, &["-n", "1", "127.0.0.1"], super::VERSION_TIME).unwrap();
        assert!(output.contains("127.0.0.1"), "{output}");
    }
}
