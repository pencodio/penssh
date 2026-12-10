// Design screens: 1.1 (the Open ~/.ssh/config button and File > Open SSH config…), 1.1c (the
// error banner when the file cannot be opened).

//! Opening `~/.ssh/config` in the user's editor. Core does the opening
//! (`penssh_core::local::open_with_app`); this keeps the call off the UI thread and remembers
//! its answer.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// The tooltip of the button and the menu line while the file does not exist.
pub const MISSING_TOOLTIP: &str =
    "There is no ~/.ssh/config file. PenSSH never creates or writes it.";

/// What `poll` found out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpenPoll {
    /// A call is still running, so the window keeps redrawing.
    pub running: bool,
    /// Why the last call could not open the file, as a sentence.
    pub failure: Option<String>,
}

/// The open call of the window.
pub struct ConfigOpen {
    /// The call that has not ended yet.
    running: Option<Receiver<Result<(), String>>>,
    /// Opens asked for while showing fixtures, which start nothing (for tests).
    pub recorded: Vec<PathBuf>,
    /// Record the opens instead of starting them.
    record_only: bool,
}

impl ConfigOpen {
    /// The state of a window.
    ///
    /// @param record_only true to only record the opens (fixtures).
    /// @return the state.
    pub fn new(record_only: bool) -> ConfigOpen {
        ConfigOpen {
            running: None,
            recorded: Vec::new(),
            record_only,
        }
    }

    /// Opens the file with the app Windows has for it, or with its "Open with" dialog. A second
    /// click while the first call runs (the dialog may still be up) does nothing.
    ///
    /// @param path the file: `%USERPROFILE%\.ssh\config`.
    pub fn open(&mut self, path: PathBuf) {
        if self.running.is_some() {
            return;
        }
        if self.record_only {
            self.recorded.push(path);
            return;
        }
        let (sender, answer) = mpsc::channel();
        std::thread::spawn(move || {
            // The window may be gone before the call ends: nobody needs the answer then.
            let _ = sender.send(penssh_core::local::open_with_app(&path));
        });
        self.running = Some(answer);
    }

    /// Takes the answer of the call.
    ///
    /// @return whether a call still runs, and why the last one failed.
    pub fn poll(&mut self) -> OpenPoll {
        let Some(answer) = &self.running else {
            return OpenPoll::default();
        };
        let result = match answer.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                return OpenPoll {
                    running: true,
                    failure: None,
                };
            }
            Err(TryRecvError::Disconnected) => Err("The open call stopped.".to_owned()),
        };
        self.running = None;
        OpenPoll {
            running: false,
            failure: result.err(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ConfigOpen;
    use std::time::{Duration, Instant};

    #[test]
    fn fixtures_only_record_the_file() {
        let mut open = ConfigOpen::new(true);
        open.open("a-config".into());
        assert_eq!(open.recorded, [std::path::PathBuf::from("a-config")]);
        assert!(!open.poll().running);
    }

    #[test]
    fn a_file_that_cannot_be_opened_comes_back_as_a_sentence_without_blocking() {
        let missing = std::env::temp_dir().join(format!(
            "penssh-test-config-open-{}-missing",
            std::process::id()
        ));
        let mut open = ConfigOpen::new(false);
        open.open(missing);
        // The call runs on its own thread; the first poll may find it still running.
        let started = Instant::now();
        let failure = loop {
            let poll = open.poll();
            if let Some(failure) = poll.failure {
                break failure;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no answer");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(failure.ends_with('.'), "{failure}");
        // Once answered, a new call can start.
        assert!(!open.poll().running);
    }
}
