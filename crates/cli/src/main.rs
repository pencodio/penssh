//! `penssh`: PenSSH's profiles from the command line (docs/spec.md, Milestone 11, "penssh and
//! penssh-askpass"). A console program of its own, built and shipped as `penssh-cli.exe` next to
//! the app; Add to PATH copies it as `penssh.exe` into `%LOCALAPPDATA%\penssh\cli` (Milestone
//! 17). It reads PenSSH's files and talks to the running PenSSH through its control pipe; keys
//! and passwords never pass through it.
//!
//! All output is ASCII. Every exit of PenSSH's own (2 to 12) ends with a `penssh: ` line on
//! stderr.

mod commands;
mod context;
mod exit;
mod host_key;
mod list;
mod open;
mod output;
mod profiles;
mod request;
mod running;
mod ssh;
mod ssh_args;
mod status;
#[cfg(test)]
mod test_support;

use std::io;
use std::path::Path;
use std::time::Duration;

use penssh_core::other_programs::control::{ControlAnswer, ControlError, ControlRequest};

use context::{Context, Places, SshRun, SshWatch, StartLock, System};
use penssh_core::other_programs::system_ssh::SshVersion;

/// The system as it is: the real control pipe, processes and console.
struct RealSystem;

/// `CreateProcess` flags for the started app: no console of ours (a debug build of the app is a
/// console program), and Ctrl+C in this console does not reach it.
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
/// Lets the app outlive a job that ends with the program that ran `penssh` (an AI tool's
/// shell); not every job allows it, so the start is tried again without it.
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

impl System for RealSystem {
    fn ask(
        &self,
        pipe: &str,
        request: &ControlRequest,
        answer_time: Duration,
    ) -> Result<ControlAnswer, ControlError> {
        penssh_core::other_programs::control::ask_blocking(pipe, request, answer_time)
    }

    fn start_app(&self, exe: &Path, minimized: bool) -> io::Result<()> {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        let start = |flags: u32| {
            let mut command = Command::new(exe);
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(flags);
            if let Some(folder) = exe.parent() {
                command.current_dir(folder);
            }
            if minimized {
                // winit shows its window with its own ShowWindow flags, so the app minimizes
                // itself when asked.
                command.arg(penssh_core::other_programs::MINIMIZED_ARGUMENT);
            }
            // The app runs on by itself; it is not waited for.
            command.spawn().map(drop)
        };
        let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
        start(flags | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(flags))
    }

    fn run_ssh(
        &self,
        ssh: &Path,
        args: &[String],
        env: &[(String, String)],
        watch: &SshWatch,
    ) -> io::Result<SshRun> {
        leave_console_keys_to_ssh();
        let mut command = std::process::Command::new(ssh);
        command.args(args);
        for (name, value) in env {
            command.env(name, value);
        }
        let mut child = command.spawn()?;
        let pid = child.id();
        let watch = watch.clone();
        // The watch ends with this process; it only prints one line.
        let _ = std::thread::Builder::new().spawn(move || {
            let ask = |pipe: &str, request: &ControlRequest, time: Duration| {
                penssh_core::other_programs::control::ask_blocking(pipe, request, time)
            };
            ssh::watch(&ask, &watch, pid, &mut io::stderr());
        });
        let status = child.wait()?;
        Ok(SshRun {
            // A process killed without an exit code reads as ssh's own failure.
            code: status.code().unwrap_or(ssh::SSH_FAILED),
            pid,
        })
    }

    fn ssh_version(&self, ssh: &Path) -> Option<SshVersion> {
        penssh_core::other_programs::system_ssh::version_of(ssh)
    }

    fn lock_start(&self, name: &str, wait: Duration) -> io::Result<Option<StartLock>> {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{
            CreateMutexW, ReleaseMutex, WaitForSingleObject,
        };

        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 name that outlives the call; no security
        // attributes (the default: this user), not owned at creation.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        if mutex.is_null() {
            return Err(io::Error::last_os_error());
        }
        let milliseconds = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: `mutex` is the valid handle made above.
        let waited = unsafe { WaitForSingleObject(mutex, milliseconds) };
        // A command that ended while it held the lock leaves it abandoned: it is ours now.
        if waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED {
            return Ok(Some(StartLock::new(move || {
                // SAFETY: this thread owns the mutex it waited for.
                unsafe {
                    ReleaseMutex(mutex);
                }
                // SAFETY: the handle is still open and closed only here.
                unsafe {
                    CloseHandle(mutex);
                }
            })));
        }
        // SAFETY: the handle is still open and closed only here.
        unsafe {
            CloseHandle(mutex);
        }
        Ok(None)
    }

    fn allow_foreground(&self, pid: u32) {
        // SAFETY: a plain call with a number; a refusal (this program is not in front) only
        // means Windows may flash PenSSH's taskbar button instead.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
        }
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// Handles Ctrl+C and Ctrl+Break for this process while ssh runs: ssh gets them as it would
/// without `penssh`, and `penssh` stays to return ssh's exit code. (Ignoring them with a null
/// handler would pass the ignoring on to ssh.)
///
/// @param control_type the console event.
/// @return TRUE for Ctrl+C and Ctrl+Break (handled: this process does not end), FALSE otherwise.
unsafe extern "system" fn keep_running(control_type: u32) -> windows_sys::core::BOOL {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};

    if control_type == CTRL_C_EVENT || control_type == CTRL_BREAK_EVENT {
        1
    } else {
        0
    }
}

/// Installs [`keep_running`]. A console that refuses it only means Ctrl+C ends `penssh` too.
fn leave_console_keys_to_ssh() {
    // SAFETY: `keep_running` is a plain function that lives as long as the process and touches
    // no memory; adding a handler has no other effect.
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(keep_running), 1);
    }
}

fn main() {
    let mut args: Vec<String> = Vec::new();
    for arg in std::env::args_os().skip(1) {
        match arg.into_string() {
            Ok(text) => args.push(text),
            Err(_) => {
                eprintln!("penssh: an argument is not valid text.");
                std::process::exit(exit::Exit::WrongArguments.code());
            }
        }
    }
    let system = RealSystem;
    let mut out = io::stdout();
    let mut err = io::stderr();
    let code = {
        let mut context = Context {
            places: Places::from_environment(),
            system: &system,
            out: &mut out,
            err: &mut err,
        };
        commands::run(&mut context, &args)
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::RealSystem;
    use crate::context::System;

    #[test]
    fn the_start_lock_is_held_by_one_command_at_a_time() {
        let name = format!(
            r"Local\penssh-start-test-{}",
            penssh_core::profiles::new_id(&[])
        );
        let held = RealSystem
            .lock_start(&name, Duration::from_millis(50))
            .unwrap();
        assert!(held.is_some());
        // Another command (thread) waits and gets nothing while the lock is held...
        let other = name.clone();
        let waited = std::thread::spawn(move || {
            RealSystem
                .lock_start(&other, Duration::from_millis(50))
                .unwrap()
                .is_some()
        })
        .join()
        .unwrap();
        assert!(!waited);
        // ...and gets it once the first lets it go.
        drop(held);
        let other = name;
        let waited = std::thread::spawn(move || {
            RealSystem
                .lock_start(&other, Duration::from_millis(50))
                .unwrap()
                .is_some()
        })
        .join()
        .unwrap();
        assert!(waited);
    }
}
