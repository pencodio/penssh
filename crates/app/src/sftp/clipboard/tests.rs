//! Tests of the shared clipboard and its rules.

use super::*;
use penssh_core::archive::ToolSet;
use std::path::PathBuf;
use system::{ClipboardFiles, MemoryClipboard};

/// A clipboard that follows a Windows clipboard in memory, and that Windows clipboard.
fn following() -> (Clipboard, MemoryClipboard) {
    let memory = MemoryClipboard::default();
    (Clipboard::with_system(Box::new(memory.clone())), memory)
}

#[test]
fn cut_and_copy_put_files_or_server_paths_on_the_windows_clipboard() {
    let (clipboard, memory) = following();
    clipboard.put(local_items(true)).unwrap();
    assert_eq!(
        memory.files_now(),
        Some(ClipboardFiles {
            paths: vec![PathBuf::from("D:\\Photos\\a.jpg")],
            cut: true,
        })
    );
    clipboard.put(server_items(false)).unwrap();
    assert_eq!(memory.files_now(), None);
    assert_eq!(
        memory.text_now().as_deref(),
        Some("/var/www/shop/index.php\r\n/var/www/shop/css")
    );
}

#[test]
fn a_windows_clipboard_in_use_still_fills_penssh_s_own() {
    let (clipboard, memory) = following();
    memory.set_locked(true);
    assert!(clipboard.put(local_items(false)).is_err());
    assert_eq!(clipboard.content(), Some(local_items(false)));
    // Its own write failed, so the × leaves the Windows clipboard alone.
    memory.set_locked(false);
    memory.copy_text_elsewhere("kept");
    clipboard.clear(false).unwrap();
    assert_eq!(memory.text_now().as_deref(), Some("kept"));
}

#[test]
fn only_another_program_s_change_replaces_or_drops_the_content() {
    let (clipboard, memory) = following();
    clipboard.put(server_items(true)).unwrap();
    // PenSSH's own write is not another program's copy.
    clipboard.follow_windows(false);
    assert_eq!(clipboard.content(), Some(server_items(true)));

    // Explorer cuts two files: they wait for a paste, faded in no window.
    let generation = clipboard.generation();
    memory.copy_files_elsewhere(&["E:\\a.txt", "E:\\b"], true);
    clipboard.follow_windows(false);
    let content = clipboard.content().unwrap();
    assert_eq!(
        content.items,
        PasteItems::Local(vec![PathBuf::from("E:\\a.txt"), PathBuf::from("E:\\b")])
    );
    assert!(content.cut);
    assert_eq!(content.origin.window, None);
    assert!(clipboard.generation() > generation);

    // Text is never pasted as files: it drops the content.
    memory.copy_text_elsewhere("hello");
    clipboard.follow_windows(false);
    assert_eq!(clipboard.content(), None);
}

#[test]
fn a_pasted_cut_clears_only_what_was_pasted() {
    // Explorer cut A; while the question was open Explorer cut B: B stays, and Explorer is not
    // told B was pasted.
    let (clipboard, memory) = following();
    memory.copy_files_elsewhere(&["E:\\a.txt"], true);
    clipboard.follow_windows(false);
    let pasted = clipboard.content().unwrap();
    memory.copy_files_elsewhere(&["E:\\b.txt"], true);
    clipboard.clear_pasted(&pasted).unwrap();
    assert_eq!(memory.moved_reports(), 0);
    assert!(memory.files_now().is_some());
    let items = clipboard.content().unwrap().items;
    assert_eq!(items, PasteItems::Local(vec![PathBuf::from("E:\\b.txt")]));

    // Another window cut meanwhile: its cut stays too.
    clipboard.put(local_items(true)).unwrap();
    let pasted = clipboard.content().unwrap();
    clipboard.put(server_items(true)).unwrap();
    clipboard.clear_pasted(&pasted).unwrap();
    assert_eq!(clipboard.content(), Some(server_items(true)));
    assert!(memory.text_now().is_some());

    // Nothing changed: both are emptied.
    clipboard.clear_pasted(&server_items(true)).unwrap();
    assert_eq!(clipboard.content(), None);
    assert_eq!(memory.text_now(), None);
}

#[test]
fn clearing_empties_the_windows_clipboard_only_when_it_holds_penssh_s_items() {
    // The × after PenSSH's own copy: both are emptied.
    let (clipboard, memory) = following();
    clipboard.put(local_items(false)).unwrap();
    clipboard.clear(false).unwrap();
    assert_eq!(memory.files_now(), None);
    assert_eq!(clipboard.content(), None);

    // The × on files Explorer copied: Explorer's clipboard stays, and they do not come back.
    memory.copy_files_elsewhere(&["E:\\a.txt"], false);
    clipboard.follow_windows(false);
    clipboard.clear(false).unwrap();
    assert!(memory.files_now().is_some());
    clipboard.follow_windows(false);
    assert_eq!(clipboard.content(), None);

    // A paste of Explorer's cut empties it, and Explorer is told PenSSH moves the files.
    memory.copy_files_elsewhere(&["E:\\a.txt"], true);
    clipboard.follow_windows(false);
    clipboard.clear(true).unwrap();
    assert_eq!(memory.files_now(), None);
    assert_eq!(memory.moved_reports(), 1);

    // Another program copied after PenSSH's own cut, before it was read: that copy stays.
    clipboard.put(local_items(true)).unwrap();
    memory.copy_text_elsewhere("newer");
    clipboard.clear(true).unwrap();
    assert_eq!(memory.text_now().as_deref(), Some("newer"));
    assert_eq!(memory.moved_reports(), 1);
}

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
    assert_eq!(
        paste_blocker(&check).as_deref(),
        Some("The server does not run commands (SFTP only).")
    );
    // A copy needs cp; a cut moves by renames first.
    check.tools = ArchiveTools::Found(ToolSet {
        cp: false,
        mv: false,
        ..ToolSet::all()
    });
    assert_eq!(
        paste_blocker(&check).as_deref(),
        Some("cp was not found on the server.")
    );
    let cut = server_items(true);
    check.content = Some(&cut);
    assert_eq!(paste_blocker(&check), None);
    check.content = Some(&content);
    check.tools = ArchiveTools::Unknown;
    assert_eq!(
        paste_blocker(&check).as_deref(),
        Some("Checking the server's tools…")
    );
    check.tools = ArchiveTools::NoCommands;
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
    clipboard.clear(false).unwrap();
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
