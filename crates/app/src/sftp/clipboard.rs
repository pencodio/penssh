// Design screens: 2.6, 2.6b, 2.6d, 2.16 (the Cut, Copy and Paste lines), 2.21 and 2.21b (what
// waits on the clipboard, in the status bar and as faded cut rows).

//! The clipboard of Cut, Copy and Paste in the SFTP windows (docs/spec.md, Milestone 13,
//! "Decisions" and "Menu lines and keys"): what was cut or copied, shared by all windows of this
//! PenSSH, and the rules that tell whether Paste is on, why it is off, and which rows are faded.
//!
//! The app makes one [`Clipboard`] and hands it to every SFTP window, like the places store. It
//! is PenSSH's own clipboard only. The Windows side (step 4: `CF_HDROP` for Explorer) plugs in
//! at three points: [`Clipboard::set`] is where the window also writes the Windows clipboard,
//! [`ClipContent::origin`] has `window: None` for items another program copied, and a read of
//! the Windows clipboard before a paste or a menu opens replaces the content with
//! [`Clipboard::set`] when its sequence number changed.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use penssh_core::agent::Notify;
use penssh_core::archive::ArchiveTools;
use penssh_core::archive::tools::NO_COMMANDS;
use penssh_core::paste::{INTO_ITSELF, PasteItems, pasted_into_itself, same_folder};
use penssh_core::sftp::{Folder, Side};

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
#[derive(Default)]
struct Shared {
    content: Option<ClipContent>,
    /// The ids given to windows so far.
    windows: u64,
    /// Counts the changes of the content, so a window can tell when to look again.
    generation: u64,
    /// Wakes each window (by its id) that wants a repaint when the content changes.
    wakers: Vec<(u64, Notify)>,
}

/// The clipboard shared by all SFTP windows of this PenSSH. Cloning it gives another handle on
/// the same clipboard.
#[derive(Clone, Default)]
pub struct Clipboard {
    shared: Arc<Mutex<Shared>>,
}

impl Clipboard {
    /// Makes an empty clipboard.
    ///
    /// @return the clipboard.
    pub fn new() -> Clipboard {
        Clipboard::default()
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

    /// Replaces what waits for a paste (Cut or Copy anywhere).
    ///
    /// @param content the new content.
    pub fn set(&self, content: ClipContent) {
        let mut shared = self.lock();
        shared.content = Some(content);
        Clipboard::changed(shared);
    }

    /// Empties the clipboard: the × button, or a paste of a cut that was sent.
    pub fn clear(&self) {
        let mut shared = self.lock();
        shared.content = None;
        Clipboard::changed(shared);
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
        if check.into == Side::Remote && check.tools == ArchiveTools::NoCommands {
            return Some(NO_COMMANDS.to_owned());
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
mod tests {
    use super::*;
    use penssh_core::archive::ToolSet;
    use std::path::PathBuf;

    const SERVER: &str = "deploy@web-01:22";

    fn shop() -> Folder {
        Folder::remote(vec!["var".to_owned(), "www".to_owned(), "shop".to_owned()])
    }

    fn server_items(cut: bool) -> ClipContent {
        ClipContent {
            items: PasteItems::Remote {
                folder: shop(),
                names: vec!["index.php".to_owned(), "css".to_owned()],
            },
            cut,
            origin: Origin {
                window: Some(1),
                server: SERVER.to_owned(),
                host: "web-01".to_owned(),
            },
        }
    }

    fn local_items(cut: bool) -> ClipContent {
        ClipContent {
            items: PasteItems::Local(vec![PathBuf::from("D:\\Photos\\a.jpg")]),
            cut,
            origin: Origin {
                window: Some(1),
                server: String::new(),
                host: String::new(),
            },
        }
    }

    /// Paste is on in the pane and the folder, as far as these rules go.
    fn blocker(content: Option<&ClipContent>, into: Side, folder: &Folder) -> Option<String> {
        paste_blocker(&PasteCheck {
            content,
            into,
            folder,
            ready: true,
            connected: true,
            server: SERVER,
            tools: ArchiveTools::Found(ToolSet::all()),
        })
    }

    #[test]
    fn the_status_text_counts_items_and_names_the_place() {
        let text = |count, cut, on_server| {
            status_text(Summary {
                count,
                cut,
                on_server,
            })
        };
        assert_eq!(text(3, false, false), "3 items copied on this PC");
        assert_eq!(text(1, true, true), "1 item cut on the server");
    }

    #[test]
    fn paste_is_off_for_each_reason_with_its_tooltip() {
        let other = Folder::remote(vec!["srv".to_owned()]);
        assert_eq!(
            blocker(None, Side::Remote, &other).as_deref(),
            Some("Nothing to paste.")
        );
        let content = server_items(false);
        let mut check = PasteCheck {
            content: Some(&content),
            into: Side::Remote,
            folder: &other,
            ready: false,
            connected: true,
            server: SERVER,
            tools: ArchiveTools::Found(ToolSet::all()),
        };
        assert_eq!(paste_blocker(&check).as_deref(), Some(""));
        check.ready = true;
        assert_eq!(paste_blocker(&check), None);
        check.server = "root@db-02:22";
        assert_eq!(
            paste_blocker(&check).as_deref(),
            Some("These files are on web-01. Open them there, or download them first.")
        );
        check.server = SERVER;
        check.tools = ArchiveTools::NoCommands;
        assert_eq!(paste_blocker(&check).as_deref(), Some(NO_COMMANDS));
        // Server items going to this PC are a download: no commands needed.
        let here = Folder::local("D:", Vec::new());
        check.into = Side::Local;
        check.folder = &here;
        assert_eq!(paste_blocker(&check), None);
        check.connected = false;
        assert_eq!(paste_blocker(&check).as_deref(), Some("Not connected."));
    }

    #[test]
    fn paste_is_off_into_the_folder_itself_but_not_the_folder_it_came_from() {
        let content = server_items(false);
        let inside = Folder::remote(vec![
            "var".to_owned(),
            "www".to_owned(),
            "shop".to_owned(),
            "css".to_owned(),
            "img".to_owned(),
        ]);
        assert_eq!(
            blocker(Some(&content), Side::Remote, &inside).as_deref(),
            Some(INTO_ITSELF)
        );
        assert_eq!(blocker(Some(&content), Side::Remote, &shop()), None);
        // A local copy into a folder on this PC is not checked against server paths.
        let local = local_items(false);
        let drive = Folder::local("D:", vec!["Photos".to_owned()]);
        assert_eq!(blocker(Some(&local), Side::Local, &drive), None);
    }

    #[test]
    fn only_the_items_in_the_shown_folder_fade() {
        let content = server_items(true);
        assert_eq!(
            names_in_folder(&content.items, &shop()),
            ["index.php", "css"]
        );
        let elsewhere = Folder::remote(vec!["tmp".to_owned()]);
        assert!(names_in_folder(&content.items, &elsewhere).is_empty());
        // The same names on this PC are not the server's items.
        assert!(names_in_folder(&content.items, &Folder::local("D:", Vec::new())).is_empty());
        let local = local_items(true);
        let photos = Folder::local("d:", vec!["PHOTOS".to_owned()]);
        assert_eq!(names_in_folder(&local.items, &photos), ["a.jpg"]);
    }

    #[test]
    fn a_change_counts_a_generation_and_wakes_the_windows() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let clipboard = Clipboard::new();
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&woken);
        let wake: Notify = Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let link = ClipboardLink::join(clipboard.clone(), Some(wake));
        let before = clipboard.generation();
        clipboard.set(local_items(true));
        clipboard.clear();
        assert_eq!(clipboard.generation(), before + 2);
        assert_eq!(woken.load(Ordering::SeqCst), 2);
        drop(link);
        clipboard.set(local_items(false));
        assert_eq!(
            woken.load(Ordering::SeqCst),
            2,
            "a closed window is not woken"
        );
    }

    #[test]
    fn a_closed_window_drops_its_server_items_but_not_local_ones() {
        let clipboard = Clipboard::new();
        let first = ClipboardLink::join(clipboard.clone(), None);
        let second = ClipboardLink::join(clipboard.clone(), None);
        assert_ne!(first.window, second.window);
        let mut server = server_items(true);
        server.origin.window = Some(first.window);
        clipboard.set(server);
        drop(second);
        assert!(
            clipboard.summary().is_some(),
            "another window's close keeps them"
        );
        drop(first);
        assert!(clipboard.summary().is_none());
        let mut local = local_items(true);
        local.origin.window = Some(99);
        clipboard.set(local);
        clipboard.window_closed(99);
        assert!(clipboard.summary().is_some(), "items on this PC stay");
    }
}
