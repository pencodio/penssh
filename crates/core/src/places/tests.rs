//! Unit tests of this module.

use super::{
    BookmarkList, LastFolders, MAX_BOOKMARKS, MAX_PATH_CHARS, Places, PlacesData, PlacesError,
    from_text, host_key, to_text,
};
use crate::ssh::plan::HostRef;
use std::path::PathBuf;

/// A fresh folder under the system temp folder, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        let path = std::env::temp_dir().join(format!(
            "penssh-places-test-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join("places.toml")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn host(name: &str) -> BookmarkList {
    BookmarkList::Host(name.to_owned())
}

const EXAMPLE: &str = r#"# Written by PenSSH: folders only.
[local]
bookmarks = ['D:\Photos\2026']

[hosts."profile/3f2a9c1e"]
last_remote = "/var/www/shop"
last_local = 'D:\Photos\2026'
bookmarks = ["/var/www/shop", "/var/log/nginx"]
"#;

#[test]
fn the_example_of_the_spec_reads_and_writes_back() {
    let data = from_text(EXAMPLE).unwrap();
    assert_eq!(data.local.bookmarks, vec![r"D:\Photos\2026".to_owned()]);
    let entry = data.hosts.get("profile/3f2a9c1e").unwrap();
    assert_eq!(entry.last_remote.as_deref(), Some("/var/www/shop"));
    assert_eq!(entry.last_local.as_deref(), Some(r"D:\Photos\2026"));
    assert_eq!(entry.bookmarks, vec!["/var/www/shop", "/var/log/nginx"]);
    let text = to_text(&data).unwrap();
    assert!(text.starts_with("# Written by PenSSH: folders only.\n"));
    assert!(text.contains("[hosts.\"profile/3f2a9c1e\"]"));
    assert_eq!(from_text(&text).unwrap(), data);
    // Missing parts are empty, unknown keys are ignored.
    assert_eq!(
        from_text("[hosts.\"config/x\"]\nother = 1\n")
            .unwrap()
            .hosts
            .get("config/x"),
        Some(&super::HostPlaces::default())
    );
    assert!(from_text("[local]\nbookmarks = 3\n").is_err());
}

#[test]
fn host_keys_name_profiles_and_config_hosts() {
    assert_eq!(
        host_key(&HostRef::Profile("3f2a9c1e".to_owned())),
        "profile/3f2a9c1e"
    );
    assert_eq!(
        host_key(&HostRef::ConfigHost("web".to_owned())),
        "config/web"
    );
}

#[test]
fn a_missing_file_is_empty_and_changes_create_it() {
    let folder = Folder::new();
    let places = Places::open(Some(folder.file()));
    assert_eq!(places.read_problem(), None);
    assert_eq!(places.last_folders("profile/a"), LastFolders::default());
    assert_eq!(places.add_bookmark(&host("profile/a"), "/srv"), Ok(true));
    assert_eq!(
        places.add_bookmark(&BookmarkList::Local, r"D:\Photos"),
        Ok(true)
    );
    places
        .save_last_folders("profile/a", Some("/var/www"), Some(r"C:\Users\me"))
        .unwrap();
    let text = std::fs::read_to_string(folder.file()).unwrap();
    let data = from_text(&text).unwrap();
    assert_eq!(data.local.bookmarks, vec![r"D:\Photos".to_owned()]);
    let entry = data.hosts.get("profile/a").unwrap();
    assert_eq!(entry.bookmarks, vec!["/srv".to_owned()]);
    assert_eq!(entry.last_remote.as_deref(), Some("/var/www"));
    assert_eq!(entry.last_local.as_deref(), Some(r"C:\Users\me"));
    // A store opened later finds all of it.
    let again = Places::open(Some(folder.file()));
    assert_eq!(
        again.last_folders("profile/a"),
        LastFolders {
            remote: Some("/var/www".to_owned()),
            local: Some(r"C:\Users\me".to_owned()),
        }
    );
    assert_eq!(again.bookmarks(&host("profile/a")), vec!["/srv"]);
}

#[test]
fn bookmarks_keep_their_order_and_are_removed() {
    let places = Places::in_memory(PlacesData::default());
    let list = host("config/web");
    for path in ["/b", "/a", "/c"] {
        assert_eq!(places.add_bookmark(&list, path), Ok(true));
    }
    // The same folder twice is one bookmark.
    assert_eq!(places.add_bookmark(&list, "/a"), Ok(false));
    assert_eq!(places.bookmarks(&list), vec!["/b", "/a", "/c"]);
    assert_eq!(places.remove_bookmark(&list, "/a"), Ok(true));
    assert_eq!(places.remove_bookmark(&list, "/a"), Ok(false));
    assert_eq!(places.bookmarks(&list), vec!["/b", "/c"]);
    // Remote paths keep their case; local paths ignore it.
    assert_eq!(places.add_bookmark(&list, "/B"), Ok(true));
    assert_eq!(
        places.add_bookmark(&BookmarkList::Local, r"D:\Photos"),
        Ok(true)
    );
    assert_eq!(
        places.add_bookmark(&BookmarkList::Local, r"d:\photos"),
        Ok(false)
    );
    assert_eq!(
        places.remove_bookmark(&BookmarkList::Local, r"D:\PHOTOS"),
        Ok(true)
    );
    assert!(places.bookmarks(&BookmarkList::Local).is_empty());
    // Another host has its own list.
    assert!(places.bookmarks(&host("config/other")).is_empty());
}

#[test]
fn a_list_keeps_fifty_bookmarks_and_no_long_paths() {
    let places = Places::in_memory(PlacesData::default());
    let list = host("profile/a");
    for index in 0..MAX_BOOKMARKS {
        assert_eq!(places.add_bookmark(&list, &format!("/f{index}")), Ok(true));
    }
    assert_eq!(
        places.add_bookmark(&list, "/one-more"),
        Err(PlacesError::Full)
    );
    assert_eq!(places.bookmarks(&list).len(), MAX_BOOKMARKS);
    assert_eq!(
        PlacesError::Full.reason(),
        "50 bookmarks at most. Remove one first."
    );
    // After removing one there is room again.
    assert_eq!(places.remove_bookmark(&list, "/f0"), Ok(true));
    assert_eq!(places.add_bookmark(&list, "/one-more"), Ok(true));

    let long = format!("/{}", "a".repeat(MAX_PATH_CHARS));
    assert_eq!(
        places.add_bookmark(&BookmarkList::Local, &long),
        Err(PlacesError::TooLong)
    );
    // A long last folder is not saved; the other one is.
    places
        .save_last_folders("profile/a", Some(&long), Some(r"C:\x"))
        .unwrap();
    assert_eq!(
        places.last_folders("profile/a"),
        LastFolders {
            remote: None,
            local: Some(r"C:\x".to_owned()),
        }
    );
}

#[test]
fn a_remote_pane_that_never_listed_keeps_the_saved_folder() {
    let places = Places::in_memory(PlacesData::default());
    places
        .save_last_folders("profile/a", Some("/var/www"), Some(r"C:\a"))
        .unwrap();
    places
        .save_last_folders("profile/a", None, Some(r"C:\b"))
        .unwrap();
    assert_eq!(
        places.last_folders("profile/a"),
        LastFolders {
            remote: Some("/var/www".to_owned()),
            local: Some(r"C:\b".to_owned()),
        }
    );
}

#[test]
fn two_writers_change_only_their_own_entries() {
    let folder = Folder::new();
    std::fs::write(folder.file(), EXAMPLE).unwrap();
    // Two PenSSH processes read the same file at start.
    let first = Places::open(Some(folder.file()));
    let second = Places::open(Some(folder.file()));
    assert_eq!(first.read_problem(), None);
    assert_eq!(second.read_problem(), None);
    first
        .add_bookmark(&host("profile/3f2a9c1e"), "/home/deploy")
        .unwrap();
    // The second one never saw that bookmark; its change of [local] keeps it.
    second
        .add_bookmark(&BookmarkList::Local, r"E:\Work")
        .unwrap();
    second
        .save_last_folders("config/web", Some("/srv"), None)
        .unwrap();
    let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
    assert_eq!(
        data.local.bookmarks,
        vec![r"D:\Photos\2026".to_owned(), r"E:\Work".to_owned()]
    );
    assert_eq!(
        data.hosts.get("profile/3f2a9c1e").unwrap().bookmarks,
        vec!["/var/www/shop", "/var/log/nginx", "/home/deploy"]
    );
    assert_eq!(
        data.hosts.get("config/web").unwrap().last_remote.as_deref(),
        Some("/srv")
    );
    // A change of the same host by the second process starts from the file, so the
    // first one's bookmark stays too.
    second
        .remove_bookmark(&host("profile/3f2a9c1e"), "/var/log/nginx")
        .unwrap();
    assert_eq!(
        second.bookmarks(&host("profile/3f2a9c1e")),
        vec!["/var/www/shop", "/home/deploy"]
    );
}

#[test]
fn windows_of_one_process_writing_at_once_lose_nothing() {
    let folder = Folder::new();
    let places = Places::open(Some(folder.file()));
    let threads: Vec<_> = (0..8)
        .map(|index| {
            let places = places.clone();
            std::thread::spawn(move || {
                let list = if index % 2 == 0 {
                    BookmarkList::Local
                } else {
                    BookmarkList::Host(format!("profile/{index}"))
                };
                places.add_bookmark(&list, &format!(r"C:\f{index}"))
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), Ok(true));
    }
    let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
    assert_eq!(data.local.bookmarks.len(), 4);
    assert_eq!(data.hosts.len(), 4);
}

#[test]
fn a_broken_file_is_never_written_over() {
    let folder = Folder::new();
    let broken = "[local]\nbookmarks = [\"D:\\\\a\"\n";
    std::fs::write(folder.file(), broken).unwrap();
    let places = Places::open(Some(folder.file()));
    let problem = places.read_problem().expect("the file is broken");
    assert!(problem.contains("places.toml"), "{problem}");
    // The window works without it.
    assert!(places.bookmarks(&BookmarkList::Local).is_empty());
    assert_eq!(places.last_folders("profile/a"), LastFolders::default());
    let added = places.add_bookmark(&BookmarkList::Local, r"D:\b");
    assert!(matches!(added, Err(PlacesError::NotRead(_))), "{added:?}");
    assert!(
        added
            .unwrap_err()
            .reason()
            .starts_with("Bookmarks and last folders could not be read: ")
    );
    assert!(
        places
            .save_last_folders("profile/a", Some("/x"), None)
            .is_err()
    );
    assert!(places.forget_host("profile/a").is_err());
    assert_eq!(std::fs::read_to_string(folder.file()).unwrap(), broken);
}

#[test]
fn a_file_broken_since_the_start_is_not_written_over_either() {
    let folder = Folder::new();
    let places = Places::open(Some(folder.file()));
    assert_eq!(places.read_problem(), None);
    std::fs::write(folder.file(), "not toml [").unwrap();
    let added = places.add_bookmark(&BookmarkList::Local, r"D:\b");
    assert!(matches!(added, Err(PlacesError::NotRead(_))), "{added:?}");
    assert!(places.bookmarks(&BookmarkList::Local).is_empty());
    assert_eq!(
        std::fs::read_to_string(folder.file()).unwrap(),
        "not toml ["
    );
}

#[test]
fn a_deleted_profile_loses_its_entry() {
    let folder = Folder::new();
    std::fs::write(folder.file(), EXAMPLE).unwrap();
    let places = Places::open(Some(folder.file()));
    places.forget_host("profile/3f2a9c1e").unwrap();
    assert!(places.bookmarks(&host("profile/3f2a9c1e")).is_empty());
    let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
    assert!(data.hosts.is_empty());
    // The local bookmarks stay.
    assert_eq!(data.local.bookmarks, vec![r"D:\Photos\2026".to_owned()]);
    // Removing the last bookmark of a host leaves no empty entry behind.
    places.add_bookmark(&host("config/x"), "/a").unwrap();
    places.remove_bookmark(&host("config/x"), "/a").unwrap();
    let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
    assert!(!data.hosts.contains_key("config/x"));
}

#[test]
fn last_folders_see_what_another_process_saved_since() {
    let folder = Folder::new();
    let first = Places::open(Some(folder.file()));
    let second = Places::open(Some(folder.file()));
    assert_eq!(first.last_folders("profile/a"), LastFolders::default());
    second
        .save_last_folders("profile/a", Some("/srv"), None)
        .unwrap();
    assert_eq!(
        first.last_folders("profile/a").remote.as_deref(),
        Some("/srv")
    );
}

#[test]
fn reading_last_folders_never_undoes_a_bookmark_being_saved() {
    let folder = Folder::new();
    let places = Places::open(Some(folder.file()));
    let list = host("profile/a");
    let reader = places.clone();
    let reading = std::thread::spawn(move || {
        for _ in 0..200 {
            let _ = reader.last_folders("profile/a");
        }
    });
    for index in 0..40 {
        assert_eq!(places.add_bookmark(&list, &format!("/f{index}")), Ok(true));
        // What a change saved is in memory right after it, whatever the reader does.
        assert_eq!(places.bookmarks(&list).len(), index + 1);
    }
    reading.join().unwrap();
    assert_eq!(places.bookmarks(&list).len(), 40);
}

#[test]
fn a_file_held_open_for_a_moment_at_start_is_read_after_all() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = Folder::new();
    std::fs::write(folder.file(), EXAMPLE).unwrap();
    // Another program has the file open without sharing, as during a rename.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(folder.file())
        .unwrap();
    let places = Places::open(Some(folder.file()));
    std::thread::sleep(std::time::Duration::from_millis(150));
    drop(held);
    assert_eq!(places.read_problem(), None);
    assert_eq!(
        places.bookmarks(&BookmarkList::Local),
        vec![r"D:\Photos\2026".to_owned()]
    );
    // It can be written, too.
    assert_eq!(places.add_bookmark(&BookmarkList::Local, r"E:\x"), Ok(true));
}

#[test]
fn a_window_of_a_deleted_profile_does_not_bring_its_entry_back() {
    let folder = Folder::new();
    std::fs::write(folder.file(), EXAMPLE).unwrap();
    let places = Places::open(Some(folder.file()));
    places.forget_host("profile/3f2a9c1e").unwrap();
    // The window still open closes, or a bookmark is added in it.
    places
        .save_last_folders("profile/3f2a9c1e", Some("/srv"), Some(r"C:\x"))
        .unwrap();
    assert_eq!(
        places.add_bookmark(&host("profile/3f2a9c1e"), "/srv"),
        Ok(false)
    );
    let data = from_text(&std::fs::read_to_string(folder.file()).unwrap()).unwrap();
    assert!(data.hosts.is_empty(), "{:?}", data.hosts);
    assert_eq!(
        places.last_folders("profile/3f2a9c1e"),
        LastFolders::default()
    );
    // The same from the UI, which forgets on a thread of its own: at once.
    let memory = Places::in_memory(PlacesData::default());
    memory
        .save_last_folders("profile/b", Some("/a"), None)
        .unwrap();
    memory.forget_host_in_background("profile/b".to_owned());
    memory
        .save_last_folders("profile/b", Some("/b"), None)
        .unwrap();
    assert_eq!(memory.last_folders("profile/b"), LastFolders::default());
    // Other hosts still save.
    places
        .save_last_folders("config/web", Some("/srv"), None)
        .unwrap();
    assert_eq!(
        places.last_folders("config/web").remote.as_deref(),
        Some("/srv")
    );
}
