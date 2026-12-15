//! What a `penssh` command works with: the user's files and pipes ([`Places`]), the things it
//! does to the system ([`System`]: the control pipe, starting PenSSH, running ssh) and its
//! output. Tests give every command fakes of each.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use penssh_core::other_programs::command_copy::{self, AppNote};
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
    /// The PenSSH app to start: found, gone, or unknown ([`app_lookup`]).
    pub app_exe: AppLookup,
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
        let app_exe = command_exe.as_deref().map_or(AppLookup::NoNote, app_lookup);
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

/// Where the PenSSH app is, for starting it: `Found(path)`, `Gone(path)` (the app named is not
/// there) or `NoNote` (this command does not know).
pub type AppLookup = AppNote;

/// Finds the PenSSH app of this command. `penssh-cli.exe` (the zip folder, or `target\<profile>`
/// of a build from source) has the app next to itself; any other name is the copy that Add to
/// PATH made (`penssh.exe` in `%LOCALAPPDATA%\penssh\cli`), which finds the app through the note
/// next to it and never takes the `penssh.exe` next to itself, which is itself.
///
/// @param command_exe this command's own path.
/// @return where the app is.
pub fn app_lookup(command_exe: &Path) -> AppLookup {
    let is_source = command_exe.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .eq_ignore_ascii_case(command_copy::SOURCE_COMMAND)
    });
    if !is_source {
        return command_copy::read_app_note(command_exe);
    }
    let Some(folder) = command_exe.parent() else {
        return AppLookup::NoNote;
    };
    let app = folder.join("penssh.exe");
    if app.is_file() {
        AppLookup::Found(app)
    } else {
        AppLookup::Gone(app)
    }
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
    use super::{AppLookup, app_lookup};
    use penssh_core::other_programs::command_copy::APP_NOTE;
    use std::path::PathBuf;

    /// A new empty folder under the temp folder, removed when dropped (also after a failed
    /// assert).
    struct TempFolder(PathBuf);

    impl TempFolder {
        /// Makes the folder.
        ///
        /// @param name a name for the folder.
        /// @return the folder.
        fn new(name: &str) -> TempFolder {
            let folder = std::env::temp_dir().join(format!(
                "penssh-test-cli-lookup-{name}-{}",
                penssh_core::profiles::new_id(&[])
            ));
            std::fs::create_dir_all(&folder).unwrap();
            TempFolder(folder)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn penssh_cli_exe_finds_the_app_next_to_itself() {
        let temp = TempFolder::new("source");
        let folder = &temp.0;
        let command = folder.join("PENSSH-CLI.exe");
        let app = folder.join("penssh.exe");
        assert_eq!(app_lookup(&command), AppLookup::Gone(app.clone()));
        std::fs::write(&app, b"").unwrap();
        assert_eq!(app_lookup(&command), AppLookup::Found(app));
        // A note next to penssh-cli.exe is not read.
        std::fs::write(folder.join(APP_NOTE), "C:\\Other\\penssh.exe\n").unwrap();
        assert_eq!(
            app_lookup(&command),
            AppLookup::Found(folder.join("penssh.exe"))
        );
    }

    #[test]
    fn the_copy_finds_the_app_through_its_note() {
        let temp = TempFolder::new("copy");
        let folder = &temp.0;
        let copy_folder = folder.join("cli");
        std::fs::create_dir_all(&copy_folder).unwrap();
        let command = copy_folder.join("penssh.exe");
        std::fs::write(&command, b"").unwrap();
        // Without a note: unknown, never the penssh.exe next to itself.
        assert_eq!(app_lookup(&command), AppLookup::NoNote);

        let app = folder.join("PenSSH").join("penssh.exe");
        std::fs::write(copy_folder.join(APP_NOTE), format!("{}\n", app.display())).unwrap();
        assert_eq!(app_lookup(&command), AppLookup::Gone(app.clone()));
        std::fs::create_dir_all(folder.join("PenSSH")).unwrap();
        std::fs::write(&app, b"").unwrap();
        assert_eq!(app_lookup(&command), AppLookup::Found(app));
    }
}
