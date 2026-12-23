//! Starting the PenSSH app on its own: by the `penssh` command, and by the old version after an
//! update (docs/spec.md, Milestones 11 and 19).

use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use super::MINIMIZED_ARGUMENT;

// A debug build of the app is a console program: it must not get the caller's console, nor its
// Ctrl+C.
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
// Lets the app outlive a job that ends with the program that ran `penssh` (an AI tool's
// shell); not every job allows it, so the start is tried again without it.
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Starts the app, which runs on when the caller ends.
pub fn start_app(exe: &Path, minimized: bool) -> io::Result<Child> {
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
            // winit shows its window with its own ShowWindow flags, so the app minimizes itself
            // when asked.
            command.arg(MINIMIZED_ARGUMENT);
        }
        command.spawn()
    };
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    start(flags | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(flags))
}
