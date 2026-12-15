//! Tests of the quiet listings after queue rows ended (docs/spec.md, Milestone 15, "Rows that
//! end"): the remote pane against the SFTP server in memory, the local pane on a temporary
//! folder of the system drive.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::super::Done;
use super::super::super::listing::Cover;
use super::{TempRoot, Window, run, running, watched};
use crate::folder_watch::WatchReport;
use crate::sftp::fake_server::FakeServer;
use crate::sftp::remote::Lister;
use crate::sftp::transfers::PaneRefresh;
use crate::sftp::{Folder, ListKind, SftpCommand, Side};
use crate::ssh::connect::Live;

/// The remote folder the tests show.
fn srv() -> Folder {
    Folder::from_remote_path("/srv")
}

/// The refresh a queue row asks when it ended.
///
/// @param side the pane of its destination.
/// @param destination the folder its files went to.
fn row_end(side: Side, destination: Folder) -> PaneRefresh {
    PaneRefresh {
        side,
        folders: vec![destination],
        select: None,
        quiet: true,
        gone: Vec::new(),
    }
}

/// Connects the window to the server in memory and shows `/srv` in the remote pane.
async fn connect(window: &mut Window, fake: &FakeServer) {
    *fake.names.lock().unwrap() = vec!["a.txt".to_owned()];
    let sftp = fake.session().await;
    window.core.live = Some(Live {
        handles: Vec::new(),
        sftp: Arc::clone(&sftp),
        listing: None,
        home: Some("/".to_owned()),
    });
    window.core.lister = Some(Lister::new(None, None, sftp));
    window.core.link.connected();
    window
        .core
        .list_remote(srv(), ListKind::Open, None, Cover::Shown);
    window
        .until("the remote listing", |core| {
            core.snapshot.remote.listing.is_some() && !running(core, Side::Remote)
        })
        .await;
}

/// Runs the task for a while as its loop does: finished work, and due listings at every turn.
/// Neither pane is marked as loading meanwhile.
///
/// @param started gets when each new quiet listing of the remote pane started.
async fn pump(window: &mut Window, until: Instant, started: &mut Vec<Instant>) {
    while Instant::now() < until {
        if let Ok(Some(done)) =
            tokio::time::timeout(Duration::from_millis(5), window.done.recv()).await
        {
            window.core.finished(done);
        }
        window.core.start_due_listings(Instant::now());
        if let Some(last) = window.core.watching.remote.pace.last_started
            && started.last() != Some(&last)
        {
            started.push(last);
        }
        assert!(!window.core.snapshot.remote.loading, "no cover");
        assert!(!window.core.snapshot.local.loading, "no cover");
    }
}

/// The kind and names of the remote pane's listing.
fn remote_listing(window: &Window) -> Option<(ListKind, Vec<String>)> {
    window.core.snapshot.remote.listing.as_ref().map(|listing| {
        (
            listing.kind,
            listing
                .entries
                .iter()
                .map(|entry| entry.name.clone())
                .collect(),
        )
    })
}

#[test]
fn upload_rows_that_end_together_give_one_remote_listing_and_the_next_waits_500_ms() {
    run(async {
        let fake = FakeServer::default();
        let mut window = Window::new();
        connect(&mut window, &fake).await;
        fake.names.lock().unwrap().push("b.txt".to_owned());
        let listed = fake.listed_paths().len();
        let start = Instant::now();
        // Three rows end within 100 ms, into /srv and into a folder that holds it.
        window.core.refresh_pane(&row_end(Side::Remote, srv()));
        let mut started = Vec::new();
        pump(&mut window, start + Duration::from_millis(50), &mut started).await;
        window
            .core
            .refresh_pane(&row_end(Side::Remote, Folder::from_remote_path("/")));
        pump(
            &mut window,
            start + Duration::from_millis(100),
            &mut started,
        )
        .await;
        window.core.refresh_pane(&row_end(Side::Remote, srv()));
        pump(
            &mut window,
            start + Duration::from_millis(400),
            &mut started,
        )
        .await;
        assert_eq!(started.len(), 1, "one listing for the three rows");
        assert!(started[0] >= start + Duration::from_millis(200));
        assert_eq!(
            remote_listing(&window),
            Some((
                ListKind::Changed,
                vec!["a.txt".to_owned(), "b.txt".to_owned()]
            ))
        );
        // A fourth row ends 300 ms later.
        window.core.refresh_pane(&row_end(Side::Remote, srv()));
        pump(
            &mut window,
            start + Duration::from_millis(1200),
            &mut started,
        )
        .await;
        assert_eq!(started.len(), 2);
        assert!(started[1] >= started[0] + Duration::from_millis(500));
        assert_eq!(fake.listed_paths().len(), listed + 2);
        // A row that went elsewhere lists nothing.
        window
            .core
            .refresh_pane(&row_end(Side::Remote, Folder::from_remote_path("/home")));
        assert!(window.core.watching.remote.pace.due.is_none());
    });
}

#[test]
fn a_remote_quiet_listing_waits_behind_a_running_rename() {
    run(async {
        let fake = FakeServer::default();
        let mut window = Window::new();
        connect(&mut window, &fake).await;
        *fake.names.lock().unwrap() = vec!["b.txt".to_owned()];
        window.core.file_command(SftpCommand::Rename {
            side: Side::Remote,
            folder: srv(),
            from: "a.txt".to_owned(),
            to: "b.txt".to_owned(),
        });
        let rename = window.core.latest_remote;
        window.core.refresh_pane(&row_end(Side::Remote, srv()));
        let mut started = Vec::new();
        pump(
            &mut window,
            Instant::now() + Duration::from_millis(500),
            &mut started,
        )
        .await;
        assert!(started.is_empty(), "the rename runs");
        assert_eq!(window.core.latest_remote, rename, "no listing was asked");
        assert!(window.core.watching.remote.pace.due.is_some());
        let listed = fake.listed_paths().len();
        fake.rename_goes.notify_one();
        window
            .until("the quiet listing", |core| {
                core.snapshot
                    .remote
                    .listing
                    .as_ref()
                    .is_some_and(|listing| listing.kind == ListKind::Changed)
            })
            .await;
        assert!(window.core.latest_remote > rename);
        assert_eq!(
            fake.listed_paths().get(listed..),
            Some(["/srv".to_owned(), "/srv".to_owned()].as_slice()),
            "the rename's listing, then the quiet one"
        );
        assert_eq!(
            remote_listing(&window),
            Some((ListKind::Changed, vec!["b.txt".to_owned()]))
        );
    });
}

#[test]
fn a_download_row_lists_the_local_pane_only_without_a_watch() {
    run(async {
        let temp = TempRoot::new(&["a"]);
        let folder = temp.folder("a");
        let mut window = Window::new();
        window.open(&folder).await;
        window
            .until("the watch", |core| {
                watched(core).is_some_and(|(_, _, started)| started)
            })
            .await;
        let download = row_end(Side::Local, folder.clone());
        window.core.refresh_pane(&download);
        assert!(
            window.core.watching.local.pace.due.is_none(),
            "the watch sees the files arrive"
        );
        let serial = watched(&window.core).unwrap().1;
        window.core.finished(Done::Watch {
            serial,
            report: WatchReport::NotFollowed("Access is denied.".to_owned()),
        });
        std::fs::write(temp.0.join(r"a\IMG_1.jpg"), "photo").unwrap();
        window.core.refresh_pane(&download);
        assert!(window.core.watching.local.pace.due.is_some());
        let asked = Instant::now();
        pump(
            &mut window,
            asked + Duration::from_millis(150),
            &mut Vec::new(),
        )
        .await;
        assert!(
            window.core.watching.local.pace.last_started.is_none(),
            "it waits 200 ms"
        );
        pump(
            &mut window,
            asked + Duration::from_millis(1000),
            &mut Vec::new(),
        )
        .await;
        assert!(window.core.watching.local.pace.last_started.is_some());
        let listing = window.core.snapshot.local.listing.clone().unwrap();
        assert_eq!(listing.kind, ListKind::Changed);
        assert!(
            listing
                .entries
                .iter()
                .any(|entry| entry.name == "IMG_1.jpg")
        );
        assert!(!window.core.snapshot.local.loading);
    });
}
