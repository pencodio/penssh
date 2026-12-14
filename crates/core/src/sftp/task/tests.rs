//! Unit tests of this module.

use super::{
    Folder, HeldList, ListGate, ListKind, ListResult, StartTry, first_that_lists,
    remote_start_tries, start_folder,
};

/// Runs the start tries against a fake disk where only some folders open.
fn run_tries(tries: Vec<StartTry>, opening: &[&str]) -> super::StartOutcome {
    let opening: Vec<String> = opening.iter().map(|path| (*path).to_owned()).collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(first_that_lists(
        tries,
        |folder: Folder| {
            let opens = opening.contains(&folder.text());
            async move {
                let result: ListResult = if opens {
                    Ok((folder, Vec::new()))
                } else {
                    Err(crate::errors::NOT_FOUND.to_owned())
                };
                result
            }
        },
        |_: &Folder| {},
    ))
}

#[test]
fn the_last_remote_folder_shows_while_connecting() {
    let shown = super::remote_folder_while_connecting(Some("/srv/www/2026"), "/var/www");
    assert_eq!(
        shown.map(|folder| folder.text()).as_deref(),
        Some("/srv/www/2026")
    );
}

#[test]
fn a_full_profile_folder_shows_while_connecting_without_a_last_folder() {
    let shown = super::remote_folder_while_connecting(None, " /var/www ");
    assert_eq!(
        shown.map(|folder| folder.text()).as_deref(),
        Some("/var/www")
    );
}

#[test]
fn nothing_shows_while_connecting_when_the_start_is_under_home() {
    assert!(super::remote_folder_while_connecting(None, "~/sites").is_none());
    assert!(super::remote_folder_while_connecting(None, "").is_none());
    assert!(super::remote_folder_while_connecting(Some("relative"), "").is_none());
}

/// Runs the start tries of a pane (start request 1) with the task's rules for the folder
/// shown in the address bar.
///
/// @param tries the folders.
/// @param opening the folders that open.
/// @param newer the index of the try just before which the user asks for another folder
///   (request 2), if any.
/// @return for each try, the folder the pane showed while it was listed; and the pane after
///   the start outcome arrived.
fn run_shown(
    tries: Vec<StartTry>,
    opening: &[&str],
    newer: Option<usize>,
) -> (Vec<Option<String>>, super::PaneSnapshot) {
    use std::cell::{Cell, RefCell};
    let opening: Vec<String> = opening.iter().map(|path| (*path).to_owned()).collect();
    let pane = RefCell::new(super::PaneSnapshot::default());
    let latest = Cell::new(1_u64);
    let index = Cell::new(0_usize);
    let shown = RefCell::new(Vec::new());
    super::start_request(&mut pane.borrow_mut());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(first_that_lists(
        tries,
        |folder: Folder| {
            shown
                .borrow_mut()
                .push(pane.borrow().opening.as_ref().map(Folder::text));
            let opens = opening.contains(&folder.text());
            async move {
                let result: ListResult = if opens {
                    Ok((folder, Vec::new()))
                } else {
                    Err(crate::errors::NOT_FOUND.to_owned())
                };
                result
            }
        },
        |folder: &Folder| {
            if newer == Some(index.get()) {
                // The user clicks a crumb or types a path: a newer request.
                latest.set(2);
                super::start_request(&mut pane.borrow_mut());
            }
            index.set(index.get() + 1);
            super::show_opening(&mut pane.borrow_mut(), 1, latest.get(), folder.clone());
        },
    ));
    // The start outcome arrives; it counts only while it is the newest request.
    if latest.get() == 1 {
        super::finish_request(&mut pane.borrow_mut());
    }
    (shown.into_inner(), pane.into_inner())
}

#[test]
fn the_pane_shows_each_start_folder_while_it_is_tried() {
    let home = Folder::from_remote_path("/home/deploy");
    let profile = Folder::from_remote_path("/var/www");
    let tries = remote_start_tries(None, Some("/srv/shop"), profile, home);
    // The last folder opens: only it was shown.
    let (shown, _) = run_shown(tries.clone(), &["/srv/shop"], None);
    assert_eq!(shown, vec![Some("/srv/shop".to_owned())]);
    // Two fail: the bar moves on to each next folder.
    let (shown, pane) = run_shown(tries, &["/home/deploy"], None);
    assert_eq!(
        shown,
        vec![
            Some("/srv/shop".to_owned()),
            Some("/var/www".to_owned()),
            Some("/home/deploy".to_owned()),
        ]
    );
    // The listing arrived: the bar shows the listing's folder, not a try.
    assert_eq!(pane.opening, None);
    assert!(!pane.loading);
    // The local pane: the last local folder, then the Windows user folder.
    let local_tries = vec![
        StartTry::last(Folder::local("D:", vec!["Photos".to_owned()])),
        StartTry::open(Folder::local(
            "C:",
            vec!["Users".to_owned(), "an".to_owned()],
        )),
    ];
    let (shown, _) = run_shown(local_tries, &[r"C:\Users\an"], None);
    assert_eq!(
        shown,
        vec![
            Some(r"D:\Photos".to_owned()),
            Some(r"C:\Users\an".to_owned())
        ]
    );
}

#[test]
fn a_newer_request_hides_the_start_folder_being_tried() {
    let home = Folder::from_remote_path("/home/deploy");
    let profile = Folder::from_remote_path("/var/www");
    let tries = remote_start_tries(None, Some("/srv/shop"), profile, home);
    // The user asks for a folder after the last folder failed: the later tries of the
    // start listing no longer show.
    let (shown, pane) = run_shown(tries, &["/home/deploy"], Some(1));
    assert_eq!(shown, vec![Some("/srv/shop".to_owned()), None, None]);
    assert_eq!(pane.opening, None);
    assert!(pane.loading);
}

#[test]
fn the_last_folder_wins_over_the_profile_folder() {
    let home = Folder::from_remote_path("/home/deploy");
    let profile = Folder::from_remote_path("/var/www");
    let tries = remote_start_tries(None, Some("/srv/shop"), profile, home);
    let paths: Vec<(String, bool)> = tries
        .iter()
        .map(|start| (start.folder.text(), start.last))
        .collect();
    assert_eq!(
        paths,
        vec![
            ("/srv/shop".to_owned(), true),
            ("/var/www".to_owned(), false),
            ("/home/deploy".to_owned(), false),
        ]
    );
    // It opens: no banner, no Log line.
    let outcome = run_tries(tries.clone(), &["/srv/shop", "/var/www", "/home/deploy"]);
    assert_eq!(outcome.listing.unwrap().0.text(), "/srv/shop");
    assert!(outcome.banner.is_none());
    assert!(outcome.logs.is_empty());
    // It fails: a Log line, no banner, and the profile folder opens.
    let outcome = run_tries(tries.clone(), &["/var/www", "/home/deploy"]);
    assert_eq!(outcome.listing.unwrap().0.text(), "/var/www");
    assert!(outcome.banner.is_none());
    assert_eq!(
        outcome.logs,
        vec!["Could not open the last folder /srv/shop: No such file or folder.".to_owned()]
    );
    // The profile folder fails too: the login folder opens with the M6 banner.
    let outcome = run_tries(tries, &["/home/deploy"]);
    assert_eq!(outcome.listing.unwrap().0.text(), "/home/deploy");
    assert_eq!(
        outcome.banner.map(|banner| banner.title),
        Some("Could not open /var/www.".to_owned())
    );
    assert_eq!(outcome.logs.len(), 1);
}

#[test]
fn without_a_last_folder_the_profile_then_the_login_folder_open() {
    let home = Folder::from_remote_path("/home/deploy");
    let profile = Folder::from_remote_path("/var/www");
    let tries = remote_start_tries(None, None, profile.clone(), home.clone());
    assert_eq!(
        tries,
        vec![
            StartTry::open(profile.clone()),
            StartTry::open(home.clone())
        ]
    );
    // A saved path that is not absolute is not used.
    assert_eq!(
        remote_start_tries(None, Some("relative"), profile.clone(), home.clone()).len(),
        2
    );
    // After a reconnect the folder of before comes first, never the last folder.
    let previous = Folder::from_remote_path("/tmp");
    let tries = remote_start_tries(Some(previous.clone()), Some("/srv"), profile, home);
    assert_eq!(
        tries.first().map(|start| start.folder.clone()),
        Some(previous)
    );
    assert_eq!(
        tries.first().map(|start| start.kind),
        Some(ListKind::Refresh)
    );
    assert!(tries.iter().all(|start| !start.last));
    // Nothing opens: the last failure is the error, with no extra banner.
    let outcome = run_tries(tries, &[]);
    assert!(outcome.listing.is_err());
    assert!(outcome.banner.is_none());
}

#[test]
fn saving_last_folders_gives_up_after_a_short_wait() {
    let folder = std::env::temp_dir().join(format!(
        "penssh-task-places-{}",
        crate::profiles::new_id(&[])
    ));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("places.toml");
    let places = crate::places::Places::open(Some(file));
    assert_eq!(places.read_problem(), None);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    // Saved in time: no Log line.
    let saved = runtime.block_on(super::save_last_folders_within(
        places.clone(),
        "profile/a".to_owned(),
        Some("/srv".to_owned()),
        None,
        std::time::Duration::from_secs(10),
    ));
    assert_eq!(saved, None);
    // Another PenSSH holds the lock: the window does not wait for it.
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join("places.toml.lock"))
        .unwrap();
    lock.lock().unwrap();
    let started = std::time::Instant::now();
    let stalled = runtime.block_on(super::save_last_folders_within(
        places,
        "profile/a".to_owned(),
        Some("/var".to_owned()),
        None,
        std::time::Duration::from_millis(200),
    ));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(
        stalled.as_deref(),
        Some("Could not save the last folders: the file did not answer in time.")
    );
    runtime.shutdown_background();
    drop(lock);
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_local_last_folder_that_fails_falls_back_to_the_user_folder() {
    let last = Folder::local("D:", vec!["Gone".to_owned()]);
    let home = Folder::local("C:", vec!["Users".to_owned(), "me".to_owned()]);
    let tries = vec![StartTry::last(last), StartTry::open(home)];
    let outcome = run_tries(tries, &[r"C:\Users\me"]);
    assert_eq!(outcome.listing.unwrap().0.text(), r"C:\Users\me");
    assert!(outcome.banner.is_none());
    assert_eq!(
        outcome.logs,
        vec![r"Could not open the last folder D:\Gone: No such file or folder.".to_owned()]
    );
}

fn held(path: &str, request: u64) -> HeldList {
    HeldList {
        folder: Folder::from_remote_path(path),
        kind: ListKind::Refresh,
        request,
        select: None,
    }
}

#[test]
fn a_listing_waits_for_new_folder_rename_and_delete() {
    let mut gate = ListGate::default();
    assert_eq!(gate.ask(held("/a", 1)), Some(held("/a", 1)));
    // New folder and Delete run: a refresh of /a waits for both.
    gate.begin_operation();
    gate.begin_operation();
    assert_eq!(gate.ask(held("/a", 4)), None);
    assert_eq!(gate.end_operation(), None);
    assert_eq!(gate.end_operation(), Some(held("/a", 4)));
    assert_eq!(gate.end_operation(), None);
    // With nothing running, it starts at once again.
    assert_eq!(gate.ask(held("/a", 5)), Some(held("/a", 5)));
}

#[test]
fn the_newest_held_listing_wins_with_its_own_request_number() {
    let mut gate = ListGate::default();
    gate.begin_operation();
    // A refresh of /a, then opening /b, while a Rename in /a runs.
    assert_eq!(gate.ask(held("/a", 6)), None);
    assert_eq!(gate.ask(held("/b", 7)), None);
    let started = gate.end_operation();
    assert_eq!(started, Some(held("/b", 7)));
    // The Rename's own listing of /a had request 5: older than /b's, so it is not shown.
    assert!(started.is_some_and(|listing| listing.request > 5));
}

#[test]
fn the_start_folder_follows_the_profile() {
    let home = Folder::from_remote_path("/home/deploy");
    assert_eq!(start_folder("", &home).text(), "/home/deploy");
    assert_eq!(start_folder("~", &home).text(), "/home/deploy");
    assert_eq!(start_folder("~/site", &home).text(), "/home/deploy/site");
    assert_eq!(
        start_folder("site/../www", &home).text(),
        "/home/deploy/www"
    );
    assert_eq!(start_folder("/var/www/", &home).text(), "/var/www");
}
