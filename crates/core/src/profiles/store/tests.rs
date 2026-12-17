//! Unit tests of this module.

use super::{KeySources, ProfileStore, StoreError, backup_path, make_backup};
use crate::profiles::{Login, Profile};
use std::path::PathBuf;

/// A fresh folder under the system temp folder, removed when dropped.
struct TempFolder(std::path::PathBuf);

impl TempFolder {
    fn new(name: &str) -> TempFolder {
        let path = std::env::temp_dir().join(format!(
            "penssh-test-{name}-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&path).unwrap();
        TempFolder(path)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn profile(id: &str, name: &str) -> Profile {
    Profile {
        id: id.to_owned(),
        name: name.to_owned(),
        host: format!("{name}.example.com"),
        port: 22,
        user: "deploy".to_owned(),
        login: Login::Key,
        key_file: "~/.ssh/id_ed25519".to_owned(),
        proxy_jump: String::new(),
        remote_folder: "/srv".to_owned(),
    }
}

#[test]
fn saves_reads_and_deletes() {
    let folder = TempFolder::new("store");
    let path = folder.0.join("sub").join("profiles.toml");
    let mut store = ProfileStore::open(path.clone(), KeySources::default());
    assert!(store.profiles().is_empty());
    assert!(store.load_error().is_none());

    store.save_profile(profile("a", "web-01")).unwrap();
    store.save_profile(profile("b", "web-02")).unwrap();
    let mut renamed = profile("a", "web-01b");
    renamed.port = 2222;
    store.save_profile(renamed).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# PenSSH profiles."));
    assert!(text.contains("[[profile]]"));
    assert!(!text.contains("terminal"));

    let again = ProfileStore::open(path.clone(), KeySources::default());
    let names: Vec<&str> = again.profiles().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["web-01b", "web-02"]);
    assert_eq!(again.profiles()[0].port, 2222);

    store.delete_profile("a").unwrap();
    assert_eq!(
        ProfileStore::open(path, KeySources::default())
            .profiles()
            .len(),
        1
    );
}

#[test]
fn missing_fields_take_defaults() {
    let folder = TempFolder::new("defaults");
    let path = folder.0.join("profiles.toml");
    std::fs::write(
        &path,
        "[[profile]]\nid = \"x\"\nname = \"pi\"\nhost = \"10.0.0.2\"\nextra = 1\n",
    )
    .unwrap();
    let store = ProfileStore::open(path.clone(), KeySources::default());
    let pi = &store.profiles()[0];
    assert_eq!(pi.port, 22);
    assert_eq!(pi.login, Login::Key);
    assert_eq!(pi.key_file, "");
    // A missing login is not a migration: nothing is written.
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("extra = 1")
    );
    assert!(!backup_path(&path).exists());
}

/// A user folder with `.ssh/config`, the old `keys.toml` and the profile file.
struct MigrationFiles {
    _folder: TempFolder,
    home: PathBuf,
    profiles: PathBuf,
    keys: PathBuf,
}

impl MigrationFiles {
    fn new(name: &str, config: &str, keys: &str, default_keys: &[&str]) -> MigrationFiles {
        let folder = TempFolder::new(name);
        let home = folder.0.join("home");
        let ssh = home.join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::write(ssh.join("config"), config).unwrap();
        for key in default_keys {
            std::fs::write(ssh.join(key), "a key").unwrap();
        }
        let app = folder.0.join("penssh");
        std::fs::create_dir_all(&app).unwrap();
        let keys_path = app.join("keys.toml");
        std::fs::write(&keys_path, keys).unwrap();
        MigrationFiles {
            profiles: app.join("profiles.toml"),
            keys: keys_path,
            home,
            _folder: folder,
        }
    }

    fn sources(&self) -> KeySources {
        KeySources {
            home: Some(self.home.clone()),
            ssh_config: Some(self.home.join(".ssh").join("config")),
            ssh_dir: Some(self.home.join(".ssh")),
            old_keys: Some(self.keys.clone()),
        }
    }

    fn open(&self, text: &str) -> ProfileStore {
        std::fs::write(&self.profiles, text).unwrap();
        ProfileStore::open(self.profiles.clone(), self.sources())
    }
}

/// One `[[profile]]` table.
fn table(id: &str, host: &str, login: Option<&str>, key_file: Option<&str>) -> String {
    let mut text = format!("[[profile]]\nid = \"{id}\"\nname = \"{id}\"\nhost = \"{host}\"\n");
    if let Some(login) = login {
        text.push_str(&format!("login = \"{login}\"\n"));
    }
    if let Some(key_file) = key_file {
        text.push_str(&format!("key_file = \"{key_file}\"\n"));
    }
    text.push('\n');
    text
}

/// The key file of each profile, by id.
fn key_files(store: &ProfileStore) -> Vec<(String, Login, String)> {
    store
        .profiles()
        .iter()
        .map(|profile| (profile.id.clone(), profile.login, profile.key_file.clone()))
        .collect()
}

const CONFIG: &str = "Host web\n  HostName web.example.com\n  IdentityFile ~/.ssh/web_key\n\n\
                      Host db\n  IdentityFile ~/.ssh/db_key\n  IdentityFile ~/.ssh/second\n\n\
                      Host shared-a\n  HostName shared.example.com\n  IdentityFile ~/.ssh/a\n\n\
                      Host shared-b\n  HostName shared.example.com\n  IdentityFile ~/.ssh/b\n\n\
                      Host bare\n  User pi\n";

#[test]
fn read_profiles_migrates_in_memory_and_writes_nothing() {
    let files = MigrationFiles::new("read-only", CONFIG, "", &["id_ed25519"]);
    let text = [
        table("old", "web.example.com", Some("agent"), Some("")),
        table("pw", "db.example.com", Some("password"), None),
    ]
    .concat();
    std::fs::write(&files.profiles, &text).unwrap();
    let profiles = super::read_profiles(&files.profiles, &files.sources()).unwrap();
    let found: Vec<(String, Login, String)> = profiles
        .iter()
        .map(|profile| (profile.id.clone(), profile.login, profile.key_file.clone()))
        .collect();
    assert_eq!(
        found,
        vec![
            ("old".to_owned(), Login::Key, "~/.ssh/web_key".to_owned()),
            ("pw".to_owned(), Login::Password, String::new()),
        ]
    );
    // Neither the file nor a backup was written.
    assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), text);
    assert!(!backup_path(&files.profiles).exists());

    // A missing file is no profiles; a broken one names its line.
    let missing = files.profiles.with_file_name("missing.toml");
    assert_eq!(
        super::read_profiles(&missing, &files.sources()).unwrap(),
        Vec::new()
    );
    std::fs::write(&files.profiles, "[[profile]]\nid = \"a\"\nname = \n").unwrap();
    let error = super::read_profiles(&files.profiles, &files.sources()).unwrap_err();
    let StoreError::Read { path, message } = error else {
        panic!("not a read error");
    };
    assert_eq!(path, files.profiles.display().to_string());
    assert!(message.starts_with("line 3: "), "{message}");
}

#[test]
fn agent_profiles_get_their_key_file_in_order() {
    let files = MigrationFiles::new(
        "migrate",
        CONFIG,
        "lock_after = \"4h\"\n\n[[key]]\npath = \"~/.ssh/listed\"\n",
        &["id_ed25519"],
    );
    let text = [
        // 1. its own key file.
        table("own", "web.example.com", Some("agent"), Some("~/.ssh/own")),
        // 2. the config host by HostName, and by name (its first IdentityFile).
        table("by-host-name", "web.example.com", Some("agent"), Some("")),
        table("by-name", "DB", Some("agent"), None),
        // 2 skipped: two hosts match; 3. the only key of keys.toml.
        table("several", "shared.example.com", Some("agent"), None),
        // 2 skipped: the host has no IdentityFile; 3. keys.toml.
        table("bare", "bare", Some("agent"), None),
        // Password and key profiles do not change; a missing login is a key.
        table("password", "p.example.com", Some("password"), None),
        table("key", "k.example.com", Some("key"), Some("~/.ssh/k")),
        table("no-login", "n.example.com", None, Some("~/.ssh/n")),
    ]
    .concat();
    let store = files.open(&text);
    assert!(store.load_error().is_none());
    let key = Login::Key;
    let expected = [
        ("own", key, "~/.ssh/own"),
        ("by-host-name", key, "~/.ssh/web_key"),
        ("by-name", key, "~/.ssh/db_key"),
        ("several", key, "~/.ssh/listed"),
        ("bare", key, "~/.ssh/listed"),
        ("password", Login::Password, ""),
        ("key", key, "~/.ssh/k"),
        ("no-login", key, "~/.ssh/n"),
    ]
    .map(|(id, login, file)| (id.to_owned(), login, file.to_owned()));
    assert_eq!(key_files(&store), expected);

    // Saved at once, after a copy of the file as it was.
    assert_eq!(
        std::fs::read_to_string(backup_path(&files.profiles)).unwrap(),
        text
    );
    let saved = std::fs::read_to_string(&files.profiles).unwrap();
    assert!(!saved.contains("agent"), "{saved}");
    let again = ProfileStore::open(files.profiles.clone(), KeySources::default());
    assert_eq!(key_files(&again), expected);
    // The old key list is left as it is.
    assert!(
        std::fs::read_to_string(&files.keys)
            .unwrap()
            .contains("~/.ssh/listed")
    );
}

#[test]
fn the_default_keys_count_only_when_one_exists() {
    // keys.toml lists two keys, so step 3 is skipped; only ~/.ssh/id_ecdsa exists.
    let two_keys = "[[key]]\npath = \"~/.ssh/one\"\n\n[[key]]\npath = \"~/.ssh/two\"\n";
    let files = MigrationFiles::new("defaults-one", "", two_keys, &["id_ecdsa"]);
    let first = table("first", "x.example.com", Some("agent"), None);
    let store = files.open(&first);
    assert_eq!(store.profiles()[0].key_file, "~/.ssh/id_ecdsa");
    assert_eq!(store.profiles()[0].login, Login::Key);

    // With two default keys there is no choice: no key file ("No key").
    std::fs::write(files.home.join(".ssh").join("id_rsa"), "a key").unwrap();
    let second = table("second", "y.example.com", Some("agent"), None);
    let store = files.open(&second);
    assert_eq!(store.profiles()[0].key_file, "");
    assert_eq!(store.profiles()[0].login, Login::Key);

    // The backup is made once and never overwritten.
    assert_eq!(
        std::fs::read_to_string(backup_path(&files.profiles)).unwrap(),
        first
    );
    let saved = std::fs::read_to_string(&files.profiles).unwrap();
    assert!(saved.contains("login = \"key\""), "{saved}");
    assert!(!saved.contains("agent"), "{saved}");
}

#[test]
fn a_broken_file_is_not_migrated() {
    let files = MigrationFiles::new("migrate-broken", CONFIG, "", &["id_ed25519"]);
    let broken = "[[profile]]\nid = \"a\"\nlogin = \"agent\"\nname = ";
    let store = files.open(broken);
    assert!(store.load_error().is_some());
    assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), broken);
    assert!(!backup_path(&files.profiles).exists());

    // A file without agent profiles is not written or copied either.
    let plain = table("key", "k.example.com", Some("key"), Some("~/.ssh/k"));
    let store = files.open(&plain);
    assert!(store.load_error().is_none());
    assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), plain);
    assert!(!backup_path(&files.profiles).exists());
}

/// The ids of the store's profiles in order.
fn ids(store: &ProfileStore) -> Vec<&str> {
    store
        .profiles()
        .iter()
        .map(|profile| profile.id.as_str())
        .collect()
}

#[test]
fn moving_a_profile_changes_the_saved_order_and_stops_at_the_ends() {
    let folder = TempFolder::new("move");
    let path = folder.0.join("profiles.toml");
    let mut store = ProfileStore::open(path.clone(), KeySources::default());
    for (id, name) in [("a", "web-01"), ("b", "web-02"), ("c", "web-03")] {
        store.save_profile(profile(id, name)).unwrap();
    }
    assert_eq!(store.move_profile("b", -1), Ok(true));
    assert_eq!(ids(&store), ["b", "a", "c"]);
    assert_eq!(store.move_profile("b", -1), Ok(false));
    assert_eq!(store.move_profile("c", 1), Ok(false));
    assert_eq!(store.move_profile("gone", 1), Ok(false));
    assert_eq!(store.move_profile("a", 1), Ok(true));
    assert_eq!(ids(&store), ["b", "c", "a"]);
    // The file has the new order.
    let again = ProfileStore::open(path, KeySources::default());
    assert_eq!(ids(&again), ["b", "c", "a"]);
}

#[test]
fn a_failed_move_leaves_the_order_as_it_was() {
    let folder = TempFolder::new("move-fail");
    let path = folder.0.join("profiles.toml");
    let mut store = ProfileStore::open(path.clone(), KeySources::default());
    store.save_profile(profile("a", "web-01")).unwrap();
    store.save_profile(profile("b", "web-02")).unwrap();
    // A folder where the file goes makes the write fail.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(store.move_profile("b", -1).is_err());
    assert_eq!(ids(&store), ["a", "b"]);
}

#[test]
fn a_failed_backup_keeps_the_file_as_it_was() {
    let files = MigrationFiles::new("migrate-no-backup", "", "", &["id_rsa"]);
    // A backup that cannot be made: its folder does not exist.
    let backup = files
        .profiles
        .with_file_name("missing")
        .join("profiles.toml.before-keys");
    let text = table("old", "x.example.com", Some("agent"), None);
    std::fs::write(&files.profiles, &text).unwrap();
    let mut store = ProfileStore::open_with_backup(files.profiles.clone(), files.sources(), backup);
    assert_eq!(store.profiles()[0].key_file, "~/.ssh/id_rsa");
    assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), text);

    // Saving refuses too, so the old file is never lost.
    let error = store.save_profile(profile("new", "web-03")).unwrap_err();
    assert!(error.to_string().contains("before-keys"), "{error}");
    assert_eq!(std::fs::read_to_string(&files.profiles).unwrap(), text);
}

#[test]
fn the_backup_holds_the_text_as_read_and_is_never_replaced() {
    let folder = TempFolder::new("backup");
    let backup = folder.0.join("profiles.toml.before-keys");
    make_backup(&backup, "original").unwrap();
    // A second PenSSH that started at the same time finds the backup and leaves it.
    make_backup(&backup, "already migrated").unwrap();
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), "original");

    // Two stores that read the same old file: the backup is the old text, not what the
    // first one saved in the meantime.
    let files = MigrationFiles::new("migrate-race", "", "", &["id_rsa"]);
    let text = table("old", "x.example.com", Some("agent"), None);
    std::fs::write(&files.profiles, &text).unwrap();
    // The late store could not save yet: its backup folder does not exist.
    let mut late = ProfileStore::open_with_backup(
        files.profiles.clone(),
        files.sources(),
        folder.0.join("missing").join("backup"),
    );
    assert_eq!(late.unsaved_original.as_deref(), Some(text.as_str()));
    let first = ProfileStore::open(files.profiles.clone(), files.sources());
    assert_eq!(
        std::fs::read_to_string(backup_path(&files.profiles)).unwrap(),
        text
    );
    late.unsaved_original = Some(text.clone());
    late.backup = Some(backup_path(&files.profiles));
    late.save_profile(profile("new", "web-03")).unwrap();
    assert_eq!(
        std::fs::read_to_string(backup_path(&files.profiles)).unwrap(),
        text
    );
    assert_eq!(first.profiles().len(), 1);
}

#[test]
fn a_broken_file_is_never_overwritten() {
    let folder = TempFolder::new("broken");
    let path = folder.0.join("profiles.toml");
    std::fs::write(&path, "[[profile]\nname = ").unwrap();
    let mut store = ProfileStore::open(path.clone(), KeySources::default());
    assert!(matches!(store.load_error(), Some(StoreError::Read { .. })));
    assert!(matches!(
        store.save_profile(profile("a", "web-01")),
        Err(StoreError::Broken { .. })
    ));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "[[profile]\nname = "
    );

    // Fixed by hand: the next check reads it again.
    std::fs::write(&path, "").unwrap();
    // Make sure the modified time differs even on coarse clocks.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert!(store.reload_if_changed());
    assert!(store.load_error().is_none());
    store.save_profile(profile("a", "web-01")).unwrap();
}

#[test]
fn a_read_older_than_a_save_does_not_undo_the_save() {
    let folder = TempFolder::new("store-race");
    let path = folder.0.join("profiles.toml");
    let mut store = ProfileStore::open(path.clone(), KeySources::default());
    // Another program writes version A; the watcher reads it.
    let mut other = ProfileStore::open(path.clone(), KeySources::default());
    other.save_profile(profile("a", "web-01")).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000),
    )
    .unwrap();
    drop(file);
    let older = super::ProfileRead::read(&path, &KeySources::default());
    // Before the window takes it, the user saves.
    store.save_profile(profile("b", "db-01")).unwrap();
    assert!(!store.take_read(older), "the older read is skipped");
    let names: Vec<&str> = store.profiles().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["db-01"]);
    // A read of the file as it is now is the store's own save: nothing to take either.
    let now = super::ProfileRead::read(&path, &KeySources::default());
    assert!(!store.take_read(now));
    // A later change by another program is taken.
    let mut third = ProfileStore::open(path.clone(), KeySources::default());
    third.save_profile(profile("c", "cache-01")).unwrap();
    let file = std::fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_100),
    )
    .unwrap();
    drop(file);
    let newer = super::ProfileRead::read(&path, &KeySources::default());
    assert!(store.take_read(newer));
    let names: Vec<&str> = store.profiles().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["db-01", "cache-01"]);
}

#[test]
fn an_old_terminal_field_loads_and_the_next_save_drops_it() {
    let folder = TempFolder::new("old-terminal");
    let path = folder.0.join("profiles.toml");
    std::fs::write(
        &path,
        "[[profile]]\nid = \"x\"\nname = \"pi\"\nhost = \"10.0.0.2\"\nterminal = \"pwsh\"\n",
    )
    .unwrap();
    let mut store = ProfileStore::open(path.clone(), KeySources::default());
    assert_eq!(store.profiles()[0].name, "pi");
    store.save_profile(profile("y", "web-01")).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("terminal"), "{text}");
    let again = ProfileStore::open(path, KeySources::default());
    let pi = again.profiles().iter().find(|profile| profile.name == "pi");
    assert_eq!(pi.map(|profile| profile.host.as_str()), Some("10.0.0.2"));
}
