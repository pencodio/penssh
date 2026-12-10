//! The Windows OpenSSH Client: looking for `ssh.exe` and installing the optional feature.
//!
//! Terminals run `ssh.exe`, which Windows ships as an optional feature. The app asks
//! [`OpenSshTools`] whether it is there and, when the owner clicks "Install OpenSSH Client", to
//! install it. The install runs an elevated `dism.exe` (a visible console) that Windows asks the user to
//! allow (UAC). Both the look-up and the launcher can be replaced, so tests never start a real
//! install.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

/// Why the banner says the install did not work: the user said no to the UAC prompt.
pub const REASON_DECLINED: &str = "Windows did not give permission.";

/// Why the banner says the install did not work: Windows could not add the feature.
pub const REASON_FAILED: &str = "Windows could not add the feature (it may need Windows Update or be blocked by your organisation).";

/// The arguments of `dism.exe` that add the OpenSSH Client.
const INSTALL_ARGUMENTS: &str = "/Online /Add-Capability /CapabilityName:OpenSSH.Client~~~~0.0.1.0";

/// What the elevated `dism.exe` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchResult {
    /// It ran and ended with this exit code.
    Exited(u32),
    /// The user declined the UAC prompt.
    Declined,
    /// It could not be started.
    CouldNotStart,
}

/// How an install ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallOutcome {
    /// `ssh.exe` is there now.
    Installed,
    /// The user declined the UAC prompt.
    Declined,
    /// Windows could not add the feature, or `ssh.exe` is still missing.
    Failed,
}

impl InstallOutcome {
    /// The reason the failure banner gives.
    ///
    /// @return the sentence, or None when the install worked.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            InstallOutcome::Installed => None,
            InstallOutcome::Declined => Some(REASON_DECLINED),
            InstallOutcome::Failed => Some(REASON_FAILED),
        }
    }
}

/// Looks for `ssh.exe` and returns where it is.
pub type FindSsh = Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>;

/// Runs the elevated install and waits for it.
pub type LaunchInstall = Arc<dyn Fn() -> LaunchResult + Send + Sync>;

/// The look-up for `ssh.exe` and the install launcher, in one place the app can swap in tests.
#[derive(Clone)]
pub struct OpenSshTools {
    find: FindSsh,
    launch: LaunchInstall,
}

impl OpenSshTools {
    /// The real tools: the look-up of the terminals and the UAC install.
    ///
    /// @return the tools.
    pub fn real() -> OpenSshTools {
        OpenSshTools {
            find: Arc::new(crate::terminal::find_ssh),
            launch: Arc::new(launch_elevated_install),
        }
    }

    /// Tools with the look-up and launcher given.
    ///
    /// @param find looks for `ssh.exe`.
    /// @param launch runs the elevated install.
    /// @return the tools.
    pub fn new(find: FindSsh, launch: LaunchInstall) -> OpenSshTools {
        OpenSshTools { find, launch }
    }

    /// Whether `ssh.exe` is there now.
    ///
    /// @return true when it was found.
    pub fn is_installed(&self) -> bool {
        (self.find)().is_some()
    }

    /// Looks for `ssh.exe` on a thread of its own, so the UI never waits for the disk.
    ///
    /// @return the answer, when it comes: true when `ssh.exe` is there.
    pub fn check_in_background(&self) -> Receiver<bool> {
        let (sender, receiver) = mpsc::channel();
        let find = Arc::clone(&self.find);
        // When the thread cannot start, the sender is dropped and the receiver reports it.
        let _ = std::thread::Builder::new()
            .name("ssh-check".to_owned())
            .spawn(move || {
                let _ = sender.send(find().is_some());
            });
        receiver
    }

    /// Runs the install on a thread of its own and looks for `ssh.exe` again at the end.
    ///
    /// @return how it ended, when it did.
    pub fn install_in_background(&self) -> Receiver<InstallOutcome> {
        let (sender, receiver) = mpsc::channel();
        let tools = self.clone();
        let _ = std::thread::Builder::new()
            .name("ssh-install".to_owned())
            .spawn(move || {
                let _ = sender.send(tools.install());
            });
        receiver
    }

    /// Runs the install and waits for it.
    ///
    /// @return how it ended.
    pub fn install(&self) -> InstallOutcome {
        match (self.launch)() {
            LaunchResult::Declined => InstallOutcome::Declined,
            LaunchResult::Exited(_) | LaunchResult::CouldNotStart => {
                if self.is_installed() {
                    InstallOutcome::Installed
                } else {
                    InstallOutcome::Failed
                }
            }
        }
    }
}

/// Starts an elevated `dism.exe` in a visible console that adds the OpenSSH Client and waits for it
/// (`ShellExecuteExW` with the verb "runas", so Windows shows its UAC prompt). Blocks for a
/// minute or more: run it on a thread of its own.
///
/// @return how the process ended.
fn launch_elevated_install() -> LaunchResult {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };

    /// `ShowWindow`: show the window normally (`SW_SHOWNORMAL`).
    const SHOWN: i32 = 1;
    /// The Win32 error of a UAC prompt the user declined.
    const ERROR_CANCELLED: i32 = 1223;

    let _apartment = crate::local::ComApartment::start().ok();
    let program = dism_path();
    let file = wide(&program);
    let verb = wide("runas");
    let parameters = wide(INSTALL_ARGUMENTS);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SHOWN,
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: `info` is a SHELLEXECUTEINFOW with its size set; the verb, the file and the
    // parameters are NUL-terminated wide strings that live for the whole call.
    let started = unsafe { ShellExecuteExW(&raw mut info) };
    if started == 0 {
        let error = std::io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_CANCELLED) {
            LaunchResult::Declined
        } else {
            LaunchResult::CouldNotStart
        };
    }
    let process = info.hProcess;
    if process.is_null() {
        return LaunchResult::CouldNotStart;
    }
    // SAFETY: `process` is the process handle ShellExecuteExW returned for SEE_MASK_NOCLOSEPROCESS;
    // it stays open until the CloseHandle below.
    let _waited = unsafe { WaitForSingleObject(process, INFINITE) };
    let mut code: u32 = 1;
    // SAFETY: `process` is still open and `code` is a valid place for the exit code.
    let read = unsafe { GetExitCodeProcess(process, &raw mut code) };
    // SAFETY: `process` is open and is not used after this call.
    let _closed = unsafe { CloseHandle(process) };
    if read == 0 {
        return LaunchResult::CouldNotStart;
    }
    LaunchResult::Exited(code)
}

/// The full path of `dism.exe`, from `%SystemRoot%`, never looked up on `PATH`.
///
/// @return the path; `C:\Windows` when `SystemRoot` is not set.
fn dism_path() -> String {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(root)
        .join("System32")
        .join("dism.exe")
        .display()
        .to_string()
}

/// Turns text into a NUL-terminated UTF-16 string.
///
/// @param text the text.
/// @return the wide string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::{InstallOutcome, LaunchResult, OpenSshTools, REASON_DECLINED, REASON_FAILED};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// Tools whose `ssh.exe` appears only after the launcher ran, when `installs` is true.
    fn tools(installed_at_start: bool, installs: bool, result: LaunchResult) -> OpenSshTools {
        let present = Arc::new(AtomicBool::new(installed_at_start));
        let present_for_find = Arc::clone(&present);
        OpenSshTools::new(
            Arc::new(move || {
                present_for_find
                    .load(Ordering::SeqCst)
                    .then(|| PathBuf::from(r"C:\Windows\System32\OpenSSH\ssh.exe"))
            }),
            Arc::new(move || {
                if installs {
                    present.store(true, Ordering::SeqCst);
                }
                result.clone()
            }),
        )
    }

    #[test]
    fn the_start_check_reports_a_missing_ssh() {
        let missing = tools(false, false, LaunchResult::Exited(0));
        assert_eq!(missing.check_in_background().recv(), Ok(false));
        let present = tools(true, false, LaunchResult::Exited(0));
        assert_eq!(present.check_in_background().recv(), Ok(true));
    }

    #[test]
    fn an_install_that_adds_ssh_succeeds() {
        let tools = tools(false, true, LaunchResult::Exited(0));
        assert_eq!(
            tools.install_in_background().recv(),
            Ok(InstallOutcome::Installed)
        );
        assert!(tools.is_installed());
    }

    #[test]
    fn a_declined_uac_prompt_is_reported() {
        let tools = tools(false, false, LaunchResult::Declined);
        let outcome = tools.install();
        assert_eq!(outcome, InstallOutcome::Declined);
        assert_eq!(outcome.reason(), Some(REASON_DECLINED));
    }

    #[test]
    fn a_failed_exit_or_a_missing_ssh_is_a_failure() {
        let failed = tools(false, false, LaunchResult::Exited(1));
        let outcome = failed.install();
        assert_eq!(outcome, InstallOutcome::Failed);
        assert_eq!(outcome.reason(), Some(REASON_FAILED));
        let not_started = tools(false, false, LaunchResult::CouldNotStart);
        assert_eq!(not_started.install(), InstallOutcome::Failed);
        assert_eq!(InstallOutcome::Installed.reason(), None);
    }

    #[test]
    fn the_launcher_runs_once_per_install() {
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&runs);
        let tools = OpenSshTools::new(
            Arc::new(|| None),
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                LaunchResult::Exited(1)
            }),
        );
        tools.install();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }
}
