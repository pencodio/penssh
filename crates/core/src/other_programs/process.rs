//! Who asks (docs/spec.md, Milestone 11, "Access control", "Who asks"): the process that opened a
//! pipe, its parents up to the program the user knows, and what the prompt shows of them.
//!
//! The walk reads a [`ProcessSource`]: [`SystemProcesses`] is a Toolhelp snapshot of Windows,
//! tests use a table of their own. None of this is a security boundary: a program of the same
//! Windows user can fake every part of it. It only helps the user recognise who is asking.

use std::collections::HashMap;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

/// The most parents the walk follows.
pub const MAX_STEPS: usize = 16;

/// How a parent that no longer runs is shown: Windows keeps no name for an ended process.
pub const ENDED: &str = "(ended)";

/// The programs that only pass a request on: the walk goes past them to the program the user
/// knows. The `penssh` command is told apart by its path ([`is_penssh_command`]).
pub const PASS_THROUGH: [&str; 13] = [
    "ssh.exe",
    "scp.exe",
    "sftp.exe",
    "penssh-askpass.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "bash.exe",
    "sh.exe",
    "zsh.exe",
    "git.exe",
    "conhost.exe",
    "OpenConsole.exe",
];

/// The programs that make connections: the first of them in a chain is the request's ssh.
pub const SSH_PROGRAMS: [&str; 3] = ["ssh.exe", "scp.exe", "sftp.exe"];

/// One process as the Toolhelp snapshot lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    /// The parent's process id; the parent may have ended, and its id may be reused.
    pub parent: u32,
    /// The exe's file name: `ssh.exe`.
    pub name: String,
}

/// What the walk can learn about processes.
pub trait ProcessSource {
    /// A running process.
    ///
    /// @param pid the process id.
    /// @return the process, or None when no process has that id.
    fn entry(&self, pid: u32) -> Option<ProcessEntry>;

    /// When a process started, in 100 ns steps since 1601 (a Windows `FILETIME`).
    ///
    /// @param pid the process id.
    /// @return the start time, or None when Windows does not tell.
    fn started(&self, pid: u32) -> Option<u64>;

    /// A process's full image path.
    ///
    /// @param pid the process id.
    /// @return the path, or None when Windows does not tell.
    fn image_path(&self, pid: u32) -> Option<String>;

    /// A process's own command line.
    ///
    /// @param pid the process id.
    /// @return the command line, or None when Windows refuses.
    fn command_line(&self, pid: u32) -> Option<String>;
}

/// Tells whether a name is in a list, ignoring case.
///
/// @param list the names.
/// @param name the exe's file name.
/// @return true when the list has it.
fn listed(list: &[&str], name: &str) -> bool {
    list.iter().any(|entry| entry.eq_ignore_ascii_case(name))
}

/// Tells whether a process is the `penssh` command: `penssh-cli.exe` (next to the app), or
/// `penssh.exe` in a folder named `cli` (the copy in `%LOCALAPPDATA%\penssh\cli`, or a PenSSH
/// 0.1.0 package). The app itself is `penssh.exe` too, in another folder.
///
/// @param name the exe's file name.
/// @param path its full image path, when known.
/// @return true for the command.
pub fn is_penssh_command(name: &str, path: Option<&str>) -> bool {
    if name.eq_ignore_ascii_case("penssh-cli.exe") {
        return true;
    }
    if !name.eq_ignore_ascii_case("penssh.exe") {
        return false;
    }
    path.and_then(|path| std::path::Path::new(path).parent())
        .and_then(|folder| folder.file_name())
        .is_some_and(|folder| folder.to_string_lossy().eq_ignore_ascii_case("cli"))
}

/// One step of the chain, as "Started by" shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainLink {
    pub pid: u32,
    /// The exe's file name: `bash.exe`.
    pub name: String,
}

/// The program a request is shown for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The exe's file name, or "(ended)" when nothing of the chain could be read.
    pub name: String,
    /// The full image path, when Windows tells it.
    pub path: Option<String>,
    /// Its process id, None for "(ended)".
    pub pid: Option<u32>,
    /// When it started, in 100 ns steps since 1601.
    pub started: Option<u64>,
    /// Its own command line, when Windows tells it.
    pub command_line: Option<String>,
}

impl Program {
    /// What grants are kept for: the full image path, ignoring case, or the name when the path
    /// is unknown.
    ///
    /// @return the key.
    pub fn grant_key(&self) -> String {
        self.path.as_deref().unwrap_or(&self.name).to_lowercase()
    }
}

/// Who asks: the chain from the pipe client up and the program found in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requester {
    /// The pipe client's process id.
    pub client: u32,
    /// The processes from the pipe client up, as far as the walk went.
    pub links: Vec<ChainLink>,
    /// True when the walk ended at a parent that no longer runs.
    pub ended: bool,
    /// True when the chain reaches this running PenSSH: its own request, never asked.
    pub own: bool,
    /// The program the user is asked about.
    pub program: Program,
    /// The first `ssh.exe`, `scp.exe` or `sftp.exe` of the chain, whose requests `penssh ssh`
    /// follows.
    pub ssh_pid: Option<u32>,
    /// The command line of that ssh, for the host it connects to.
    pub ssh_command_line: Option<String>,
    /// True when the pipe client's parent is the `penssh` command (`penssh ssh` started it).
    pub started_by_penssh: bool,
}

impl Requester {
    /// The "Started by" line: "ssh.exe ← bash.exe ← claude.exe", with "(ended)" after a parent
    /// that no longer runs. A `penssh` command that ssh runs itself (`penssh host-key`) is left
    /// out at the start, so the line starts at the ssh.
    ///
    /// @return the line.
    pub fn chain_text(&self) -> String {
        let mut names: Vec<&str> = self.links.iter().map(|link| link.name.as_str()).collect();
        let starts_with_command = names.len() >= 2
            && names
                .get(1)
                .is_some_and(|second| listed(&SSH_PROGRAMS, second))
            && names
                .first()
                .is_some_and(|first| first.to_lowercase().starts_with("penssh"));
        if starts_with_command {
            names.remove(0);
        }
        if self.ended {
            names.push(ENDED);
        }
        names.join(" \u{2190} ")
    }
}

/// Walks from a pipe client up to the program the user knows (docs/spec.md, "Who asks"): at most
/// [`MAX_STEPS`] steps; a parent that started after its child is a reused id and ends the walk; a
/// parent that no longer runs ends it too and is shown as "(ended)". The program is the first
/// process that is not in [`PASS_THROUGH`] and not the `penssh` command; when the walk ends
/// first, the last process found.
///
/// @param source the processes.
/// @param client the pipe client's process id.
/// @param own this running PenSSH's process id, or None (tests that serve pipes themselves).
/// @return who asks.
pub fn walk(source: &dyn ProcessSource, client: u32, own: Option<u32>) -> Requester {
    let mut links: Vec<ChainLink> = Vec::new();
    let mut ended = false;
    let mut is_own = false;
    let mut found: Option<u32> = None;
    let mut ssh_pid: Option<u32> = None;
    let mut started_by_penssh = false;
    let mut current = client;
    let mut child_started: Option<u64> = None;
    for _ in 0..MAX_STEPS {
        // The start times come first: an id reused by a process that started after the child,
        // PenSSH included, is not the child's parent.
        let started = source.started(current);
        if let (Some(child), Some(parent)) = (child_started, started)
            && parent > child
        {
            ended = true;
            break;
        }
        if own == Some(current) {
            is_own = true;
            break;
        }
        let Some(entry) = source.entry(current) else {
            ended = !links.is_empty();
            break;
        };
        let path = if entry.name.eq_ignore_ascii_case("penssh.exe") {
            source.image_path(current)
        } else {
            None
        };
        let command = is_penssh_command(&entry.name, path.as_deref());
        if links.len() == 1 && command {
            started_by_penssh = true;
        }
        if ssh_pid.is_none() && listed(&SSH_PROGRAMS, &entry.name) {
            ssh_pid = Some(current);
        }
        links.push(ChainLink {
            pid: current,
            name: entry.name.clone(),
        });
        if !command && !listed(&PASS_THROUGH, &entry.name) {
            found = Some(current);
            break;
        }
        child_started = started;
        if entry.parent == 0 || entry.parent == current {
            break;
        }
        current = entry.parent;
    }
    let program_pid = found.or_else(|| links.last().map(|link| link.pid));
    let program = match program_pid {
        Some(pid) => Program {
            name: links
                .iter()
                .find(|link| link.pid == pid)
                .map_or_else(|| ENDED.to_owned(), |link| link.name.clone()),
            path: source.image_path(pid),
            pid: Some(pid),
            started: source.started(pid),
            command_line: source.command_line(pid),
        },
        None => Program {
            name: ENDED.to_owned(),
            path: None,
            pid: None,
            started: None,
            command_line: None,
        },
    };
    Requester {
        client,
        links,
        ended,
        own: is_own,
        program,
        ssh_command_line: ssh_pid.and_then(|pid| source.command_line(pid)),
        ssh_pid,
        started_by_penssh,
    }
}

/// A `FILETIME` value (100 ns steps since 1601) as seconds since 1970.
///
/// @param filetime the value.
/// @return the seconds.
pub fn filetime_to_unix(filetime: u64) -> i64 {
    let seconds = i64::try_from(filetime / 10_000_000).unwrap_or(i64::MAX);
    seconds - 11_644_473_600
}

/// No processes at all: the walk of a client whose snapshot could not be taken.
pub struct NoProcesses;

impl ProcessSource for NoProcesses {
    fn entry(&self, _pid: u32) -> Option<ProcessEntry> {
        None
    }

    fn started(&self, _pid: u32) -> Option<u64> {
        None
    }

    fn image_path(&self, _pid: u32) -> Option<String> {
        None
    }

    fn command_line(&self, _pid: u32) -> Option<String> {
        None
    }
}

/// The processes of Windows, as one Toolhelp snapshot.
pub struct SystemProcesses {
    entries: HashMap<u32, ProcessEntry>,
}

impl SystemProcesses {
    /// Takes a snapshot of the running processes.
    ///
    /// @return the snapshot, or the Win32 error.
    pub fn snapshot() -> io::Result<SystemProcesses> {
        // SAFETY: a plain call; the returned handle is owned below.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid handle that nothing else owns.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entries = HashMap::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0),
            ..PROCESSENTRY32W::default()
        };
        // SAFETY: the snapshot handle is open and `entry` has its size set.
        let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &raw mut entry) } != 0;
        while more {
            let length = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(entry.szExeFile.get(..length).unwrap_or(&[]));
            entries.insert(
                entry.th32ProcessID,
                ProcessEntry {
                    pid: entry.th32ProcessID,
                    parent: entry.th32ParentProcessID,
                    name,
                },
            );
            // SAFETY: as for Process32FirstW.
            more = unsafe { Process32NextW(snapshot.as_raw_handle(), &raw mut entry) } != 0;
        }
        Ok(SystemProcesses { entries })
    }

    /// Opens a process to read its times, path and command line.
    ///
    /// @param pid the process id.
    /// @return the handle, or None when Windows refuses.
    fn open(pid: u32) -> Option<OwnedHandle> {
        // SAFETY: a plain call; the returned handle is owned below.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` is a valid process handle that nothing else owns.
        Some(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

/// Tells whether a process still runs.
///
/// @param pid the process id.
/// @return true while a process with that id runs.
pub fn is_running(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::STILL_ACTIVE;
    use windows_sys::Win32::System::Threading::GetExitCodeProcess;

    let Some(process) = SystemProcesses::open(pid) else {
        return false;
    };
    let mut code: u32 = 0;
    // SAFETY: the handle is open and `code` lives for the call.
    let read = unsafe { GetExitCodeProcess(process.as_raw_handle(), &raw mut code) };
    read != 0 && i32::try_from(code).ok() == Some(STILL_ACTIVE)
}

/// When a running process started, in 100 ns steps since 1601: with its id, it names one process
/// exactly.
///
/// @param pid the process id.
/// @return the start time, or None when it cannot be read.
pub fn started_of(pid: u32) -> Option<u64> {
    let process = SystemProcesses::open(pid)?;
    let empty = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (empty, empty, empty, empty);
    // SAFETY: the handle is open; the four FILETIMEs live for the call.
    let read = unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    };
    (read != 0)
        .then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

/// The full image path of a running process.
///
/// @param pid the process id.
/// @return the path, or None when it cannot be read.
pub fn image_path_of(pid: u32) -> Option<String> {
    let process = SystemProcesses::open(pid)?;
    let mut buffer = vec![0_u16; 32_768];
    let mut length = u32::try_from(buffer.len()).unwrap_or(0);
    // SAFETY: the handle is open; `buffer` has room for `length` units.
    let read = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            buffer.as_mut_ptr(),
            &raw mut length,
        )
    };
    if read == 0 {
        return None;
    }
    let length = usize::try_from(length).ok()?;
    Some(String::from_utf16_lossy(buffer.get(..length)?))
}

impl ProcessSource for SystemProcesses {
    fn entry(&self, pid: u32) -> Option<ProcessEntry> {
        self.entries.get(&pid).cloned()
    }

    fn started(&self, pid: u32) -> Option<u64> {
        started_of(pid)
    }

    fn image_path(&self, pid: u32) -> Option<String> {
        image_path_of(pid)
    }

    fn command_line(&self, pid: u32) -> Option<String> {
        let process = SystemProcesses::open(pid)?;
        read_command_line(process.as_raw_handle())
    }
}

/// Reads a process's command line (`NtQueryInformationProcess` with
/// `ProcessCommandLineInformation`).
///
/// @param process an open process handle with limited query access.
/// @return the command line, or None when Windows refuses.
fn read_command_line(process: HANDLE) -> Option<String> {
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::UNICODE_STRING;

    let mut needed: u32 = 0;
    // A first call with no room says how much is needed.
    // SAFETY: a null buffer of length 0 is allowed; `needed` lives for the call.
    unsafe {
        NtQueryInformationProcess(
            process,
            ProcessCommandLineInformation,
            std::ptr::null_mut(),
            0,
            &raw mut needed,
        );
    }
    let bytes = usize::try_from(needed).ok()?;
    if bytes < std::mem::size_of::<UNICODE_STRING>() || bytes > 1024 * 1024 {
        return None;
    }
    // u64 units keep the UNICODE_STRING at its start aligned.
    let mut buffer = vec![0_u64; bytes.div_ceil(8)];
    let length = u32::try_from(buffer.len() * 8).ok()?;
    // SAFETY: `buffer` has room for `length` bytes and lives for the call.
    let status = unsafe {
        NtQueryInformationProcess(
            process,
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast(),
            length,
            &raw mut needed,
        )
    };
    if status < 0 {
        return None;
    }
    let header = buffer.as_ptr().cast::<UNICODE_STRING>();
    // SAFETY: the call filled the buffer, which starts with a UNICODE_STRING.
    let text = unsafe { *header };
    if text.Buffer.is_null() {
        return None;
    }
    let units = usize::from(text.Length) / 2;
    let start = buffer.as_ptr().cast::<u8>() as usize;
    let end = start + buffer.len() * 8;
    let text_start = text.Buffer as usize;
    // The text must lie inside the buffer the call filled.
    if text_start < start || text_start + units * 2 > end {
        return None;
    }
    // SAFETY: the range was checked to lie inside `buffer`, which lives here.
    let slice = unsafe { std::slice::from_raw_parts(text.Buffer, units) };
    Some(String::from_utf16_lossy(slice))
}

/// Splits a Windows command line into its words, as the C runtime does (`CommandLineToArgvW`'s
/// rules): white space separates words, double quotes group them, backslashes are literal
/// unless they come before a quote.
///
/// @param line the command line.
/// @return the words, the program first.
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut backslashes = 0_usize;
    for character in line.chars() {
        match character {
            '\\' => {
                backslashes += 1;
                in_word = true;
            }
            '"' => {
                word.push_str(&"\\".repeat(backslashes / 2));
                if backslashes % 2 == 1 {
                    word.push('"');
                } else {
                    quoted = !quoted;
                }
                backslashes = 0;
                in_word = true;
            }
            ' ' | '\t' if !quoted => {
                word.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            other => {
                word.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                word.push(other);
                in_word = true;
            }
        }
    }
    word.push_str(&"\\".repeat(backslashes));
    if in_word {
        words.push(word);
    }
    words
}

/// The option letters of ssh that take a value.
const SSH_VALUE_LETTERS: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// The host an `ssh.exe`, `scp.exe` or `sftp.exe` command line connects to, for plain ssh
/// through the generated config (docs/spec.md, "Which profile", 2): the first word that is not
/// an option or an option's value, without `user@`, an `ssh://` prefix or a port.
///
/// @param line the command line.
/// @return the host, or None when there is none.
pub fn ssh_host_of(line: &str) -> Option<String> {
    let words = split_command_line(line);
    let program = words
        .first()
        .and_then(|first| std::path::Path::new(first).file_stem())
        .map(|stem| stem.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    // scp names its files and the remote `host:path` in any order: the remote one counts.
    let copies = program == "scp";
    let mut index = 1;
    let mut destination: Option<&str> = None;
    while let Some(word) = words.get(index) {
        index += 1;
        if word == "--" && !copies {
            destination = words.get(index).map(String::as_str);
            break;
        }
        if !word.starts_with('-') || word == "-" {
            let remote = word
                .split_once(':')
                .is_some_and(|(name, _)| name.chars().count() > 1);
            if copies && !remote {
                continue;
            }
            destination = Some(word);
            break;
        }
        let letters: Vec<char> = word.chars().skip(1).collect();
        for (position, letter) in letters.iter().enumerate() {
            if SSH_VALUE_LETTERS.contains(*letter) {
                if position + 1 == letters.len() {
                    index += 1;
                }
                break;
            }
        }
    }
    let mut host = destination?;
    if let Some(rest) = host.strip_prefix("ssh://") {
        host = rest.split('/').next().unwrap_or(rest);
        if let Some((name, port)) = host.rsplit_once(':')
            && port.chars().all(|character| character.is_ascii_digit())
            && !name.contains(':')
        {
            host = name;
        }
    }
    if let Some((_, after)) = host.rsplit_once('@') {
        host = after;
    }
    // scp and sftp: `host:path`.
    if let Some((name, _)) = host.split_once(':')
        && !name.is_empty()
        && !host.starts_with('[')
    {
        host = name;
    }
    let host = host.trim_matches(|character| character == '[' || character == ']');
    (!host.is_empty()).then(|| host.to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        ENDED, MAX_STEPS, ProcessEntry, ProcessSource, SystemProcesses, filetime_to_unix,
        is_penssh_command, split_command_line, ssh_host_of, walk,
    };
    use std::collections::HashMap;

    /// One process of the test table: (parent, name, started, path, command line).
    pub(crate) type FakeEntry = (u32, String, u64, Option<String>, Option<String>);

    /// A process table for tests, by process id.
    #[derive(Default)]
    pub(crate) struct FakeProcesses {
        pub(crate) table: HashMap<u32, FakeEntry>,
    }

    impl FakeProcesses {
        /// Adds a process.
        pub(crate) fn add(&mut self, pid: u32, parent: u32, name: &str, started: u64) {
            self.table.insert(
                pid,
                (
                    parent,
                    name.to_owned(),
                    started,
                    Some(format!(r"C:\Programs\{name}")),
                    Some(format!("{} --flag", name.trim_end_matches(".exe"))),
                ),
            );
        }

        /// Sets a process's path.
        pub(crate) fn set_path(&mut self, pid: u32, path: &str) {
            if let Some(entry) = self.table.get_mut(&pid) {
                entry.3 = Some(path.to_owned());
            }
        }

        /// Sets a process's command line.
        pub(crate) fn set_command_line(&mut self, pid: u32, line: &str) {
            if let Some(entry) = self.table.get_mut(&pid) {
                entry.4 = Some(line.to_owned());
            }
        }
    }

    impl ProcessSource for FakeProcesses {
        fn entry(&self, pid: u32) -> Option<ProcessEntry> {
            self.table.get(&pid).map(|(parent, name, ..)| ProcessEntry {
                pid,
                parent: *parent,
                name: name.clone(),
            })
        }

        fn started(&self, pid: u32) -> Option<u64> {
            self.table.get(&pid).map(|entry| entry.2)
        }

        fn image_path(&self, pid: u32) -> Option<String> {
            self.table.get(&pid).and_then(|entry| entry.3.clone())
        }

        fn command_line(&self, pid: u32) -> Option<String> {
            self.table.get(&pid).and_then(|entry| entry.4.clone())
        }
    }

    #[test]
    fn the_walk_goes_past_shells_and_ssh_to_the_program() {
        let mut table = FakeProcesses::default();
        table.add(100, 90, "ssh.exe", 50);
        table.add(90, 80, "bash.exe", 40);
        table.add(80, 70, "claude.exe", 30);
        table.add(70, 1, "explorer.exe", 10);
        let requester = walk(&table, 100, Some(4812));
        assert_eq!(requester.program.name, "claude.exe");
        assert_eq!(requester.program.pid, Some(80));
        assert_eq!(
            requester.program.path.as_deref(),
            Some(r"C:\Programs\claude.exe")
        );
        assert_eq!(
            requester.program.command_line.as_deref(),
            Some("claude --flag")
        );
        assert_eq!(requester.ssh_pid, Some(100));
        assert!(!requester.own);
        assert!(!requester.ended);
        assert_eq!(requester.chain_text(), "ssh.exe ← bash.exe ← claude.exe");
        assert!(!requester.started_by_penssh);
    }

    #[test]
    fn an_ended_parent_ends_the_walk_without_a_name() {
        let mut table = FakeProcesses::default();
        table.add(100, 90, "ssh.exe", 50);
        table.add(90, 80, "bash.exe", 40);
        // 80 no longer runs.
        let requester = walk(&table, 100, None);
        assert!(requester.ended);
        assert_eq!(requester.chain_text(), "ssh.exe ← bash.exe ← (ended)");
        // The program is the last process found.
        assert_eq!(requester.program.name, "bash.exe");
        assert_eq!(requester.program.pid, Some(90));

        // A client that is gone already: the program is "(ended)" alone.
        let gone = walk(&table, 555, None);
        assert_eq!(gone.program.name, ENDED);
        assert_eq!(gone.program.pid, None);
        assert!(gone.links.is_empty());
    }

    #[test]
    fn a_reused_parent_id_ends_the_walk() {
        let mut table = FakeProcesses::default();
        table.add(100, 90, "ssh.exe", 50);
        table.add(90, 80, "bash.exe", 40);
        // 80 started after its child: the real parent ended and its id was reused.
        table.add(80, 1, "notepad.exe", 60);
        let requester = walk(&table, 100, None);
        assert!(requester.ended);
        assert_eq!(requester.program.name, "bash.exe");
        assert_eq!(requester.chain_text(), "ssh.exe ← bash.exe ← (ended)");
    }

    #[test]
    fn the_walk_stops_after_sixteen_steps() {
        let mut table = FakeProcesses::default();
        for pid in 1..=40_u32 {
            table.add(pid, pid + 1, "cmd.exe", 1000 - u64::from(pid));
        }
        let requester = walk(&table, 1, None);
        assert_eq!(requester.links.len(), MAX_STEPS);
        assert_eq!(requester.program.pid, Some(16));
    }

    #[test]
    fn penssh_itself_is_its_own_and_the_command_is_passed_through() {
        let mut table = FakeProcesses::default();
        table.add(100, 4812, "ssh.exe", 50);
        table.add(4812, 1, "penssh.exe", 10);
        assert!(walk(&table, 100, Some(4812)).own);

        // PenSSH got the id of an ended parent later: the child is not PenSSH's own.
        let mut table = FakeProcesses::default();
        table.add(100, 90, "ssh.exe", 50);
        table.add(90, 4812, "pwsh.exe", 40);
        table.add(4812, 1, "penssh.exe", 45);
        let requester = walk(&table, 100, Some(4812));
        assert!(!requester.own);
        assert!(requester.ended);
        assert_eq!(requester.chain_text(), "ssh.exe ← pwsh.exe ← (ended)");

        // The penssh command (cli\penssh.exe, or penssh-cli.exe) is passed through.
        let mut table = FakeProcesses::default();
        table.add(100, 95, "ssh.exe", 50);
        table.add(95, 90, "penssh.exe", 45);
        table.set_path(95, r"C:\Apps\PenSSH\cli\penssh.exe");
        table.add(90, 80, "bash.exe", 40);
        table.add(80, 1, "claude.exe", 30);
        let requester = walk(&table, 100, Some(4812));
        assert!(!requester.own);
        assert!(requester.started_by_penssh);
        assert_eq!(requester.program.name, "claude.exe");
        assert_eq!(
            requester.chain_text(),
            "ssh.exe ← penssh.exe ← bash.exe ← claude.exe"
        );

        // penssh host-key, run by ssh: the line starts at the ssh.
        let mut table = FakeProcesses::default();
        table.add(110, 100, "penssh-cli.exe", 55);
        table.add(100, 90, "ssh.exe", 50);
        table.add(90, 80, "bash.exe", 40);
        table.add(80, 1, "claude.exe", 30);
        let requester = walk(&table, 110, None);
        assert_eq!(requester.ssh_pid, Some(100));
        assert_eq!(requester.chain_text(), "ssh.exe ← bash.exe ← claude.exe");

        assert!(is_penssh_command("PENSSH-CLI.EXE", None));
        assert!(!is_penssh_command(
            "penssh.exe",
            Some(r"C:\Apps\PenSSH\penssh.exe")
        ));
        assert!(!is_penssh_command("penssh.exe", None));
    }

    #[test]
    fn grants_are_kept_per_path_ignoring_case() {
        let mut table = FakeProcesses::default();
        table.add(100, 80, "ssh.exe", 50);
        table.add(80, 1, "Claude.exe", 30);
        table.set_path(80, r"C:\Users\Dev\Claude.EXE");
        let requester = walk(&table, 100, None);
        assert_eq!(requester.program.grant_key(), r"c:\users\dev\claude.exe");
    }

    #[test]
    fn command_lines_split_as_windows_does() {
        assert_eq!(
            split_command_line(r#""C:\Program Files\x\ssh.exe" -o "A B" web-01 "say \"hi\"""#),
            [
                r"C:\Program Files\x\ssh.exe",
                "-o",
                "A B",
                "web-01",
                r#"say "hi""#
            ]
        );
        assert_eq!(split_command_line(r"a\\b c\\\\"), [r"a\\b", r"c\\\\"]);
        assert_eq!(split_command_line(r#"a\\"b c""#), [r"a\b c"]);
    }

    #[test]
    fn the_host_of_an_ssh_command_line() {
        assert_eq!(ssh_host_of("ssh web-01 uptime").as_deref(), Some("web-01"));
        assert_eq!(
            ssh_host_of(r#"C:\Windows\System32\OpenSSH\ssh.exe -v -o "ConnectTimeout 5" -p 22 deploy@web-01 ls"#)
                .as_deref(),
            Some("web-01")
        );
        assert_eq!(
            ssh_host_of("ssh -tt -lroot web-01").as_deref(),
            Some("web-01")
        );
        assert_eq!(
            ssh_host_of("ssh ssh://deploy@web-01:2222").as_deref(),
            Some("web-01")
        );
        assert_eq!(ssh_host_of("ssh -- web-01").as_deref(), Some("web-01"));
        assert_eq!(
            ssh_host_of(r"scp.exe -P 22 C:\file.txt web-01:/tmp").as_deref(),
            Some("web-01")
        );
        assert_eq!(
            ssh_host_of("sftp deploy@web-01:/var/www").as_deref(),
            Some("web-01")
        );
        assert_eq!(ssh_host_of("ssh -v"), None);
    }

    #[test]
    fn filetimes_become_unix_seconds() {
        // 2026-01-01 00:00:00 UTC.
        assert_eq!(
            filetime_to_unix(134_116_992_000_000_000),
            crate::time::unix_time(2026, 1, 1, 0, 0, 0)
        );
    }

    #[test]
    fn this_process_is_found_with_its_path_and_command_line() {
        let source = SystemProcesses::snapshot().unwrap();
        let own = std::process::id();
        let entry = source.entry(own).unwrap();
        assert!(
            entry.name.to_lowercase().ends_with(".exe"),
            "{}",
            entry.name
        );
        assert!(source.started(own).is_some());
        let path = source.image_path(own).unwrap();
        assert_eq!(
            std::path::PathBuf::from(&path),
            std::env::current_exe().unwrap()
        );
        assert!(source.command_line(own).is_some());
        assert!(super::is_running(own));
        assert!(!super::is_running(u32::MAX - 3));
    }
}
