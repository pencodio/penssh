//! Asking Windows about processes for the gate: who a request comes from, its parent, whether it
//! still runs and where its program is, and the programs the user trusts.

use super::super::process_exit::ExitWait;
use super::{
    ASKPASS_EXE, AccessTimes, AgentKeys, AgentView, Arc, FrontRequests, Mutex, Notify, Path,
    PathBuf, Profile, Requester, SecretStore, Signer, SystemProcesses, ToastSink,
};

/// What the gate needs to know about processes; tests use a fake table.
pub trait Processes: Send + Sync {
    /// Walks from a pipe client up to the program.
    ///
    /// @param client the pipe client's process id.
    /// @param own this PenSSH's process id.
    /// @return who asks.
    fn requester(&self, client: u32, own: u32) -> Requester;

    /// The parent of a process.
    ///
    /// @param pid the process id.
    /// @return its parent's id, or None when it does not run.
    fn parent_of(&self, pid: u32) -> Option<u32>;

    /// Tells whether a process still runs.
    ///
    /// @param pid the process id.
    /// @return true while it runs.
    fn is_running(&self, pid: u32) -> bool;

    /// The full image path of a running process.
    ///
    /// @param pid the process id.
    /// @return the path, or None when it cannot be read.
    fn image_path(&self, pid: u32) -> Option<String>;

    /// When a running process started; with its id it names one process exactly.
    ///
    /// @param pid the process id.
    /// @return the start time, or None when it cannot be read.
    fn started(&self, pid: u32) -> Option<u64>;

    /// Opens a running process to wait for its end (see [`ExitWait`]).
    ///
    /// @param pid the process id.
    /// @return the wait, or None when the process does not run.
    fn exit_wait(&self, pid: u32) -> Option<Arc<dyn ExitWait>>;
}

/// The processes of Windows.
pub struct WindowsProcesses;

impl Processes for WindowsProcesses {
    fn requester(&self, client: u32, own: u32) -> Requester {
        match SystemProcesses::snapshot() {
            Ok(snapshot) => super::super::process::walk(&snapshot, client, Some(own)),
            Err(_) => {
                super::super::process::walk(&super::super::process::NoProcesses, client, Some(own))
            }
        }
    }

    fn parent_of(&self, pid: u32) -> Option<u32> {
        use super::super::process::ProcessSource;

        SystemProcesses::snapshot()
            .ok()?
            .entry(pid)
            .map(|entry| entry.parent)
    }

    fn is_running(&self, pid: u32) -> bool {
        super::super::process::is_running(pid)
    }

    fn image_path(&self, pid: u32) -> Option<String> {
        super::super::process::image_path_of(pid)
    }

    fn started(&self, pid: u32) -> Option<u64> {
        super::super::process::started_of(pid)
    }

    fn exit_wait(&self, pid: u32) -> Option<Arc<dyn ExitWait>> {
        let exit = super::super::process_exit::ProcessExit::open(pid)?;
        Some(Arc::new(exit))
    }
}

/// How a program's signer is checked; tests pass their own.
pub type SignerCheck = Arc<dyn Fn(&Path) -> Signer + Send + Sync>;

/// What the gate is built from.
pub struct GateSetup {
    /// The profiles as PenSSH has them.
    pub profiles: Arc<Mutex<Vec<Profile>>>,
    /// The agent's snapshot: which key files are unlocked.
    pub agent: AgentView,
    /// The unlocked keys, and unlocking for other programs.
    pub keys: AgentKeys,
    /// The user folder, for `~` in key paths.
    pub home: Option<PathBuf>,
    /// `~/.ssh/known_hosts`.
    pub known_hosts: Option<PathBuf>,
    /// This PenSSH's process id: a chain that reaches it is PenSSH's own and never asks.
    pub own_pid: u32,
    /// The waits.
    pub times: AccessTimes,
    /// The processes.
    pub processes: Arc<dyn Processes>,
    /// How signers are checked.
    pub signer: SignerCheck,
    /// Where toasts go.
    pub toasts: Arc<dyn ToastSink>,
    /// Asks the main window to come to the front.
    pub front: FrontRequests,
    /// Wakes the UI after a change.
    pub notify: Notify,
    /// Where saved passwords and passphrases are: Credential Manager, or memory in tests.
    pub secrets: Arc<dyn SecretStore>,
    /// The programs that are PenSSH's own by their full paths, for `penssh ssh` and passwords.
    pub trusted: TrustedPrograms,
}

/// PenSSH's programs by their full paths: what a process must be, not only be named, before
/// PenSSH believes it is the `penssh` command, its askpass helper or the ssh of Windows. A copy
/// of another program under the same name elsewhere is none of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustedPrograms {
    /// The `penssh` commands: `penssh-cli.exe` next to the app and `penssh.exe` in the copy
    /// folder.
    pub commands: Vec<PathBuf>,
    /// `penssh-askpass.exe` next to each command.
    pub askpass: Vec<PathBuf>,
    /// The ssh of Windows, `<System32>\OpenSSH\ssh.exe`.
    pub ssh: Option<PathBuf>,
}

impl TrustedPrograms {
    /// The programs from the `penssh` commands' paths and the ssh of Windows.
    ///
    /// @param commands the `penssh` commands.
    /// @param ssh the ssh of Windows, or None.
    /// @return them; a helper is next to each command.
    pub fn new(commands: Vec<PathBuf>, ssh: Option<PathBuf>) -> TrustedPrograms {
        let askpass = commands
            .iter()
            .filter_map(|command| command.parent())
            .map(|folder| folder.join(ASKPASS_EXE))
            .collect();
        TrustedPrograms {
            commands,
            askpass,
            ssh,
        }
    }

    /// Tells whether a process is one of PenSSH's `penssh` commands.
    ///
    /// @param image the process's image path.
    /// @return true when it is.
    pub fn is_command(&self, image: Option<&str>) -> bool {
        self.commands
            .iter()
            .any(|command| is_same_program(image, Some(command)))
    }

    /// Tells whether a process is one of PenSSH's askpass helpers.
    ///
    /// @param image the process's image path.
    /// @return true when it is.
    pub fn is_askpass(&self, image: Option<&str>) -> bool {
        self.askpass
            .iter()
            .any(|helper| is_same_program(image, Some(helper)))
    }
}

/// Tells whether a process's image path is a trusted program's file. Both are made canonical
/// when they exist (long names, no `\\?\` difference), then compared ignoring case.
///
/// @param image the process's image path, as Windows tells it.
/// @param trusted the program's path, or None when PenSSH does not know it.
/// @return true for the same file.
pub fn is_same_program(image: Option<&str>, trusted: Option<&Path>) -> bool {
    let (Some(image), Some(trusted)) = (image, trusted) else {
        return false;
    };
    comparable_path(Path::new(image)) == comparable_path(trusted)
}

/// A path in the form [`is_same_program`] compares: canonical when the file exists, without the
/// `\\?\` prefix, with backslashes, in lower case.
///
/// @param path the path.
/// @return the text to compare.
pub(super) fn comparable_path(path: &Path) -> String {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = canonical.to_string_lossy().replace('/', "\\");
    let plain = text
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| text.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or(text);
    plain.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::TrustedPrograms;
    use std::path::PathBuf;

    #[test]
    fn programs_from_the_copy_folder_fit_and_the_same_names_elsewhere_do_not() {
        let copy_folder = PathBuf::from(r"C:\Users\dev\AppData\Local\penssh\cli");
        let trusted = TrustedPrograms::new(
            vec![
                PathBuf::from(r"D:\Apps\PenSSH\penssh-cli.exe"),
                copy_folder.join("penssh.exe"),
            ],
            None,
        );
        assert!(trusted.is_command(Some(r"C:\Users\dev\AppData\Local\penssh\cli\penssh.exe")));
        assert!(trusted.is_command(Some(r"d:\apps\penssh\PENSSH-CLI.EXE")));
        assert!(trusted.is_askpass(Some(
            r"C:\Users\dev\AppData\Local\penssh\cli\penssh-askpass.exe"
        )));
        assert!(trusted.is_askpass(Some(r"D:\Apps\PenSSH\penssh-askpass.exe")));
        assert!(!trusted.is_command(Some(r"E:\Other\cli\penssh.exe")));
        assert!(!trusted.is_askpass(Some(r"E:\Other\cli\penssh-askpass.exe")));
        assert!(!trusted.is_command(None));
        // The app is not the command.
        assert!(!trusted.is_command(Some(r"D:\Apps\PenSSH\penssh.exe")));
    }
}
