//! Unit tests of the SFTP delete on a tree in memory: everything goes, links as links, many
//! requests in flight within the limits, errors noted once, and a stop.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{LISTINGS, REMOVES, delete};
use crate::delete::DeleteDone;
use crate::jobs::progress::{JobError, JobProgress};
use crate::sftp::fake_fs::FakeFs;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

/// Owned paths.
///
/// @param list the paths.
/// @return the paths.
fn paths(list: &[&str]) -> Vec<String> {
    list.iter().map(|path| (*path).to_owned()).collect()
}

/// `/srv/big`: 40 folders (the first five nested in each other, the rest under `big`) with 50
/// files each, 2 000 files in all; next to it `/keep` with two files.
///
/// @return the tree.
fn big_tree() -> FakeFs {
    let mut tree = FakeFs::default()
        .folder("/srv", 1)
        .folder("/keep", 1)
        .file("/keep/a", 1)
        .file("/keep/b", 1);
    let mut folders = vec!["/srv/big".to_owned()];
    for index in 1..40 {
        let parent = if index < 5 {
            folders[index - 1].clone()
        } else {
            "/srv/big".to_owned()
        };
        folders.push(format!("{parent}/d{index:02}"));
    }
    for folder in &folders {
        tree = tree.folder(folder, 1);
        for file in 0..50 {
            tree = tree.file(&format!("{folder}/f{file:02}"), 1);
        }
    }
    tree
}

#[test]
fn a_big_tree_is_gone_with_many_requests_in_flight_within_the_limits() {
    let tree = big_tree();
    let progress = JobProgress::default();
    let done = runtime()
        .block_on(delete(&tree, &paths(&["/srv/big"]), &progress))
        .unwrap();
    assert_eq!(
        done,
        DeleteDone {
            deleted: Some(2040),
            failures: Vec::new(),
        }
    );
    assert_eq!(
        tree.paths(),
        paths(&["/keep", "/keep/a", "/keep/b", "/srv"])
    );
    assert_eq!(progress.counts().files_done, 2040);
    assert_eq!(progress.items_done(), 1);
    let removes = tree.most_in_flight_of("remove");
    let listings = tree.most_in_flight_of("read");
    assert!(removes > 1 && removes <= REMOVES, "{removes} removes");
    assert!(listings > 1 && listings <= LISTINGS, "{listings} listings");
    assert!(tree.most_in_flight() <= REMOVES + LISTINGS);
}

#[test]
fn links_are_removed_as_links_and_items_of_each_kind_go() {
    let tree = FakeFs::default()
        .folder("/keep", 1)
        .file("/keep/a", 1)
        .folder("/srv", 1)
        .folder("/srv/site", 1)
        .link("/srv/site/to-keep", "/keep")
        .file("/srv/site/index.html", 1)
        .file("/srv/a.txt", 1)
        .link("/srv/to-keep", "/keep")
        .link("/srv/broken", "/nowhere");
    let progress = JobProgress::default();
    let done = runtime()
        .block_on(delete(
            &tree,
            &paths(&["/srv/site", "/srv/a.txt", "/srv/to-keep", "/srv/broken"]),
            &progress,
        ))
        .unwrap();
    assert_eq!(done.failures, Vec::new());
    // site, its link and file, a.txt, two links.
    assert_eq!(done.deleted, Some(6));
    assert_eq!(tree.paths(), paths(&["/keep", "/keep/a", "/srv"]));
    assert_eq!(progress.items_done(), 4);
    // The link to a folder was never listed.
    assert!(
        tree.requests()
            .iter()
            .all(|request| !request.starts_with("read /keep")),
        "{:?}",
        tree.requests()
    );
}

#[test]
fn an_item_that_is_gone_counts_as_done() {
    let tree = FakeFs::default().folder("/srv", 1).file("/srv/a", 1);
    let progress = JobProgress::default();
    let done = runtime()
        .block_on(delete(&tree, &paths(&["/srv/gone", "/srv/a"]), &progress))
        .unwrap();
    assert_eq!(
        done,
        DeleteDone {
            deleted: Some(1),
            failures: Vec::new(),
        }
    );
    assert_eq!(progress.items_done(), 2);
}

#[test]
fn a_remove_that_fails_is_noted_once_and_the_rest_is_deleted() {
    let tree = big_tree().failing("/srv/big/d01/d02/f07");
    let progress = JobProgress::default();
    let done = runtime()
        .block_on(delete(&tree, &paths(&["/srv/big"]), &progress))
        .unwrap();
    // The folders above it then fail with "not empty", which is not noted again.
    assert_eq!(
        done.failures,
        vec![(
            "/srv/big".to_owned(),
            "big/d01/d02/f07: Permission denied.".to_owned()
        )]
    );
    assert_eq!(done.deleted, Some(2040 - 4));
    assert_eq!(
        tree.paths(),
        paths(&[
            "/keep",
            "/keep/a",
            "/keep/b",
            "/srv",
            "/srv/big",
            "/srv/big/d01",
            "/srv/big/d01/d02",
            "/srv/big/d01/d02/f07",
        ])
    );
}

#[test]
fn a_folder_that_cannot_be_listed_is_noted_and_the_rest_goes() {
    let tree = FakeFs::default()
        .folder("/srv", 1)
        .folder("/srv/a", 1)
        .folder("/srv/a/locked", 1)
        .file("/srv/a/locked/x", 1)
        .file("/srv/a/y", 1)
        .file("/srv/b", 1)
        .failing("/srv/a/locked");
    let done = runtime()
        .block_on(delete(
            &tree,
            &paths(&["/srv/a", "/srv/b"]),
            &JobProgress::default(),
        ))
        .unwrap();
    assert_eq!(
        done.failures,
        vec![(
            "/srv/a".to_owned(),
            "a/locked: Permission denied.".to_owned()
        )]
    );
    assert_eq!(
        tree.paths(),
        paths(&["/srv", "/srv/a", "/srv/a/locked", "/srv/a/locked/x"])
    );
}

#[test]
fn after_a_stop_no_new_request_goes_out() {
    let progress = Arc::new(JobProgress::default());
    let at_stop = Arc::new(AtomicUsize::new(0));
    let tree = {
        let progress = Arc::clone(&progress);
        let at_stop = Arc::clone(&at_stop);
        big_tree().on_request(move |started| {
            if started == 300 {
                progress.stop();
                at_stop.store(started, Ordering::Relaxed);
            }
        })
    };
    let result = runtime().block_on(delete(&tree, &paths(&["/srv/big"]), &progress));
    assert_eq!(result, Err(JobError::Stopped));
    assert_eq!(at_stop.load(Ordering::Relaxed), 300);
    assert_eq!(tree.requests().len(), 300, "requests after the stop");
    // What was deleted stays deleted; the rest is still there.
    assert!(tree.has("/srv/big"));
    assert!(progress.counts().files_done > 0);
}
