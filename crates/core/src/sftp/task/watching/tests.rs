//! Tests of the quiet listings and the local folder watch: the pace on its own, and a window's
//! task without a connection on temporary folders of the system drive.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use super::super::listing::{Cover, ListGate};
use super::super::{Core, Done, Setup};
use super::{QuietPace, nearest_open};
use crate::folder_watch::{Unfollowed, WatchReport};
use crate::sftp::WindowPlaces;
use crate::sftp::link::Link;
use crate::sftp::transfers::{TransferDone, Transfers};
use crate::sftp::{Folder, ListKind, SftpCommand, SftpSnapshot, Shared, Side};
use crate::ssh::LogLevel;
use crate::ssh::plan::{HostRef, Plan};

mod rows;
mod unknown_home;

/// How long a test waits for the task's work.
const WAIT: Duration = Duration::from_secs(5);

/// How long a row that ended waits for its listing.
const FIRST_LISTING_AFTER: Duration = Duration::from_millis(200);

/// A temporary folder; deleted when dropped.
struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl TempRoot {
    /// Makes a temporary folder with the given subfolders.
    fn new(folders: &[&str]) -> TempRoot {
        let path = std::env::temp_dir().join(format!(
            "penssh-quiet-test-{}",
            crate::profiles::new_id(&[])
        ));
        for folder in folders {
            std::fs::create_dir_all(path.join(folder)).unwrap();
        }
        std::fs::create_dir_all(&path).unwrap();
        TempRoot(path)
    }

    /// A folder inside, as a pane folder.
    fn folder(&self, relative: &str) -> Folder {
        Folder::from_local_path(&self.0.join(relative)).unwrap()
    }
}

/// A window's task without a connection, and the channel its work reports to.
struct Window {
    core: Core,
    done: mpsc::UnboundedReceiver<Done>,
    _transfers: mpsc::UnboundedReceiver<TransferDone>,
}

impl Window {
    fn new() -> Window {
        let plan = Plan {
            title: "web-01".to_owned(),
            target: HostRef::Profile("test".to_owned()),
            hops: Vec::new(),
            remote_folder: String::new(),
        };
        let settings = crate::ssh::Settings {
            known_hosts: std::env::temp_dir().join("penssh-quiet-test-known_hosts"),
            credentials: false,
            home: None,
            settings_file: None,
            tar_stream: false,
            edit_temp: None,
            journal: None,
            open_copies: false,
            places: crate::places::Places::in_memory(crate::places::PlacesData::default()),
        };
        let places = WindowPlaces {
            store: settings.places.clone(),
            host: None,
        };
        let snapshot = SftpSnapshot::starting(&plan);
        let (events, _) = mpsc::unbounded_channel();
        let (done, done_receiver) = mpsc::unbounded_channel();
        let (transfer_done, transfers) = mpsc::unbounded_channel();
        let core = Core {
            setup: Setup {
                plan,
                agent: crate::agent::AgentKeys::fixed(Vec::new()),
                settings,
                notify: Arc::new(|| {}),
            },
            shared: Arc::new(Mutex::new(Shared {
                version: 0,
                snapshot: snapshot.clone(),
            })),
            snapshot,
            link: Link::new(),
            answers: Arc::default(),
            events,
            done,
            attempt: None,
            live: None,
            reply: None,
            prompt_serial: 0,
            requests: 0,
            latest_local: 0,
            latest_remote: 0,
            serial: 0,
            remote_folder: None,
            transfers: Transfers::new(1, false, transfer_done),
            last_tick_publish: Instant::now(),
            chmod: None,
            chmod_serial: 0,
            gate: ListGate::default(),
            lister: None,
            places,
            watching: super::Watching::default(),
        };
        Window {
            core,
            done: done_receiver,
            _transfers: transfers,
        }
    }

    /// Hands the task's finished work to it until the condition holds.
    async fn until(&mut self, what: &str, condition: impl Fn(&Core) -> bool) {
        let end = Instant::now() + WAIT;
        while !condition(&self.core) {
            let left = end.saturating_duration_since(Instant::now());
            let Ok(Some(done)) = tokio::time::timeout(left, self.done.recv()).await else {
                panic!("timed out waiting for {what}");
            };
            self.core.finished(done);
        }
    }

    /// Hands the task the work that finishes within a short while.
    async fn settle(&mut self) {
        while let Ok(Some(done)) =
            tokio::time::timeout(Duration::from_millis(300), self.done.recv()).await
        {
            self.core.finished(done);
        }
    }

    /// Opens a local folder as the user does and waits for its listing.
    async fn open(&mut self, folder: &Folder) {
        self.core
            .list_local(folder.clone(), ListKind::Open, None, Cover::Shown);
        self.until("the listing", |core| !running(core, Side::Local))
            .await;
    }

    /// The folder the local pane shows.
    fn shown(&self) -> Option<Folder> {
        self.core
            .snapshot
            .local
            .listing
            .as_ref()
            .map(|listing| listing.folder.clone())
    }

    /// The Log lines that start with a text.
    fn log_lines(&self, start: &str) -> Vec<String> {
        self.core
            .snapshot
            .log
            .iter()
            .filter(|line| line.text.starts_with(start))
            .map(|line| line.text.clone())
            .collect()
    }
}

/// Whether a listing of the pane runs.
fn running(core: &Core, side: Side) -> bool {
    let answered = match side {
        Side::Local => core.watching.local.answered,
        Side::Remote => core.watching.remote.answered,
    };
    answered < core.latest_request(side)
}

/// The serial and kind of the local pane's listing.
fn local_listing(core: &Core) -> Option<(u64, ListKind)> {
    core.snapshot
        .local
        .listing
        .as_ref()
        .map(|listing| (listing.serial, listing.kind))
}

/// The folder and whether the watch runs, of the local pane's watch.
fn watched(core: &Core) -> Option<(String, u64, bool)> {
    core.watching.watch.as_ref().map(|running| {
        (
            running.folder.text(),
            running.serial,
            running.watch.is_some(),
        )
    })
}

fn run(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(test);
}

#[test]
fn rows_that_end_together_give_one_listing_and_the_next_waits_500_ms_after_it() {
    let start = Instant::now();
    let at = |milliseconds: u64| start + Duration::from_millis(milliseconds);
    let mut pace = QuietPace::default();
    // Three rows end within 100 ms.
    pace.ask(at(0), FIRST_LISTING_AFTER);
    pace.ask(at(50), FIRST_LISTING_AFTER);
    pace.ask(at(100), FIRST_LISTING_AFTER);
    assert!(!pace.start(at(199), false));
    assert!(pace.start(at(200), false));
    assert!(!pace.start(at(300), false), "one listing for the three");
    // A fourth 300 ms later: no sooner than 500 ms after the first started.
    pace.ask(at(400), FIRST_LISTING_AFTER);
    assert!(!pace.start(at(699), false));
    assert!(pace.start(at(700), false));
}

#[test]
fn a_due_listing_waits_while_another_listing_of_the_pane_runs() {
    let start = Instant::now();
    let mut pace = QuietPace::default();
    pace.ask(start, Duration::ZERO);
    assert!(!pace.start(start + Duration::from_secs(1), true));
    assert!(pace.start(start + Duration::from_secs(2), false));
}

#[test]
fn the_nearest_folder_above_that_opens() {
    let gone = Folder::local("D:", vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]);
    let found = nearest_open(&gone, |path| path == Path::new(r"D:\a"));
    assert_eq!(found.map(|folder| folder.text()), Some(r"D:\a".to_owned()));
    let root = nearest_open(&gone, |path| path == Path::new(r"D:\"));
    assert_eq!(root.map(|folder| folder.text()), Some(r"D:\".to_owned()));
    assert_eq!(nearest_open(&gone, |_| false), None);
}

#[test]
fn a_quiet_listing_leaves_the_pane_unmarked_and_shows_in_place() {
    run(async {
        let temp = TempRoot::new(&["a"]);
        let folder = temp.folder("a");
        let mut window = Window::new();
        window.open(&folder).await;
        let (first, _) = local_listing(&window.core).unwrap();
        std::fs::write(temp.0.join(r"a\new.txt"), "new").unwrap();
        let latest = window.core.latest_local;
        window.core.ask_quiet(Side::Local, Duration::ZERO);
        assert!(window.core.latest_local > latest, "it starts at once");
        assert!(!window.core.snapshot.local.loading);
        window
            .until("the quiet listing", |core| {
                local_listing(core).is_some_and(|(serial, _)| serial > first)
            })
            .await;
        let listing = window.core.snapshot.local.listing.clone().unwrap();
        assert_eq!(listing.kind, ListKind::Changed);
        assert!(listing.entries.iter().any(|entry| entry.name == "new.txt"));
        assert!(!window.core.snapshot.local.loading);
        assert_eq!(window.core.snapshot.local.failed_lists, 0);
    });
}

#[test]
fn a_quiet_listing_starts_after_the_listing_that_runs() {
    run(async {
        let temp = TempRoot::new(&["a", "b"]);
        let mut window = Window::new();
        window.open(&temp.folder("a")).await;
        window
            .core
            .list_local(temp.folder("b"), ListKind::Open, None, Cover::Shown);
        let latest = window.core.latest_local;
        window.core.ask_quiet(Side::Local, Duration::ZERO);
        assert_eq!(window.core.latest_local, latest, "it waits");
        window
            .until("the quiet listing to start", |core| {
                core.latest_local > latest
            })
            .await;
        assert!(!window.core.snapshot.local.loading);
        window
            .until("the quiet listing", |core| {
                local_listing(core).is_some_and(|(_, kind)| kind == ListKind::Changed)
            })
            .await;
        assert_eq!(window.shown(), Some(temp.folder("b")));
    });
}

#[test]
fn a_quiet_listing_is_dropped_when_the_user_opens_another_folder_meanwhile() {
    run(async {
        let temp = TempRoot::new(&["a", "b"]);
        let mut window = Window::new();
        window.open(&temp.folder("a")).await;
        let (first, _) = local_listing(&window.core).unwrap();
        window.core.ask_quiet(Side::Local, Duration::ZERO);
        window
            .core
            .list_local(temp.folder("b"), ListKind::Open, None, Cover::Shown);
        window
            .until("both listings", |core| !running(core, Side::Local))
            .await;
        window.settle().await;
        assert_eq!(window.shown(), Some(temp.folder("b")));
        assert_eq!(
            local_listing(&window.core),
            Some((first + 1, ListKind::Open)),
            "the quiet listing of the folder before is not shown"
        );
    });
}

#[test]
fn a_failed_quiet_listing_logs_once_per_folder_and_keeps_the_listing() {
    run(async {
        let temp = TempRoot::new(&["a"]);
        let folder = temp.folder("a");
        let mut window = Window::new();
        window.open(&folder).await;
        let before = local_listing(&window.core);
        let fail = |window: &mut Window| {
            let request = window.core.take_request(Side::Local, Cover::Quiet);
            window.core.finished(Done::Quiet {
                side: Side::Local,
                request,
                folder: folder.clone(),
                result: Err("Access is denied.".to_owned()),
                gone: false,
            });
        };
        fail(&mut window);
        fail(&mut window);
        let line = format!("Could not refresh {}: Access is denied.", folder.text());
        assert_eq!(window.log_lines("Could not refresh"), vec![line.clone()]);
        assert_eq!(local_listing(&window.core), before);
        assert_eq!(window.core.snapshot.local.failed_lists, 0);
        assert!(window.core.snapshot.error.is_none(), "no banner");
        // A listing of it works: the next failure logs again.
        window.open(&folder).await;
        fail(&mut window);
        assert_eq!(
            window.log_lines("Could not refresh"),
            vec![line.clone(), line]
        );
    });
}

#[test]
fn a_gone_folder_gives_way_to_the_nearest_folder_above_with_back_and_a_log_line() {
    run(async {
        let temp = TempRoot::new(&[r"a\b\c"]);
        let mut window = Window::new();
        window.open(&temp.folder(r"a\b\c")).await;
        std::fs::remove_dir_all(temp.0.join(r"a\b")).unwrap();
        window.core.ask_quiet(Side::Local, Duration::ZERO);
        window
            .until("the folder above", |core| {
                local_listing(core).is_some_and(|(_, kind)| kind == ListKind::Back)
            })
            .await;
        window.settle().await;
        assert_eq!(window.shown(), Some(temp.folder("a")));
        let line = format!(
            "{} is no longer there; showing {}.",
            temp.folder(r"a\b\c").text(),
            temp.folder("a").text()
        );
        assert_eq!(window.log_lines(&line), vec![line.clone()]);
        assert!(window.log_lines("Could not refresh").is_empty());
    });
}

#[test]
fn the_watch_moves_with_the_shown_folder_and_not_on_a_failed_open() {
    run(async {
        let temp = TempRoot::new(&["a", "b"]);
        let mut window = Window::new();
        window.open(&temp.folder("a")).await;
        window
            .until("the watch", |core| {
                watched(core).is_some_and(|(_, _, started)| started)
            })
            .await;
        let (folder, serial, _) = watched(&window.core).unwrap();
        assert_eq!(folder, temp.folder("a").text());
        window
            .core
            .list_local(temp.folder("missing"), ListKind::Open, None, Cover::Shown);
        window
            .until("the failed open", |core| !running(core, Side::Local))
            .await;
        assert_eq!(watched(&window.core).map(|watch| watch.1), Some(serial));
        // The same folder again keeps the watch.
        window.open(&temp.folder("a")).await;
        assert_eq!(watched(&window.core).map(|watch| watch.1), Some(serial));
        window.open(&temp.folder("b")).await;
        let (folder, moved, _) = watched(&window.core).unwrap();
        assert_eq!(folder, temp.folder("b").text());
        assert!(moved > serial);
    });
}

#[test]
fn a_change_on_disk_lists_the_local_pane_quietly() {
    run(async {
        let temp = TempRoot::new(&["a"]);
        let mut window = Window::new();
        window.open(&temp.folder("a")).await;
        window
            .until("the watch", |core| {
                watched(core).is_some_and(|(_, _, started)| started)
            })
            .await;
        // The watch arms on its own thread: change the folder until it reports.
        let mut listed = false;
        for attempt in 0..10 {
            std::fs::write(temp.0.join(format!(r"a\file-{attempt}.txt")), "x").unwrap();
            let end = Instant::now() + Duration::from_millis(1000);
            while Instant::now() < end && !listed {
                if let Ok(Some(done)) =
                    tokio::time::timeout(Duration::from_millis(100), window.done.recv()).await
                {
                    window.core.finished(done);
                }
                window.core.start_due_listings(Instant::now());
                assert!(!window.core.snapshot.local.loading);
                listed =
                    local_listing(&window.core).is_some_and(|(_, kind)| kind == ListKind::Changed);
            }
            if listed {
                break;
            }
        }
        assert!(listed, "the change was listed");
    });
}

#[test]
fn a_watch_that_stops_logs_once_per_drive_and_old_reports_are_dropped() {
    run(async {
        let temp = TempRoot::new(&["a", "b"]);
        let mut window = Window::new();
        window.open(&temp.folder("a")).await;
        let serial = watched(&window.core).unwrap().1;
        window.core.finished(Done::Watch {
            serial,
            report: WatchReport::NotFollowed("Access is denied.".to_owned()),
        });
        let line = format!(
            "Changes in {} are not followed: Access is denied. Press F5 to refresh.",
            temp.folder("a").text()
        );
        assert_eq!(window.log_lines("Changes in"), vec![line.clone()]);
        assert_eq!(watched(&window.core).map(|watch| watch.2), Some(false));
        window.open(&temp.folder("b")).await;
        let moved = watched(&window.core).unwrap().1;
        window.core.finished(Done::Watch {
            serial: moved,
            report: WatchReport::NotFollowed("Access is denied.".to_owned()),
        });
        assert_eq!(window.log_lines("Changes in"), vec![line], "once per drive");
        // A report of the watch before is dropped.
        let latest = window.core.latest_local;
        window.core.finished(Done::Watch {
            serial,
            report: WatchReport::Changed,
        });
        assert_eq!(window.core.latest_local, latest);
    });
}

#[test]
fn a_removable_drive_is_not_watched_and_logs_once() {
    run(async {
        let temp = TempRoot::new(&["a"]);
        let mut window = Window::new();
        window.open(&temp.folder("a")).await;
        let serial = watched(&window.core).unwrap().1;
        for _ in 0..2 {
            window
                .core
                .watch_checked(serial, "E:", Err(Unfollowed::Removable));
        }
        assert_eq!(
            window.log_lines("Changes on"),
            vec![
                "Changes on E: are not followed, so Windows can remove the drive safely. \
                 Press F5 to refresh."
                    .to_owned()
            ]
        );
        assert_eq!(
            window.core.snapshot.log.last().map(|line| line.level),
            Some(LogLevel::Info)
        );
    });
}

#[test]
fn the_listing_after_a_new_folder_does_not_mark_the_pane_as_loading() {
    run(async {
        let temp = TempRoot::new(&["a"]);
        let folder = temp.folder("a");
        let mut window = Window::new();
        window.open(&folder).await;
        window.core.file_command(SftpCommand::NewFolder {
            side: Side::Local,
            folder: folder.clone(),
            name: "made".to_owned(),
        });
        assert!(!window.core.snapshot.local.loading);
        window
            .until("the listing after", |core| !running(core, Side::Local))
            .await;
        let listing = window.core.snapshot.local.listing.clone().unwrap();
        assert_eq!(listing.kind, ListKind::Refresh);
        assert_eq!(listing.select.as_deref(), Some("made"));
        assert!(listing.entries.iter().any(|entry| entry.name == "made"));
    });
}
