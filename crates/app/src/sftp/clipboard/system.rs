//! The Windows clipboard as the shared clipboard sees it (docs/spec.md, Milestone 13, "Windows
//! clipboard"): its sequence number, the file lists and text Cut and Copy write, the file list
//! another program copied, and emptying it. The real one is `crate::win::clipboard`; the
//! in-memory one stands in for it in the design preview and the tests, so they never touch the
//! user's clipboard.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Files on the Windows clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardFiles {
    /// Their full paths.
    pub paths: Vec<PathBuf>,
    /// They were cut ("Preferred DropEffect" move) instead of copied.
    pub cut: bool,
}

/// The Windows clipboard. Every call is made on the UI thread.
pub trait SystemClipboard: Send {
    /// The clipboard's sequence number, which Windows raises at every change.
    ///
    /// @return the number; 0 when it cannot be read.
    fn sequence(&self) -> u32;

    /// Puts files on the clipboard as Explorer does, so Explorer and other apps can paste them.
    ///
    /// @param files the full paths, and whether they were cut.
    /// @return Err with the reason when the clipboard could not be used.
    fn put_files(&mut self, files: &ClipboardFiles) -> Result<(), String>;

    /// Puts text on the clipboard.
    ///
    /// @param text the text.
    /// @return Err with the reason when the clipboard could not be used.
    fn put_text(&mut self, text: &str) -> Result<(), String>;

    /// Reads the files on the clipboard.
    ///
    /// @param patient true to wait a moment while another program holds the clipboard (a
    ///   paste), false to try once (the read of every frame, on the UI thread).
    /// @return the files, Ok(None) when it holds none, Err when it could not be opened.
    fn files(&mut self, patient: bool) -> Result<Option<ClipboardFiles>, String>;

    /// Reads the text on the clipboard, for a text box's Ctrl+V.
    ///
    /// @return the text, or None when it holds none.
    fn text(&mut self) -> Option<String>;

    /// Empties the clipboard.
    ///
    /// @param moved true after PenSSH pasted another program's cut and moves the files itself:
    ///   the program is told the paste happened ("Paste Succeeded") and that it must not remove
    ///   the files ("Performed DropEffect" none) first.
    /// @return Err with the reason when the clipboard could not be used.
    fn empty(&mut self, moved: bool) -> Result<(), String>;
}

/// What the in-memory clipboard holds.
#[derive(Default)]
struct MemoryState {
    sequence: u32,
    files: Option<ClipboardFiles>,
    text: Option<String>,
    /// How many times a pasted cut was reported to the program that cut it.
    moved_reports: usize,
    /// The clipboard cannot be opened (another program holds it).
    locked: bool,
}

/// A clipboard in memory, for the design preview and the tests. Cloning it gives another
/// handle on the same clipboard, so a test can play another program.
#[derive(Clone, Default)]
pub struct MemoryClipboard {
    state: Arc<Mutex<MemoryState>>,
}

impl MemoryClipboard {
    /// Locks the state; a panic elsewhere does not stop this one.
    ///
    /// @return the guard.
    fn lock(&self) -> MutexGuard<'_, MemoryState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Fails every write and read from now on, as when another program holds the clipboard.
    ///
    /// @param locked true to fail.
    #[cfg(test)]
    pub fn set_locked(&self, locked: bool) {
        self.lock().locked = locked;
    }

    /// Plays another program (Explorer) that copies or cuts files.
    ///
    /// @param paths the full paths.
    /// @param cut true for a cut.
    #[cfg(test)]
    pub fn copy_files_elsewhere(&self, paths: &[&str], cut: bool) {
        let mut state = self.lock();
        state.sequence += 1;
        state.text = None;
        state.files = Some(ClipboardFiles {
            paths: paths.iter().map(PathBuf::from).collect(),
            cut,
        });
    }

    /// Plays another program that copies text.
    ///
    /// @param text the text.
    #[cfg(test)]
    pub fn copy_text_elsewhere(&self, text: &str) {
        let mut state = self.lock();
        state.sequence += 1;
        state.files = None;
        state.text = Some(text.to_owned());
    }

    /// The files on the clipboard now.
    ///
    /// @return the files, or None.
    #[cfg(test)]
    pub fn files_now(&self) -> Option<ClipboardFiles> {
        self.lock().files.clone()
    }

    /// The text on the clipboard now.
    ///
    /// @return the text, or None.
    #[cfg(test)]
    pub fn text_now(&self) -> Option<String> {
        self.lock().text.clone()
    }

    /// How many times a pasted cut was reported to the program that cut it.
    ///
    /// @return the count.
    #[cfg(test)]
    pub fn moved_reports(&self) -> usize {
        self.lock().moved_reports
    }

    /// Replaces the content, as one change.
    ///
    /// @param files the files, or None.
    /// @param text the text, or None.
    /// @return Err when the clipboard is locked.
    fn replace(&self, files: Option<ClipboardFiles>, text: Option<String>) -> Result<(), String> {
        let mut state = self.lock();
        if state.locked {
            return Err("Access is denied.".to_owned());
        }
        state.sequence += 1;
        state.files = files;
        state.text = text;
        Ok(())
    }
}

impl SystemClipboard for MemoryClipboard {
    fn sequence(&self) -> u32 {
        self.lock().sequence
    }

    fn put_files(&mut self, files: &ClipboardFiles) -> Result<(), String> {
        self.replace(Some(files.clone()), None)
    }

    fn put_text(&mut self, text: &str) -> Result<(), String> {
        self.replace(None, Some(text.to_owned()))
    }

    fn files(&mut self, _patient: bool) -> Result<Option<ClipboardFiles>, String> {
        let state = self.lock();
        if state.locked {
            return Err("Access is denied.".to_owned());
        }
        Ok(state.files.clone())
    }

    fn text(&mut self) -> Option<String> {
        self.lock().text.clone()
    }

    fn empty(&mut self, moved: bool) -> Result<(), String> {
        if moved {
            self.lock().moved_reports += 1;
        }
        self.replace(None, None)
    }
}
