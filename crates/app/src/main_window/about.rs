// Design screens: 1.4 (About), 1.4b (About with the missing-file note).

//! What the About dialog's two links do: open `THIRD-PARTY-NOTICES.html` from the folder of the
//! exe, or the project page in the default browser. Core opens them (`penssh_core::local`); this
//! keeps the state: the note under the links and the open call that is still running. The release
//! pages of the updater open the same way.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// The file of the licence notices, next to `penssh.exe` in the release zip.
pub const NOTICES_FILE: &str = "THIRD-PARTY-NOTICES.html";

/// The project page the second link opens.
pub const PROJECT_URL: &str = "https://github.com/pencodio/penssh";

/// The note of screen 1.4b: the notices file is not next to the exe.
pub const MISSING_NOTE: &str =
    "THIRD-PARTY-NOTICES.html is not next to penssh.exe. It comes in the release zip.";

/// What a link opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenTarget {
    /// A file, with its Windows app.
    File(PathBuf),
    /// A web address, in the default browser.
    Url(String),
}

impl OpenTarget {
    /// The name the failure note shows.
    ///
    /// @return the file path or the address.
    fn label(&self) -> String {
        match self {
            OpenTarget::File(path) => path.display().to_string(),
            OpenTarget::Url(url) => url.clone(),
        }
    }
}

/// Why an open call did not open anything.
enum Failure {
    /// The notices file is not there (screen 1.4b).
    Missing,
    /// Windows said no, with a sentence.
    Reason(String),
}

/// An open call running on its own thread.
struct Running {
    target: OpenTarget,
    answer: Receiver<Result<(), Failure>>,
}

/// The state of the About dialog's links.
pub struct AboutLinks {
    /// The folder of the running exe, where the notices file is looked for; None when unknown.
    pub exe_dir: Option<PathBuf>,
    /// The warning note under the links (screen 1.4b).
    pub note: Option<String>,
    /// The open call that has not ended yet.
    running: Option<Running>,
    /// Opens asked for while showing fixtures, which start nothing (for tests).
    pub recorded: Vec<OpenTarget>,
    /// Record the opens instead of starting them.
    record_only: bool,
}

impl AboutLinks {
    /// The state of a window that really opens things.
    ///
    /// @param record_only true to only record the opens (fixtures).
    /// @return the state; the exe folder is read from the running exe.
    pub fn new(record_only: bool) -> AboutLinks {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        AboutLinks {
            exe_dir,
            note: None,
            running: None,
            recorded: Vec::new(),
            record_only,
        }
    }

    /// The click on "Third-party licences": opens the notices file, or sets the note when the
    /// file is not next to the exe.
    pub fn open_notices(&mut self) {
        if self.running.is_some() {
            return;
        }
        let Some(dir) = &self.exe_dir else {
            self.note = Some(MISSING_NOTE.to_owned());
            return;
        };
        self.note = None;
        self.start(OpenTarget::File(dir.join(NOTICES_FILE)));
    }

    /// The click on the project link: opens the project page in the browser.
    pub fn open_project(&mut self) {
        if self.running.is_some() {
            return;
        }
        self.note = None;
        self.start(OpenTarget::Url(PROJECT_URL.to_owned()));
    }

    pub fn open_url(&mut self, url: String) {
        if self.running.is_some() {
            return;
        }
        self.note = None;
        self.start(OpenTarget::Url(url));
    }

    /// Starts the open call on a short-lived thread, or records it while showing fixtures.
    ///
    /// @param target what to open.
    fn start(&mut self, target: OpenTarget) {
        if self.record_only {
            match &target {
                OpenTarget::File(path) if !path.is_file() => {
                    self.note = Some(MISSING_NOTE.to_owned());
                }
                _ => self.recorded.push(target),
            }
            return;
        }
        let (sender, answer) = mpsc::channel();
        let job = target.clone();
        std::thread::spawn(move || {
            let result = match job {
                // The file check is a disk access, so it runs here and not on the UI thread.
                OpenTarget::File(path) if !path.is_file() => Err(Failure::Missing),
                OpenTarget::File(path) => {
                    penssh_core::local::open_with_app(&path).map_err(Failure::Reason)
                }
                OpenTarget::Url(url) => penssh_core::local::open_url(&url).map_err(Failure::Reason),
            };
            // The dialog may have closed and dropped the receiver: nobody needs the answer.
            let _ = sender.send(result);
        });
        self.running = Some(Running { target, answer });
    }

    /// Takes the answer of the open call; a failure becomes the note.
    ///
    /// @return true while a call is still running, so the dialog keeps redrawing.
    pub fn poll(&mut self) -> bool {
        let Some(running) = &self.running else {
            return false;
        };
        let result = match running.answer.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => {
                Err(Failure::Reason("The open call stopped.".to_owned()))
            }
        };
        match result {
            Ok(()) => {}
            Err(Failure::Missing) => self.note = Some(MISSING_NOTE.to_owned()),
            Err(Failure::Reason(reason)) => {
                self.note = Some(format!(
                    "Could not open {}: {reason}",
                    running.target.label()
                ));
            }
        }
        self.running = None;
        false
    }

    /// The dialog closed: the note goes.
    pub fn close(&mut self) {
        self.note = None;
        self.running = None;
    }
}
