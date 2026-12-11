//! What a `penssh` command works with: the user's files and pipes ([`Places`]), the things it
//! does to the system ([`System`]: the control pipe, starting PenSSH, running ssh) and its
//! output. Tests give every command fakes of each.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use penssh_core::other_programs::control::{ControlAnswer, ControlError, ControlRequest};
use penssh_core::other_programs::system_ssh::SshVersion;
use penssh_core::profiles::store::KeySources;

/// How long `penssh ssh` and `penssh open` wait for a PenSSH they started to open its control
/// pipe.
pub const START_WAIT: Duration = Duration::from_secs(15);

/// The askpass helper's file name, next to the `penssh` command.
pub const ASKPASS_FILE: &str = "penssh-askpass.exe";

/// The files, folders, pipes and programs of this Windows user.
#[derive(Debug, Clone)]
pub struct Places {
    /// `%APPDATA%\penssh\profiles.toml`, or None when `APPDATA` is not set.
    pub profiles_file: Option<PathBuf>,
    /// Where profiles written by an older PenSSH find their key file.
    pub key_sources: KeySources,
    /// The user folder, for `~`.
    pub home: Option<PathBuf>,
    /// The public key folder, `%LOCALAPPDATA%\penssh\public`.
    pub public_dir: Option<PathBuf>,
    /// The generated ssh config, named in the help.
    pub ssh_config: Option<PathBuf>,
    /// The control pipe, with the test pipe suffix of a debug build.
    pub control_pipe: String,
    /// The agent pipe for other programs, with the test pipe suffix of a debug build.
    pub agent_pipe: String,
    /// `<System32>\OpenSSH\ssh.exe`, or None when the OpenSSH Client of Windows is missing.
    pub system_ssh: Option<PathBuf>,
    /// The PenSSH app to start, or None when this program's own path is unknown.
    pub app_exe: Option<PathBuf>,
    /// This `penssh` command, by its full path, for ssh's `KnownHostsCommand`; None when unknown.
    pub command_exe: Option<PathBuf>,
    /// `penssh-askpass.exe` next to this command, for the password profiles of `penssh ssh`;
    /// None when this command's own path is unknown.
    pub askpass_exe: Option<PathBuf>,
    /// The named mutex held while PenSSH is started: `Local\penssh-start-<user>`.
    pub start_mutex: String,
    /// How long to wait for a started PenSSH: [`START_WAIT`].
    pub start_wait: Duration,
}

impl Places {
    /// The places of this Windows user and process.
    ///
    /// @return the places.
    pub fn from_environment() -> Places {
        let command_exe = std::env::current_exe().ok();
        let app_exe = command_exe.as_deref().and_then(app_exe_for);
        Places {
            profiles_file: penssh_core::paths::profiles_file(),
            key_sources: KeySources::from_environment(),
            home: penssh_core::paths::home_dir(),
            public_dir: penssh_core::paths::public_keys_dir(),
            ssh_config: penssh_core::other_programs::generated_config_file(),
            control_pipe: penssh_core::pipe_names::control_pipe(),
            agent_pipe: penssh_core::agent::pipe::pipe_name(),
            system_ssh: penssh_core::other_programs::system_ssh::find(),
            app_exe,
            askpass_exe: command_exe
                .as_deref()
                .and_then(Path::parent)
                .map(|folder| folder.join(ASKPASS_FILE)),
            command_exe,
            start_mutex: penssh_core::pipe_names::start_mutex(),
            start_wait: START_WAIT,
        }
    }
}

/// The PenSSH app next to this command: `penssh.exe` in the folder above `cli` in the package,
/// or in the command's own folder in a build from source (where both are in `target\<profile>`).
///
/// @param command_exe this command's own path.
/// @return the app's path, or None when the path has no folder.
pub fn app_exe_for(command_exe: &Path) -> Option<PathBuf> {
    let folder = command_exe.parent()?;
    let in_cli = folder
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("cli"));
    let app_folder = if in_cli { folder.parent()? } else { folder };
    Some(app_folder.join("penssh.exe"))
}

/// The held start lock; dropping it lets the next command take it.
pub struct StartLock {
    release: Option<Box<dyn FnOnce()>>,
}

impl StartLock {
    /// Makes a held lock.
    ///
    /// @param release lets the lock go; called once, when the lock is dropped.
    /// @return the lock.
    pub fn new(release: impl FnOnce() + 'static) -> StartLock {
        StartLock {
            release: Some(Box::new(release)),
        }
    }
}

impl Drop for StartLock {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

/// What a command does outside its own process.
pub trait System {
    /// Asks the running PenSSH one thing through its control pipe.
    ///
    /// @param pipe the control pipe's name.
    /// @param request the request.
    /// @param answer_time how long to wait for the pipe and the answer.
    /// @return the answer, or why there is none.
    fn ask(
        &self,
        pipe: &str,
        request: &ControlRequest,
        answer_time: Duration,
    ) -> Result<ControlAnswer, ControlError>;

    /// Starts the PenSSH app and does not wait for it.
    ///
    /// @param exe the app.
    /// @param minimized true to start it minimized, without taking the focus.
    /// @return an error when it could not be started.
    fn start_app(&self, exe: &Path, minimized: bool) -> io::Result<()>;

    /// Runs ssh with the console's input and output and waits for it. Right after it starts,
    /// PenSSH is told its process id and profile ([`ControlRequest::SshStarted`]); when PenSSH
    /// answers that a prompt opened for it, "penssh: Waiting for approval in PenSSH..." goes to
    /// standard error at once ([`crate::ssh::watch`]).
    ///
    /// @param ssh the ssh program, by its full path.
    /// @param args its arguments.
    /// @param env variables added to ssh's environment only (never a secret): the askpass
    ///   helper of a password profile.
    /// @param watch what PenSSH is told about it.
    /// @return ssh's exit code and process id, or an error when it could not be started.
    fn run_ssh(
        &self,
        ssh: &Path,
        args: &[String],
        env: &[(String, String)],
        watch: &SshWatch,
    ) -> io::Result<SshRun>;

    /// The version of an ssh program (`ssh -V`).
    ///
    /// @param ssh the ssh program.
    /// @return the version, or None when it cannot be told.
    fn ssh_version(&self, ssh: &Path) -> Option<SshVersion>;

    /// Lets PenSSH bring its window to the front (Windows allows that only when the program in
    /// front allows it). Nothing happens when this program is not in front itself.
    ///
    /// @param pid PenSSH's process id.
    fn allow_foreground(&self, pid: u32);

    /// Waits a moment between two tries.
    ///
    /// @param time how long.
    fn sleep(&self, time: Duration);

    /// Takes the per-user start lock, so only one command at a time checks for PenSSH, starts
    /// it and waits for it.
    ///
    /// @param name the named mutex (`pipe_names::start_mutex`).
    /// @param wait how long to wait for another command to let it go.
    /// @return the held lock, None when the wait ran out, or an error when the mutex could not
    ///   be made.
    fn lock_start(&self, name: &str, wait: Duration) -> io::Result<Option<StartLock>>;
}

/// What PenSSH is told about an ssh that `penssh ssh` starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshWatch {
    /// The control pipe.
    pub pipe: String,
    /// The host as the caller gave it.
    pub host: String,
    /// The remote command, if any, as one line.
    pub command: Option<String>,
}

/// How an ssh run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SshRun {
    /// Its exit code (255 for a process killed without one).
    pub code: i32,
    /// Its process id.
    pub pid: u32,
}

/// Everything a command needs.
pub struct Context<'a> {
    pub places: Places,
    pub system: &'a dyn System,
    /// Standard output: what the command was asked for (lists, JSON, the help).
    pub out: &'a mut dyn Write,
    /// Standard error: the `penssh: ` lines.
    pub err: &'a mut dyn Write,
}

impl Context<'_> {
    /// Writes one `penssh: ` line to standard error, in ASCII. A console that is gone is not an
    /// error worth stopping for.
    ///
    /// @param message the line after `penssh: `.
    pub fn say(&mut self, message: &str) {
        let _ = writeln!(self.err, "penssh: {}", crate::output::ascii_line(message));
        let _ = self.err.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::app_exe_for;
    use std::path::{Path, PathBuf};

    #[test]
    fn the_app_is_above_cli_in_the_package_and_next_to_the_command_in_a_build() {
        assert_eq!(
            app_exe_for(Path::new(r"C:\Apps\PenSSH\cli\penssh.exe")),
            Some(PathBuf::from(r"C:\Apps\PenSSH\penssh.exe"))
        );
        assert_eq!(
            app_exe_for(Path::new(r"C:\Apps\PenSSH\CLI\penssh.exe")),
            Some(PathBuf::from(r"C:\Apps\PenSSH\penssh.exe"))
        );
        assert_eq!(
            app_exe_for(Path::new(r"E:\penssh\target\debug\penssh-cli.exe")),
            Some(PathBuf::from(r"E:\penssh\target\debug\penssh.exe"))
        );
    }
}
