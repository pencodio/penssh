//! Unit tests of this module.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{
    BitBox, ChmodItem, ChmodOutcome, ChmodProgress, ChmodRequest, ChmodSession, FolderItem,
    MAX_IN_FLIGHT, ModeChange, Scope, boxes_of, change, mode_of_boxes, mode_text, octal_text,
    parse_long_name, parse_octal,
};
use crate::entry::{Entry, EntryKind};

#[test]
fn long_names_of_openssh_give_owner_and_group() {
    let names = parse_long_name("-rw-r--r--    1 deploy   www-data   612 Nov 30 10:02 .env");
    assert_eq!(names.owner.as_deref(), Some("deploy"));
    assert_eq!(names.group.as_deref(), Some("www-data"));
    let folder = parse_long_name("drwxr-xr-x    5 root     root         4096 Dec  1 08:00 etc");
    assert_eq!(folder.owner.as_deref(), Some("root"));
    assert_eq!(folder.group.as_deref(), Some("root"));
}

#[test]
fn a_file_name_with_spaces_after_the_date_does_not_matter() {
    let names = parse_long_name(
        "lrwxrwxrwx    1 deploy   deploy       11 Dec  5 11:21 my current -> releases/42",
    );
    assert_eq!(names.owner.as_deref(), Some("deploy"));
    assert_eq!(names.group.as_deref(), Some("deploy"));
}

#[test]
fn short_or_odd_lines_give_no_names() {
    for line in [
        "",
        "-rw-r--r-- 1 deploy",
        "drwxr-xr-x 2",
        "index.php",
        "-rw-r--r-- x deploy www-data 612 Nov 30 10:02 a",
        "-rw-r--r--+ 1 deploy www-data 612 Nov 30 10:02 a",
        "?rw-r--r-- 1 deploy www-data 612 Nov 30 10:02 a",
        // An owner or group name with a space shifts the fields after it.
        "-rw-r--r-- 1 john smith www-data 612 Nov 30 10:02 a",
        "-rw-r--r-- 1 deploy domain users 612 Nov 30 10:02 a",
        "-rw-r--r-- 1 deploy www-data 612 Nov 30",
    ] {
        assert_eq!(
            parse_long_name(line),
            super::LongNameOwners::default(),
            "{line:?}"
        );
    }
    // A server without names writes numbers: they are taken as they are.
    let numbers = parse_long_name("drwxr-xr-x 0 1000 33 0 Jan  1  1970 foo");
    assert_eq!(numbers.owner.as_deref(), Some("1000"));
    assert_eq!(numbers.group.as_deref(), Some("33"));
}

#[test]
fn a_forty_character_name_is_not_trusted() {
    let long = "a".repeat(40);
    let line = format!("-rw-r--r--    1 {long} www-data   612 Nov 30 10:02 .env");
    let names = parse_long_name(&line);
    assert_eq!(names.owner, None);
    assert_eq!(names.group.as_deref(), Some("www-data"));
    let just_fits = "b".repeat(32);
    let line = format!("-rw-r--r--    1 {just_fits} www-data   612 Nov 30 10:02 .env");
    assert_eq!(parse_long_name(&line).owner, Some(just_fits));
}

#[test]
fn the_permission_text_follows_ls() {
    assert_eq!(mode_text(Some(0o644)), "rw-r--r--");
    assert_eq!(mode_text(Some(0o4755)), "rwsr-xr-x");
    assert_eq!(mode_text(Some(0o2750)), "rwxr-s---");
    assert_eq!(mode_text(Some(0o1777)), "rwxrwxrwt");
    assert_eq!(mode_text(Some(0o4644)), "rwSr--r--");
    assert_eq!(mode_text(Some(0o1640)), "rw-r----T");
    assert_eq!(mode_text(None), "");
}

#[test]
fn the_octal_field_takes_three_or_four_digits_from_0_to_7() {
    assert_eq!(parse_octal("644"), Some(0o644));
    assert_eq!(parse_octal("0644"), Some(0o644));
    assert_eq!(parse_octal(" 4755 "), Some(0o4755));
    assert_eq!(parse_octal("648"), None);
    assert_eq!(parse_octal("8"), None);
    assert_eq!(parse_octal(""), None);
    assert_eq!(parse_octal("64"), None);
    assert_eq!(parse_octal("07777"), None);
    assert_eq!(parse_octal("+644"), None);
    assert_eq!(octal_text(0o644), "0644");
    assert_eq!(octal_text(0o104_755), "4755");
}

#[test]
fn masks_keep_dash_bits_of_each_item() {
    use BitBox::{Dash, Empty, Ticked};
    // 2.12b: html 0755, uploads 0775, index.php 0644.
    let modes = [0o755, 0o775, 0o644];
    let mut boxes = boxes_of(&modes);
    assert_eq!(
        boxes,
        [
            Ticked, Ticked, Dash, Ticked, Dash, Dash, Ticked, Empty, Dash, Empty, Empty, Empty
        ]
    );
    assert_eq!(mode_of_boxes(&boxes), None);
    // Untick group write's dash: group write goes, the other dashes stay per item.
    boxes[4] = Empty;
    let masks = ModeChange::from_boxes(&boxes);
    assert_eq!(masks.set, 0o644);
    assert_eq!(masks.clear, 0o7000 | 0o020 | 0o002);
    assert_eq!(masks.apply(0o755), 0o755);
    assert_eq!(masks.apply(0o775), 0o755);
    assert_eq!(masks.apply(0o644), 0o644);
    assert_eq!(masks.apply(0o104_775), 0o755);
    assert!(masks.changes_any(&modes));
    assert!(!masks.changes_any(&[0o755, 0o644]));
    // A full octal removes every dash.
    let typed = super::boxes_of_mode(0o640);
    assert_eq!(mode_of_boxes(&typed), Some(0o640));
    let full = ModeChange::from_boxes(&typed);
    assert_eq!(full.apply(0o4777), 0o640);
}

#[test]
fn a_dash_box_cycles_back_to_a_dash() {
    assert_eq!(BitBox::Dash.clicked(true), BitBox::Ticked);
    assert_eq!(BitBox::Ticked.clicked(true), BitBox::Empty);
    assert_eq!(BitBox::Empty.clicked(true), BitBox::Dash);
    assert_eq!(BitBox::Empty.clicked(false), BitBox::Ticked);
    assert_eq!(BitBox::Ticked.clicked(false), BitBox::Empty);
}

#[test]
fn the_scope_never_includes_links() {
    assert!(Scope::FilesAndFolders.includes(EntryKind::File));
    assert!(Scope::FilesAndFolders.includes(EntryKind::Folder));
    assert!(!Scope::FilesAndFolders.includes(EntryKind::Symlink));
    assert!(Scope::OnlyFiles.includes(EntryKind::File));
    assert!(!Scope::OnlyFiles.includes(EntryKind::Folder));
    assert!(Scope::OnlyFolders.includes(EntryKind::Folder));
    assert!(!Scope::OnlyFolders.includes(EntryKind::File));
    assert!(!Scope::OnlyFolders.includes(EntryKind::Symlink));
}

#[test]
fn the_tooltip_leaves_out_what_is_unknown() {
    let mut entry = Entry::new(".env", EntryKind::File, 612, None);
    assert_eq!(entry.rights_tooltip(), "");
    entry.uid = Some(1000);
    entry.gid = Some(33);
    entry.permissions = Some(0o644);
    assert_eq!(entry.rights_tooltip(), "Owner 1000 · group 33 · 0644");
    entry.owner = Some("deploy".to_owned());
    entry.group = Some("www-data".to_owned());
    assert_eq!(
        entry.rights_tooltip(),
        "Owner deploy (1000) · group www-data (33) · 0644"
    );
    entry.uid = None;
    entry.gid = None;
    entry.owner = None;
    entry.group = Some("www-data".to_owned());
    assert_eq!(entry.rights_tooltip(), "Group www-data · 0644");
}

#[test]
fn the_footer_counts_items_with_a_plus_while_folders_are_read() {
    let running = ChmodProgress {
        done: 340,
        total: 1204,
        more: true,
    };
    assert_eq!(
        running.footer_text().as_deref(),
        Some("Changing permissions… 340 of 1 204+ items")
    );
    let known = ChmodProgress {
        done: 2,
        total: 3,
        more: false,
    };
    assert_eq!(
        known.footer_text().as_deref(),
        Some("Changing permissions… 2 of 3 items")
    );
    let one = ChmodProgress {
        done: 0,
        total: 1,
        more: false,
    };
    assert_eq!(one.footer_text(), None);
}

#[test]
fn messages_name_one_item_or_count_many() {
    let one = ChmodOutcome {
        total: 1,
        first: Some(("index.php".to_owned(), 0o644)),
        failures: Vec::new(),
        skipped_links: vec!["current".to_owned()],
    };
    let messages = one.messages("/var/www/shop");
    assert_eq!(
        messages.info,
        [
            "Skipped the link current: the permissions of links are not changed.",
            "Changed the permissions of index.php to rw-r--r--."
        ]
    );
    assert_eq!(messages.banner, None);

    let many = ChmodOutcome {
        total: 1204,
        first: Some(("html".to_owned(), 0o755)),
        ..ChmodOutcome::default()
    };
    assert_eq!(
        many.messages("/var/www/shop").info,
        ["Changed the permissions of 1 204 items in /var/www/shop."]
    );

    let failed = ChmodOutcome {
        total: 12,
        first: Some(("html".to_owned(), 0o755)),
        failures: vec![
            (
                "/var/www/shop/html/a".to_owned(),
                "Permission denied.".to_owned(),
            ),
            (
                "/var/www/shop/html/b".to_owned(),
                "No such file or folder.".to_owned(),
            ),
        ],
        skipped_links: Vec::new(),
    };
    let messages = failed.messages("/var/www/shop");
    assert!(messages.info.is_empty());
    assert_eq!(
        messages.errors,
        [
            "/var/www/shop/html/a: Permission denied.",
            "/var/www/shop/html/b: No such file or folder."
        ]
    );
    assert_eq!(
        messages.banner,
        Some((
            "Could not change the permissions of 2 of 12 items.".to_owned(),
            "Permission denied.".to_owned()
        ))
    );

    let one_failed = ChmodOutcome {
        total: 1,
        first: Some(("config.php".to_owned(), 0o600)),
        failures: vec![(
            "/var/www/shop/config.php".to_owned(),
            "Permission denied.".to_owned(),
        )],
        skipped_links: Vec::new(),
    };
    assert_eq!(
        one_failed.messages("/var/www/shop").banner,
        Some((
            "Could not change the permissions of config.php.".to_owned(),
            "Permission denied.".to_owned()
        ))
    );
}

/// A fake server tree: paths to kind and bits, with links that point into another tree.
struct FakeTree {
    entries: Mutex<BTreeMap<String, (EntryKind, u32)>>,
    /// Paths whose `setstat` fails.
    refuse: Vec<String>,
    /// `setstat` requests now in flight, and the most seen at once.
    in_flight: AtomicUsize,
    most_in_flight: AtomicUsize,
    set_calls: Mutex<Vec<String>>,
}

impl FakeTree {
    fn new(entries: &[(&str, EntryKind, u32)]) -> FakeTree {
        FakeTree {
            entries: Mutex::new(
                entries
                    .iter()
                    .map(|(path, kind, mode)| ((*path).to_owned(), (*kind, *mode)))
                    .collect(),
            ),
            refuse: Vec::new(),
            in_flight: AtomicUsize::new(0),
            most_in_flight: AtomicUsize::new(0),
            set_calls: Mutex::new(Vec::new()),
        }
    }

    fn mode(&self, path: &str) -> u32 {
        self.entries.lock().unwrap()[path].1
    }

    fn set_calls(&self) -> Vec<String> {
        let mut calls = self.set_calls.lock().unwrap().clone();
        calls.sort();
        calls
    }
}

/// Fails like a server when a folder above a path cannot be entered by its owner.
fn searchable(entries: &BTreeMap<String, (EntryKind, u32)>, path: &str) -> Result<(), String> {
    let mut above = path;
    while let Some(slash) = above.rfind('/') {
        above = &above[..slash];
        if let Some((EntryKind::Folder, mode)) = entries.get(above)
            && mode & 0o100 == 0
        {
            return Err("Permission denied.".to_owned());
        }
    }
    Ok(())
}

impl ChmodSession for FakeTree {
    async fn read_folder(&self, path: &str) -> Result<Vec<FolderItem>, String> {
        // As a real server for its owner: every folder above must be enterable, the
        // folder readable; without its own execute bit the names cannot be looked at, so
        // OpenSSH leaves them out.
        let entries = self.entries.lock().unwrap();
        searchable(&entries, path)?;
        match entries.get(path) {
            Some((EntryKind::Folder, mode)) if mode & 0o400 == 0 => {
                return Err("Permission denied.".to_owned());
            }
            Some((EntryKind::Folder, mode)) if mode & 0o100 == 0 => return Ok(Vec::new()),
            Some((EntryKind::Folder, _)) => {}
            _ => return Err("No such file or folder.".to_owned()),
        }
        let prefix = format!("{path}/");
        Ok(entries
            .iter()
            .filter_map(|(child, (kind, mode))| {
                let name = child.strip_prefix(&prefix)?;
                (!name.contains('/')).then(|| FolderItem {
                    name: name.to_owned(),
                    kind: *kind,
                    mode: Some(*mode),
                })
            })
            .collect())
    }

    async fn kind_and_mode(&self, path: &str) -> Result<(EntryKind, Option<u32>), String> {
        let entries = self.entries.lock().unwrap();
        searchable(&entries, path)?;
        entries
            .get(path)
            .map(|(kind, mode)| (*kind, Some(*mode)))
            .ok_or_else(|| "No such file or folder.".to_owned())
    }

    async fn set_mode(&self, path: &str, mode: u32) -> Result<(), String> {
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_in_flight.fetch_max(now, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        self.set_calls.lock().unwrap().push(path.to_owned());
        if self.refuse.iter().any(|refused| refused == path) {
            return Err("Permission denied.".to_owned());
        }
        let mut entries = self.entries.lock().unwrap();
        searchable(&entries, path)?;
        match entries.get_mut(path) {
            // setstat on a link changes its target; the walk must never send one.
            Some((EntryKind::Symlink, _)) => panic!("setstat sent for the link {path}"),
            Some(entry) => {
                entry.1 = mode;
                Ok(())
            }
            None => Err("No such file or folder.".to_owned()),
        }
    }
}

fn run(
    tree: &std::sync::Arc<FakeTree>,
    request: ChmodRequest,
) -> (ChmodOutcome, Vec<ChmodProgress>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reports = Vec::new();
    let outcome = runtime.block_on(change(std::sync::Arc::clone(tree), request, |progress| {
        reports.push(progress);
    }));
    (outcome, reports)
}

fn item(name: &str, kind: EntryKind, mode: u32) -> ChmodItem {
    ChmodItem {
        name: name.to_owned(),
        kind: Some(kind),
        mode: Some(mode),
    }
}

/// `/w/site` with files, a sub folder and a link to `/outside`, plus a link selected next
/// to it.
fn site_tree() -> FakeTree {
    use EntryKind::{File, Folder, Symlink};
    FakeTree::new(&[
        ("/w/site", Folder, 0o755),
        ("/w/site/a.php", File, 0o600),
        ("/w/site/b.php", File, 0o644),
        ("/w/site/sub", Folder, 0o700),
        ("/w/site/sub/c.txt", File, 0o600),
        ("/w/site/to-outside", Symlink, 0o777),
        ("/w/current", Symlink, 0o777),
        ("/w/note.txt", File, 0o600),
        ("/outside", Folder, 0o700),
        ("/outside/secret", File, 0o600),
    ])
}

#[test]
fn only_files_changes_every_file_inside_and_no_folder_or_link() {
    let tree = std::sync::Arc::new(site_tree());
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![
            item("site", EntryKind::Folder, 0o755),
            item("current", EntryKind::Symlink, 0o777),
        ],
        change: ModeChange::from_boxes(&super::boxes_of_mode(0o644)),
        recursive: Some(Scope::OnlyFiles),
    };
    let (outcome, reports) = run(&tree, request);
    assert_eq!(tree.mode("/w/site/a.php"), 0o644);
    assert_eq!(tree.mode("/w/site/sub/c.txt"), 0o644);
    // b.php was 0644 already: counted, no request.
    assert_eq!(tree.set_calls(), ["/w/site/a.php", "/w/site/sub/c.txt"]);
    assert_eq!(tree.mode("/w/site"), 0o755);
    assert_eq!(tree.mode("/w/site/sub"), 0o700);
    assert_eq!(tree.mode("/outside/secret"), 0o600);
    assert_eq!(outcome.total, 3);
    assert!(outcome.failures.is_empty());
    assert_eq!(outcome.skipped_links, ["current"]);
    assert_eq!(
        reports.last(),
        Some(&ChmodProgress {
            done: 3,
            total: 3,
            more: false
        })
    );
}

#[test]
fn only_folders_changes_the_selected_folder_and_those_inside() {
    let tree = std::sync::Arc::new(site_tree());
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![
            item("site", EntryKind::Folder, 0o755),
            item("note.txt", EntryKind::File, 0o600),
        ],
        change: ModeChange {
            set: 0o2000,
            clear: 0,
        },
        recursive: Some(Scope::OnlyFolders),
    };
    let (outcome, _) = run(&tree, request);
    assert_eq!(tree.set_calls(), ["/w/site", "/w/site/sub"]);
    assert_eq!(tree.mode("/w/site"), 0o2755);
    assert_eq!(tree.mode("/w/site/sub"), 0o2700);
    assert_eq!(tree.mode("/w/note.txt"), 0o600);
    assert_eq!(tree.mode("/outside"), 0o700);
    assert_eq!(outcome.total, 2);
}

#[test]
fn without_recursion_only_the_selected_items_change() {
    let tree = std::sync::Arc::new(site_tree());
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![
            item("site", EntryKind::Folder, 0o755),
            ChmodItem {
                name: "note.txt".to_owned(),
                kind: None,
                mode: None,
            },
        ],
        change: ModeChange {
            set: 0,
            clear: 0o022,
        },
        recursive: None,
    };
    let (outcome, _) = run(&tree, request);
    // site was 0755 already: no request; note.txt was read with lstat first.
    assert_eq!(tree.set_calls(), Vec::<String>::new());
    assert_eq!(outcome.total, 2);
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![item("site", EntryKind::Folder, 0o755)],
        change: ModeChange::from_boxes(&super::boxes_of_mode(0o750)),
        recursive: None,
    };
    let (outcome, _) = run(&tree, request);
    assert_eq!(tree.set_calls(), ["/w/site"]);
    assert_eq!(tree.mode("/w/site"), 0o750);
    assert_eq!(tree.mode("/w/site/a.php"), 0o600);
    assert_eq!(
        outcome.messages("/w").info,
        ["Changed the permissions of site to rwxr-x---."]
    );
}

#[test]
fn a_folder_is_read_before_it_loses_its_execute_bit() {
    let tree = std::sync::Arc::new(site_tree());
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![item("site", EntryKind::Folder, 0o755)],
        change: ModeChange::from_boxes(&super::boxes_of_mode(0o644)),
        recursive: Some(Scope::FilesAndFolders),
    };
    let (outcome, _) = run(&tree, request);
    assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    assert_eq!(tree.mode("/w/site"), 0o644);
    assert_eq!(tree.mode("/w/site/sub"), 0o644);
    assert_eq!(tree.mode("/w/site/sub/c.txt"), 0o644);
    assert_eq!(tree.mode("/w/site/a.php"), 0o644);
    // The deepest folder lost its bits first, its parent last.
    let calls = tree.set_calls.lock().unwrap().clone();
    let last_two: Vec<&str> = calls.iter().rev().take(2).map(String::as_str).collect();
    assert_eq!(last_two, ["/w/site", "/w/site/sub"]);
}

#[test]
fn a_recursive_755_fixes_a_tree_after_chmod_644() {
    use EntryKind::{File, Folder};
    let tree = std::sync::Arc::new(FakeTree::new(&[
        ("/w/site", Folder, 0o644),
        ("/w/site/a.php", File, 0o644),
        ("/w/site/sub", Folder, 0o644),
        ("/w/site/sub/deeper", Folder, 0o644),
        ("/w/site/sub/deeper/c.txt", File, 0o644),
    ]));
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![item("site", Folder, 0o644)],
        change: ModeChange::from_boxes(&super::boxes_of_mode(0o755)),
        recursive: Some(Scope::FilesAndFolders),
    };
    let (outcome, _) = run(&tree, request);
    assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    assert_eq!(outcome.total, 5);
    for path in [
        "/w/site",
        "/w/site/a.php",
        "/w/site/sub",
        "/w/site/sub/deeper",
        "/w/site/sub/deeper/c.txt",
    ] {
        assert_eq!(tree.mode(path), 0o755, "{path}");
    }
}

#[test]
fn a_folder_that_cannot_be_read_counts_once() {
    use EntryKind::{File, Folder};
    let tree = std::sync::Arc::new(FakeTree::new(&[
        ("/w/site", Folder, 0o755),
        ("/w/site/a.php", File, 0o644),
        ("/w/site/locked", Folder, 0o311),
    ]));
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![item("site", Folder, 0o755)],
        change: ModeChange {
            set: 0o002,
            clear: 0,
        },
        recursive: Some(Scope::FilesAndFolders),
    };
    let (outcome, reports) = run(&tree, request);
    assert_eq!(outcome.total, 3);
    assert_eq!(
        outcome.failures,
        [("/w/site/locked".to_owned(), "Permission denied.".to_owned())]
    );
    assert_eq!(tree.mode("/w/site/locked"), 0o313);
    assert_eq!(reports.last().map(|progress| progress.done), Some(3));
    assert_eq!(
        outcome.messages("/w").banner.map(|(title, _)| title),
        Some("Could not change the permissions of 1 of 3 items.".to_owned())
    );
}

#[test]
fn a_folder_the_owner_cannot_enter_is_a_failure_not_an_empty_success() {
    use EntryKind::{File, Folder};
    let make_tree = || {
        FakeTree::new(&[
            ("/w/site", Folder, 0o755),
            ("/w/site/closed", Folder, 0o600),
            ("/w/site/closed/inside.txt", File, 0o600),
        ])
    };
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![item("site", Folder, 0o755)],
        change: ModeChange {
            set: 0o002,
            clear: 0,
        },
        recursive: Some(Scope::FilesAndFolders),
    };
    let tree = std::sync::Arc::new(make_tree());
    let (outcome, _) = run(&tree, request.clone());
    // It got its own bit, but nothing inside could be reached.
    assert_eq!(tree.mode("/w/site/closed"), 0o602);
    assert_eq!(tree.mode("/w/site/closed/inside.txt"), 0o600);
    assert_eq!(outcome.total, 2);
    assert_eq!(
        outcome.failures,
        [("/w/site/closed".to_owned(), "Permission denied.".to_owned())]
    );

    // Not read and not changed either: still one item and one Log line.
    let mut refusing = make_tree();
    refusing.refuse = vec!["/w/site/closed".to_owned()];
    let tree = std::sync::Arc::new(refusing);
    let (outcome, _) = run(&tree, request);
    assert_eq!(outcome.failures.len(), 2);
    let messages = outcome.messages("/w");
    assert_eq!(messages.errors, ["/w/site/closed: Permission denied."]);
    assert_eq!(
        messages.banner.map(|(title, _)| title),
        Some("Could not change the permissions of 1 of 2 items.".to_owned())
    );
}

#[test]
fn failures_are_recorded_and_the_rest_goes_on() {
    let mut tree = site_tree();
    tree.refuse = vec!["/w/site/a.php".to_owned()];
    let tree = std::sync::Arc::new(tree);
    let request = ChmodRequest {
        folder: "/w".to_owned(),
        items: vec![
            item("site", EntryKind::Folder, 0o755),
            ChmodItem {
                name: "gone.txt".to_owned(),
                kind: None,
                mode: None,
            },
        ],
        change: ModeChange::from_boxes(&super::boxes_of_mode(0o640)),
        recursive: Some(Scope::OnlyFiles),
    };
    let (outcome, reports) = run(&tree, request);
    assert_eq!(tree.mode("/w/site/b.php"), 0o640);
    assert_eq!(tree.mode("/w/site/sub/c.txt"), 0o640);
    let mut failures = outcome.failures.clone();
    failures.sort();
    assert_eq!(
        failures,
        [
            (
                "/w/gone.txt".to_owned(),
                "No such file or folder.".to_owned()
            ),
            ("/w/site/a.php".to_owned(), "Permission denied.".to_owned()),
        ]
    );
    assert_eq!(outcome.total, 4);
    assert_eq!(reports.last().map(|progress| progress.done), Some(4));
    assert_eq!(
        outcome.messages("/w").banner.map(|(title, _)| title),
        Some("Could not change the permissions of 2 of 4 items.".to_owned())
    );
}

#[test]
fn at_most_64_requests_are_in_flight() {
    let mut entries = vec![("/big".to_owned(), EntryKind::Folder, 0o755)];
    for number in 0..300 {
        entries.push((format!("/big/file-{number}"), EntryKind::File, 0o600));
    }
    let borrowed: Vec<(&str, EntryKind, u32)> = entries
        .iter()
        .map(|(path, kind, mode)| (path.as_str(), *kind, *mode))
        .collect();
    let tree = std::sync::Arc::new(FakeTree::new(&borrowed));
    let request = ChmodRequest {
        folder: "/".to_owned(),
        items: vec![item("big", EntryKind::Folder, 0o755)],
        change: ModeChange::from_boxes(&super::boxes_of_mode(0o644)),
        recursive: Some(Scope::OnlyFiles),
    };
    let (outcome, _) = run(&tree, request);
    assert_eq!(outcome.total, 300);
    assert_eq!(tree.set_calls().len(), 300);
    assert_eq!(tree.most_in_flight.load(Ordering::SeqCst), MAX_IN_FLIGHT);
}
