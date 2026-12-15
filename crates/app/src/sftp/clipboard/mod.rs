// Design screens: 2.6, 2.6b, 2.6d, 2.16 (the Cut, Copy and Paste lines), 2.21 and 2.21b (what
// waits on the clipboard, in the status bar and as faded cut rows).

//! The clipboard of Cut, Copy and Paste in the SFTP windows (docs/spec.md, Milestone 13,
//! "Decisions" and "Menu lines and keys"): what was cut or copied, shared by all windows of this
//! PenSSH, and the rules that tell whether Paste is on, why it is off, and which rows are faded.
//!
//! The app makes one [`Clipboard`] and hands it to every SFTP window, like the places store. It
//! follows the Windows clipboard ("Windows clipboard" in the spec): [`Clipboard::put`] writes
//! the items there too (files as Explorer does, server paths as text), and
//! [`Clipboard::follow_windows`] reads it again when its sequence number changed since PenSSH
//! last wrote or read it: files another program copied replace the content (with
//! `origin.window: None`), anything else drops it. The Windows side is a [`SystemClipboard`]:
//! the real one in the app, one in memory for the preview and the tests.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use penssh_core::agent::Notify;
use penssh_core::archive::ArchiveTools;
use penssh_core::paste::{INTO_ITSELF, PasteItems, pasted_into_itself, same_folder};
use penssh_core::sftp::{Folder, Side};

pub mod system;

use system::{ClipboardFiles, MemoryClipboard, SystemClipboard};

/// Where the items were cut or copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// The window that cut or copied them; None for items another program copied (Explorer),
    /// which no window shows as cut.
    pub window: Option<u64>,
    /// The `user@host:port` of the window for server items; empty for items on this PC.
    pub server: String,
    /// The host as the window title names it ("web-01"), for the Paste tooltip.
    pub host: String,
}

/// What waits for a paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipContent {
    /// The paths on this PC, or the server folder and names.
    pub items: PasteItems,
    /// Cut (the sources go after the paste) instead of copy.
    pub cut: bool,
    /// Where they were cut or copied.
    pub origin: Origin,
}

/// The part of the clipboard the status bar needs, without copying the items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// How many items.
    pub count: usize,
    /// Cut instead of copy.
    pub cut: bool,
    /// Server items instead of items on this PC.
    pub on_server: bool,
}

/// What the clipboard holds and how many windows made a claim on it.
struct Shared {
    content: Option<ClipContent>,
    /// The ids given to windows so far.
    windows: u64,
    /// Counts the changes of the content, so a window can tell when to look again.
    generation: u64,
    /// Wakes each window (by its id) that wants a repaint when the content changes.
    wakers: Vec<(u64, Notify)>,
    /// The Windows clipboard.
    system: Box<dyn SystemClipboard>,
    /// The Windows clipboard's sequence number when PenSSH last wrote or read it.
    seen: u32,
    /// The Windows clipboard held the content at `seen`: PenSSH put it there or read it there.
    mirrored: bool,
}

/// The clipboard shared by all SFTP windows of this PenSSH. Cloning it gives another handle on
/// the same clipboard.
#[derive(Clone)]
pub struct Clipboard {
    shared: Arc<Mutex<Shared>>,
}

impl Default for Clipboard {
    fn default() -> Clipboard {
        Clipboard::new()
    }
}

impl Clipboard {
    /// Makes an empty clipboard with a Windows clipboard in memory (the preview and the tests).
    ///
    /// @return the clipboard.
    pub fn new() -> Clipboard {
        Clipboard::with_system(Box::new(MemoryClipboard::default()))
    }

    /// Makes an empty clipboard that follows a Windows clipboard.
    ///
    /// @param system the Windows clipboard: `WindowsClipboard` in the app.
    /// @return the clipboard.
    pub fn with_system(system: Box<dyn SystemClipboard>) -> Clipboard {
        let shared = Shared {
            content: None,
            windows: 0,
            generation: 0,
            wakers: Vec::new(),
            system,
            // Never seen: files copied before PenSSH started are read at the first frame.
            seen: 0,
            mirrored: false,
        };
        Clipboard {
            shared: Arc::new(Mutex::new(shared)),
        }
    }

    /// Locks the shared part; a panic in another window's frame does not stop this one.
    ///
    /// @return the guard.
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives a new window its id.
    ///
    /// @return the id, which no other window of this clipboard has.
    pub fn register_window(&self) -> u64 {
        let mut shared = self.lock();
        shared.windows += 1;
        shared.windows
    }

    /// Counts the changes of the content.
    ///
    /// @return a number that is higher after every change.
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// Records a change and wakes every window that asked to be woken.
    ///
    /// @param shared the locked state, already changed.
    fn changed(mut shared: MutexGuard<'_, Shared>) {
        shared.generation += 1;
        let wakers: Vec<Notify> = shared.wakers.iter().map(|(_, wake)| wake.clone()).collect();
        drop(shared);
        for wake in wakers {
            wake();
        }
    }

    /// Replaces what waits for a paste, without the Windows clipboard (the preview's fixtures).
    ///
    /// @param content the new content.
    #[cfg(any(test, feature = "design-preview"))]
    pub fn set(&self, content: ClipContent) {
        let mut shared = self.lock();
        shared.content = Some(content);
        Clipboard::changed(shared);
    }

    /// Cut or Copy: replaces what waits for a paste and puts it on the Windows clipboard too,
    /// files on this PC as Explorer does, server items as their full paths in text. When the
    /// Windows clipboard cannot be used, PenSSH's own clipboard is still filled.
    ///
    /// @param content the new content.
    /// @return Err with the reason when the Windows clipboard could not be used.
    pub fn put(&self, content: ClipContent) -> Result<(), String> {
        let mut shared = self.lock();
        let written = match &content.items {
            PasteItems::Local(paths) => shared.system.put_files(&ClipboardFiles {
                paths: paths.clone(),
                cut: content.cut,
            }),
            PasteItems::Remote { folder, names } => {
                let paths: Vec<String> = names.iter().map(|name| folder.path_of(name)).collect();
                shared.system.put_text(&paths.join("\r\n"))
            }
        };
        shared.seen = shared.system.sequence();
        shared.mirrored = written.is_ok();
        shared.content = Some(content);
        Clipboard::changed(shared);
        written
    }

    /// Empties the clipboard: the × button, or a paste of a cut that was sent. The Windows
    /// clipboard is emptied too while it still holds what PenSSH put there, and after a paste of
    /// another program's cut, which that program is told PenSSH moves itself.
    ///
    /// @param pasted_cut true after a paste of a cut, false for the × button.
    /// @return Err with the reason when the Windows clipboard could not be emptied.
    pub fn clear(&self, pasted_cut: bool) -> Result<(), String> {
        let mut shared = self.lock();
        let still_there = shared.mirrored && shared.system.sequence() == shared.seen;
        let own = shared
            .content
            .as_ref()
            .is_some_and(|content| content.origin.window.is_some());
        let mut result = Ok(());
        if still_there && (own || pasted_cut) {
            result = shared.system.empty(pasted_cut && !own);
        }
        shared.seen = shared.system.sequence();
        shared.mirrored = false;
        shared.content = None;
        Clipboard::changed(shared);
        result
    }

    /// Empties the clipboard after a paste of a cut, but only when it still holds what was
    /// pasted: a Cut in Explorer or another window while the items-already-exist question was
    /// open stays.
    ///
    /// @param pasted what the paste took from the clipboard.
    /// @return Err with the reason when the Windows clipboard could not be emptied.
    pub fn clear_pasted(&self, pasted: &ClipContent) -> Result<(), String> {
        self.follow_windows(true);
        let same = self.read(|content| content == Some(pasted));
        if !same {
            return Ok(());
        }
        self.clear(true)
    }

    /// Reads the Windows clipboard again when another program changed it since PenSSH last
    /// wrote or read it (its sequence number moved): files there become what waits for a paste,
    /// as copied or cut on this PC by no window; anything else, text included, drops PenSSH's
    /// own content. Cheap when nothing changed, so it runs every frame and on Paste.
    ///
    /// @param patient true on Paste, which waits a moment while another program holds the
    ///   clipboard; false for every frame, which tries once and looks again at the next frame.
    pub fn follow_windows(&self, patient: bool) {
        let mut shared = self.lock();
        let now = shared.system.sequence();
        if now == shared.seen {
            return;
        }
        // A clipboard another program holds is read again at the next frame.
        let Ok(files) = shared.system.files(patient) else {
            return;
        };
        shared.seen = now;
        shared.mirrored = files.is_some();
        let content = files.map(|files| ClipContent {
            items: PasteItems::Local(files.paths),
            cut: files.cut,
            origin: Origin {
                window: None,
                server: String::new(),
                host: String::new(),
            },
        });
        if shared.content == content {
            return;
        }
        shared.content = content;
        Clipboard::changed(shared);
    }

    /// The text on the Windows clipboard, for Ctrl+V in a text box.
    ///
    /// @return the text, or None when it holds none.
    pub fn text(&self) -> Option<String> {
        self.lock().system.text()
    }

    /// Reads the content without copying it.
    ///
    /// @param read what to do with the content, or None when nothing waits.
    /// @return what `read` returns.
    pub fn read<R>(&self, read: impl FnOnce(Option<&ClipContent>) -> R) -> R {
        read(self.lock().content.as_ref())
    }

    /// A copy of the content.
    ///
    /// @return the content, or None when nothing waits.
    pub fn content(&self) -> Option<ClipContent> {
        self.lock().content.clone()
    }

    /// What the status bar shows.
    ///
    /// @return the count and kind, or None when nothing waits.
    pub fn summary(&self) -> Option<Summary> {
        self.read(|content| {
            content.map(|content| Summary {
                count: item_count(&content.items),
                cut: content.cut,
                on_server: content.items.side() == Side::Remote,
            })
        })
    }

    /// A window closed: server items it cut or copied are dropped (their paths are of a
    /// session that is gone). Items on this PC stay, as they stay on the Windows clipboard.
    ///
    /// @param window the id of the closed window.
    pub fn window_closed(&self, window: u64) {
        let mut shared = self.lock();
        let drop_it = shared.content.as_ref().is_some_and(|content| {
            content.origin.window == Some(window) && content.items.side() == Side::Remote
        });
        shared.wakers.retain(|(id, _)| *id != window);
        if drop_it {
            shared.content = None;
            Clipboard::changed(shared);
        }
    }
}

/// What the cut rows of a pane were last built for.
#[derive(Debug, Clone, Default)]
pub struct CutSeen {
    /// The clipboard generation.
    pub generation: u64,
    /// The folder of the pane.
    pub drive: String,
    pub path: Vec<String>,
}

/// A window's claim on the clipboard: its id, and the end of the claim when the window closes.
pub struct ClipboardLink {
    clipboard: Clipboard,
    /// The window's id.
    pub window: u64,
}

impl ClipboardLink {
    /// Joins a window to a clipboard.
    ///
    /// @param clipboard the shared clipboard.
    /// @param wake repaints the window when the content changes, or None.
    /// @return the link, which tells the clipboard when it is dropped with its window.
    pub fn join(clipboard: Clipboard, wake: Option<Notify>) -> ClipboardLink {
        let window = clipboard.register_window();
        if let Some(wake) = wake {
            clipboard.lock().wakers.push((window, wake));
        }
        ClipboardLink { clipboard, window }
    }

    /// The clipboard.
    ///
    /// @return the shared clipboard.
    pub fn clipboard(&self) -> &Clipboard {
        &self.clipboard
    }
}

impl Drop for ClipboardLink {
    fn drop(&mut self) {
        self.clipboard.window_closed(self.window);
    }
}

/// How many items a paste has.
///
/// @param items what was cut or copied.
/// @return the count.
fn item_count(items: &PasteItems) -> usize {
    match items {
        PasteItems::Local(paths) => paths.len(),
        PasteItems::Remote { names, .. } => names.len(),
    }
}

/// The status bar text of what waits: "3 items copied on this PC", "1 item cut on the server".
///
/// @param summary what waits.
/// @return the text.
pub fn status_text(summary: Summary) -> String {
    let items = if summary.count == 1 { "item" } else { "items" };
    let done = if summary.cut { "cut" } else { "copied" };
    let place = if summary.on_server {
        "on the server"
    } else {
        "on this PC"
    };
    format!("{} {items} {done} {place}", summary.count)
}

/// What decides whether Paste is on in a pane.
pub struct PasteCheck<'a> {
    /// What waits on the clipboard.
    pub content: Option<&'a ClipContent>,
    /// The pane pasted into.
    pub into: Side,
    /// The folder the pane shows.
    pub folder: &'a Folder,
    /// The pane can be used (listed; for the remote pane also connected).
    pub ready: bool,
    /// The connection is up, which a download of server items needs.
    pub connected: bool,
    /// The `user@host:port` of this window.
    pub server: &'a str,
    /// What the server of this window has.
    pub tools: ArchiveTools,
}

/// Why Paste is off in a pane (the tooltip of the menu line).
///
/// @param check what is known.
/// @return None when Paste is on; else the tooltip, empty for a pane that is not ready (as
///   Rename has none). A cut pasted into the folder it came from is on and does nothing.
pub fn paste_blocker(check: &PasteCheck<'_>) -> Option<String> {
    let Some(content) = check.content else {
        return Some("Nothing to paste.".to_owned());
    };
    if !check.ready {
        return Some(String::new());
    }
    let items = &content.items;
    if items.side() == Side::Remote {
        if content.origin.server != check.server {
            return Some(format!(
                "These files are on {}. Open them there, or download them first.",
                content.origin.host
            ));
        }
        if !check.connected {
            return Some("Not connected.".to_owned());
        }
        // A copy on the server needs `cp`; a cut moves by renames first.
        if check.into == Side::Remote
            && let Some(reason) = check.tools.paste_off_reason(content.cut)
        {
            return Some(reason.to_owned());
        }
    }
    if items.side() == check.into && pasted_into_itself(items, check.folder) {
        return Some(INTO_ITSELF.to_owned());
    }
    None
}

/// The names of the cut items that sit in the folder a pane shows: their rows are faded.
///
/// @param items what was cut.
/// @param folder the folder the pane shows.
/// @return the names; empty when the items are in another folder.
pub fn names_in_folder(items: &PasteItems, folder: &Folder) -> Vec<String> {
    match items {
        PasteItems::Remote {
            folder: from,
            names,
        } => {
            if folder.is_local() || !same_folder(Side::Remote, from, folder) {
                return Vec::new();
            }
            names.clone()
        }
        PasteItems::Local(paths) => {
            if !folder.is_local() {
                return Vec::new();
            }
            paths
                .iter()
                .filter(|path| {
                    path.parent()
                        .and_then(Folder::from_local_path)
                        .is_some_and(|parent| same_folder(Side::Local, &parent, folder))
                })
                .filter_map(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect()
        }
    }
}

#[cfg(test)]
mod tests;
