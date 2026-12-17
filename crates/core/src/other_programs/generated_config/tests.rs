//! Unit tests of this module.

use super::{
    ConfigProfile, ConfigSettings, ConfigTarget, ConfigWriter, HEADER, NOT_IN_CONFIG_NO_KEY,
    NOT_IN_CONFIG_UNSAFE, config_alias, config_text, identity_file_for, quoted_path,
    write_if_changed,
};
use crate::profiles::{Login, Profile};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HOME: &str = r"C:\Users\dev";

fn profile(name: &str, host: &str, login: Login) -> Profile {
    Profile {
        id: format!("id-{name}"),
        name: name.to_owned(),
        host: host.to_owned(),
        port: 22,
        user: String::new(),
        login,
        key_file: String::new(),
        proxy_jump: String::new(),
        remote_folder: String::new(),
    }
}

fn settings(known_hosts_command: Option<&str>) -> ConfigSettings {
    ConfigSettings {
        agent_pipe: r"\\.\pipe\penssh-agent-dev".to_owned(),
        known_hosts: PathBuf::from(r"C:\Users\dev\.ssh\known_hosts"),
        home: Some(PathBuf::from(HOME)),
        known_hosts_command: known_hosts_command.map(PathBuf::from),
    }
}

/// A temporary folder, deleted at the end of the test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        let path = std::env::temp_dir().join(format!(
            "penssh-test-config-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_text_of_the_spec_example() {
    let mut web = profile("web-01", "web-01.example.com", Login::Key);
    web.user = "deploy".to_owned();
    let mut shop = profile("Shop staging", "staging.shop.example.com", Login::Key);
    shop.port = 2222;
    shop.proxy_jump = "bastion".to_owned();
    let mut backup = profile("DB (backup)", "10.0.4.17", Login::Password);
    backup.user = "backup".to_owned();
    let no_key = profile("New server", "new.example.com", Login::Key);
    let public = PathBuf::from(r"C:\Users\dev\AppData\Local\penssh\public\q3Vt-R0hN6l1y.pub");
    let entries = [
        ConfigProfile {
            profile: web,
            identity_file: Some(public.clone()),
        },
        ConfigProfile {
            profile: shop,
            identity_file: Some(public),
        },
        ConfigProfile {
            profile: backup,
            identity_file: None,
        },
        ConfigProfile {
            profile: no_key,
            identity_file: None,
        },
    ];
    let expected = format!(
        "{HEADER}
Host web-01
  HostName web-01.example.com
  User deploy
  IdentityFile \"~/AppData/Local/penssh/public/q3Vt-R0hN6l1y.pub\"
  IdentitiesOnly yes
  IdentityAgent \"\\\\\\\\.\\\\pipe\\\\penssh-agent-dev\"
  PreferredAuthentications publickey
  UserKnownHostsFile \"~/.ssh/known_hosts\"

Host shop-staging
  HostName staging.shop.example.com
  Port 2222
  IdentityFile \"~/AppData/Local/penssh/public/q3Vt-R0hN6l1y.pub\"
  IdentitiesOnly yes
  IdentityAgent \"\\\\\\\\.\\\\pipe\\\\penssh-agent-dev\"
  PreferredAuthentications publickey
  UserKnownHostsFile \"~/.ssh/known_hosts\"
  ProxyJump bastion

Host db-backup
  HostName 10.0.4.17
  User backup
  PreferredAuthentications password,keyboard-interactive
  UserKnownHostsFile \"~/.ssh/known_hosts\"

# New server has no key yet.
"
    );
    assert_eq!(config_text(&entries, &settings(None)), expected);
    // The IdentityAgent value is the pipe with each backslash doubled.
    assert!(expected.contains(r#"IdentityAgent "\\\\.\\pipe\\penssh-agent-dev""#));
    assert!(!expected.contains("KnownHostsCommand"));
}

#[test]
fn known_hosts_command_names_the_full_path() {
    let mut web = profile("web-01", "web-01.example.com", Login::Key);
    web.key_file = "~/.ssh/a".to_owned();
    let backup = profile("backup", "10.0.4.17", Login::Password);
    let entries = [
        ConfigProfile {
            profile: web,
            identity_file: Some(PathBuf::from(r"C:\Users\dev\.ssh\a")),
        },
        ConfigProfile {
            profile: backup,
            identity_file: None,
        },
    ];
    let text = config_text(
        &entries,
        &settings(Some(r"C:\Users\dev\Apps\PenSSH\cli\penssh.exe")),
    );
    let line =
        "  KnownHostsCommand \"C:/Users/dev/Apps/PenSSH/cli/penssh.exe\" host-key %I %H %p %t %K\n";
    // Every block has it, never in the ~ form.
    assert_eq!(text.matches(line).count(), 2, "{text}");
}

#[test]
fn paths_keep_spaces_and_double_percent() {
    let home = Some(Path::new(HOME));
    assert_eq!(
        quoted_path(Path::new(r"C:\Users\dev\My Keys\100%\a.pub"), home),
        "\"~/My Keys/100%%/a.pub\""
    );
    assert_eq!(
        quoted_path(Path::new(r"D:\keys\a b.ppk"), home),
        "\"D:/keys/a b.ppk\""
    );
    let mut web = profile("web", "h", Login::Key);
    web.key_file = r"D:\keys\a b.ppk".to_owned();
    let text = config_text(
        &[ConfigProfile {
            profile: web,
            identity_file: Some(PathBuf::from(r"D:\keys\50% off\a b.ppk")),
        }],
        &settings(Some(r"D:\Apps\Pen SSH%\cli\penssh.exe")),
    );
    assert!(
        text.contains("  IdentityFile \"D:/keys/50%% off/a b.ppk\"\n"),
        "{text}"
    );
    assert!(
        text.contains("  KnownHostsCommand \"D:/Apps/Pen SSH%%/cli/penssh.exe\" host-key"),
        "{text}"
    );
}

#[test]
fn values_ssh_would_misread_leave_only_a_comment() {
    // profiles.toml edited by hand never went through the profile dialog's checks.
    let entry = |change: &dyn Fn(&mut Profile)| {
        let mut profile = profile("web", "web.example.com", Login::Password);
        change(&mut profile);
        ConfigProfile {
            profile,
            identity_file: None,
        }
    };
    let unsafe_entries = [
        entry(&|profile| profile.user = "John Doe".to_owned()),
        entry(&|profile| profile.host = "h\n  ProxyCommand calc.exe".to_owned()),
        entry(&|profile| profile.host = String::new()),
        entry(&|profile| profile.host = "-oProxyCommand=x".to_owned()),
        entry(&|profile| profile.proxy_jump = "a b".to_owned()),
        entry(&|profile| profile.user = "u\"ser".to_owned()),
    ];
    for unsafe_entry in unsafe_entries {
        let text = config_text(std::slice::from_ref(&unsafe_entry), &settings(None));
        assert_eq!(
            text,
            format!("{HEADER}\n# web {}\n", super::UNSAFE_PROFILE),
            "{:?}",
            unsafe_entry.profile
        );
    }
    let mut keyed = profile("key", "h", Login::Key);
    keyed.key_file = "x".to_owned();
    let text = config_text(
        &[ConfigProfile {
            profile: keyed,
            identity_file: Some(PathBuf::from("C:\\keys\\a\"\nProxyCommand x")),
        }],
        &settings(None),
    );
    assert!(!text.contains("ProxyCommand"), "{text}");

    // Safe values that ssh would expand or unescape are written so it reads them back.
    let text = config_text(
        &[entry(&|profile| {
            profile.host = "fe80::1%eth0".to_owned();
            profile.user = r"DOMAIN\backup".to_owned();
        })],
        &settings(None),
    );
    assert!(text.contains("  HostName fe80::1%%eth0\n"), "{text}");
    assert!(text.contains(r"  User DOMAIN\\backup"), "{text}");
}

#[test]
fn a_name_cannot_break_out_of_its_comment() {
    let text = config_text(
        &[ConfigProfile {
            profile: profile("evil\nHost *", "h", Login::Key),
            identity_file: None,
        }],
        &settings(None),
    );
    assert!(
        text.ends_with("\n# evil Host * has no key yet.\n"),
        "{text}"
    );
    assert!(!text.contains("\nHost *"), "{text}");
}

#[test]
fn the_identity_file_is_the_public_file_or_else_the_private_file() {
    let folder = Folder::new();
    let public_dir = folder.0.join("public");
    let plain = folder.0.join("plain_key");
    std::fs::write(&plain, crate::agent::keys::tests::ED25519_PLAIN).unwrap();
    let pem = folder.0.join("pem_key");
    std::fs::write(&pem, crate::agent::keys::tests::RSA_PEM_ENCRYPTED).unwrap();

    let mut keyed = profile("k", "h", Login::Key);
    keyed.key_file = plain.display().to_string();
    let identity = identity_file_for(&keyed, None, Some(&public_dir)).unwrap();
    assert_eq!(identity.parent(), Some(public_dir.as_path()));
    let line = std::fs::read_to_string(&identity).unwrap();
    assert!(line.starts_with("ssh-ed25519 "), "{line}");
    assert!(line.trim_end().ends_with(" plain_key"), "{line}");

    // An encrypted PEM key without a .pub: its public part is unknown.
    keyed.key_file = pem.display().to_string();
    assert_eq!(
        identity_file_for(&keyed, None, Some(&public_dir)),
        Some(pem)
    );
    // A missing file: the private path, so ssh names it in its error.
    let missing = folder.0.join("gone");
    keyed.key_file = missing.display().to_string();
    assert_eq!(
        identity_file_for(&keyed, None, Some(&public_dir)),
        Some(missing)
    );
    // No public folder: the private file.
    keyed.key_file = plain.display().to_string();
    assert_eq!(identity_file_for(&keyed, None, None), Some(plain));
    keyed.key_file = "  ".to_owned();
    assert_eq!(identity_file_for(&keyed, None, Some(&public_dir)), None);
    let password = profile("p", "h", Login::Password);
    assert_eq!(identity_file_for(&password, None, Some(&public_dir)), None);
}

#[test]
fn the_file_is_written_only_when_its_text_changes_and_only_for_this_account() {
    let folder = Folder::new();
    // Everyone may write in the folder, so a file made there would inherit that.
    crate::agent::security::open_folder_to_everyone(&folder.0).unwrap();
    let loose = folder.0.join("loose");
    std::fs::write(&loose, "x").unwrap();
    assert!(crate::agent::security::file_readable_by_others(&loose).unwrap());

    let path = folder.0.join("penssh").join("ssh_config");
    assert!(write_if_changed(&path, "one\n").unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
    assert!(!crate::agent::security::file_readable_by_others(&path).unwrap());
    assert!(!write_if_changed(&path, "one\n").unwrap());
    assert!(write_if_changed(&path, "two\n").unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\n");
    assert!(!crate::agent::security::file_readable_by_others(&path).unwrap());
    // No temporary file is left next to it.
    let names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["ssh_config"]);

    // A file with the right text but opened up to everyone gets its ACL back.
    crate::agent::security::open_file_to_everyone(&path).unwrap();
    assert!(crate::agent::security::file_readable_by_others(&path).unwrap());
    assert!(!write_if_changed(&path, "two\n").unwrap());
    assert!(!crate::agent::security::file_readable_by_others(&path).unwrap());
}

#[test]
fn a_config_that_ssh_holds_open_is_replaced_once_it_lets_go() {
    use std::os::windows::fs::OpenOptionsExt;

    // FILE_SHARE_READ only, as a reader that does not let the file be replaced.
    const FILE_SHARE_READ: u32 = 1;
    let folder = Folder::new();
    let path = folder.0.join("ssh_config");
    assert!(write_if_changed(&path, "one\n").unwrap());
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&path)
        .unwrap();
    let reader = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        drop(held);
    });
    assert!(write_if_changed(&path, "two\n").unwrap());
    reader.join().unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "two\n");
}

/// Waits until the writer handled a number of lists.
fn wait_handled(writer: &ConfigWriter, count: u64) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while writer.handled() < count {
        assert!(Instant::now() < deadline, "the writer did not write");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn known_hosts_command_is_written_only_for_an_ssh_that_knows_it() {
    let command = r"C:\Apps\PenSSH\cli\penssh.exe";
    for system_ssh in [None, crate::other_programs::system_ssh::find()] {
        let folder = Folder::new();
        let file = folder.0.join("ssh_config");
        let knows = system_ssh
            .as_deref()
            .and_then(crate::other_programs::system_ssh::version_of)
            .is_some_and(|version| version.has_known_hosts_command());
        let target = ConfigTarget {
            file: file.clone(),
            public_dir: None,
            settings: settings(Some(command)),
            system_ssh,
        };
        let writer = ConfigWriter::start(target, Arc::new(|| {})).unwrap();
        writer.write(vec![profile(
            "web-01",
            "web-01.example.com",
            Login::Password,
        )]);
        wait_handled(&writer, 1);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            text.contains(
                "KnownHostsCommand \"C:/Apps/PenSSH/cli/penssh.exe\" host-key %I %H %p %t %K"
            ),
            knows,
            "{text}"
        );
    }
}
#[test]
fn the_writer_thread_writes_each_change_and_reports_a_failure_once() {
    let folder = Folder::new();
    let file = folder.0.join("ssh_config");
    let target = ConfigTarget {
        file: file.clone(),
        public_dir: Some(folder.0.join("public")),
        settings: settings(None),
        system_ssh: None,
    };
    let writer = ConfigWriter::start(target, Arc::new(|| {})).unwrap();
    writer.write(vec![profile(
        "web-01",
        "web-01.example.com",
        Login::Password,
    )]);
    wait_handled(&writer, 1);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("Host web-01\n"), "{text}");
    writer.write(vec![profile(
        "Renamed",
        "web-01.example.com",
        Login::Password,
    )]);
    wait_handled(&writer, 2);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("Host renamed\n"), "{text}");
    assert!(!text.contains("Host web-01\n"), "{text}");
    assert_eq!(writer.take_new_error(), None);

    // A folder where the file should be: the write fails, and says so once.
    let blocked_folder = Folder::new();
    let blocked = blocked_folder.0.join("ssh_config");
    std::fs::create_dir_all(blocked.join("inside")).unwrap();
    let target = ConfigTarget {
        file: blocked.clone(),
        public_dir: None,
        settings: settings(None),
        system_ssh: None,
    };
    let writer = ConfigWriter::start(target, Arc::new(|| {})).unwrap();
    writer.write(Vec::new());
    wait_handled(&writer, 1);
    let error = writer.take_new_error().unwrap();
    assert_eq!(error.path, blocked.display().to_string());
    assert!(!error.reason.is_empty());
    assert_eq!(writer.take_new_error(), None);
    writer.write(Vec::new());
    wait_handled(&writer, 2);
    assert_eq!(writer.take_new_error(), None);
}

#[test]
fn config_alias_is_the_host_name_of_the_block_and_tells_why_one_is_missing() {
    let mut web = profile("Web 01", "web.example.com", Login::Password);
    web.id = "web".to_owned();
    let mut same = profile("web-01", "other.example.com", Login::Password);
    same.id = "same".to_owned();
    let mut no_key = profile("db", "db.example.com", Login::Key);
    no_key.id = "db".to_owned();
    let mut unsafe_host = profile("odd", "bad host", Login::Password);
    unsafe_host.id = "odd".to_owned();
    let mut bad_key = profile("quoted", "quoted.example.com", Login::Key);
    bad_key.id = "quoted".to_owned();
    bad_key.key_file = "~/.ssh/a\"b".to_owned();
    let profiles = vec![web, same, no_key, unsafe_host, bad_key];
    assert_eq!(config_alias(&profiles, "quoted"), Err(NOT_IN_CONFIG_UNSAFE));
    assert_eq!(config_alias(&profiles, "web"), Ok("web-01".to_owned()));
    // The clash counts in file order, as in the Host blocks.
    assert_eq!(config_alias(&profiles, "same"), Ok("web-01-2".to_owned()));
    assert_eq!(config_alias(&profiles, "db"), Err(NOT_IN_CONFIG_NO_KEY));
    assert_eq!(config_alias(&profiles, "odd"), Err(NOT_IN_CONFIG_UNSAFE));
    assert_eq!(config_alias(&profiles, "gone"), Err(NOT_IN_CONFIG_UNSAFE));
    // The text of the file really has the blocks the aliases name.
    let entries: Vec<ConfigProfile> = profiles
        .iter()
        .map(|profile| ConfigProfile {
            profile: profile.clone(),
            identity_file: None,
        })
        .collect();
    let text = config_text(&entries, &settings(None));
    assert!(text.contains("Host web-01\n") && text.contains("Host web-01-2\n"));
}
