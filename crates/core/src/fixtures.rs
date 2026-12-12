//! Fake data for the UI prototype and the design preview (`--preview`).
//!
//! The listings match the mockups in `design/screens/`. The local folder is as big as the user's
//! real photo folder (about 10 500 entries) so sorting and scrolling are tested at that size.

use std::time::{Duration, Instant};

use crate::agent::key_info::KeyInfo;
use crate::agent::{AgentSnapshot, AgentStatus, KeyState, KeyView, LockAfter, UnlockPrompt};
use crate::entry::{Entry, EntryKind, sort_by_name};
use crate::other_programs::access::{
    AccessCard, CardKind, GrantView, HostKeyCard, KeyRef, LogLine, ProfileRef, ProgramView,
};
use crate::other_programs::signer::Signer;
use crate::profiles::ssh_config::ConfigHost;
use crate::profiles::{Login, Profile};
use crate::terminal::TerminalKind;
use crate::time::{format_minutes, unix_time};
use crate::transfer::Direction;
use crate::transfer::conflict::{ClashAnswer, FileExistsQuestion};
use crate::transfer::edit::{EditChangedQuestion, RemoteFacts};
use crate::transfer::queue::{self, QueueRow, QueueSummary, RowIcon, RowState};

/// Number of entries in the local fixture folder.
pub const LOCAL_ENTRY_COUNT: usize = 10_512;

/// The local fixture folder, as path parts after the drive.
pub const LOCAL_PATH: [&str; 2] = ["Photos", "2026"];

/// The remote fixture folder, as path parts after `/`.
pub const REMOTE_PATH: [&str; 3] = ["var", "www", "shop"];

/// The server of the fixture SFTP window.
pub const REMOTE_ADDRESS: &str = "deploy@web-01.example.com:22";

/// The remote bookmarks of screen 2.13, in the order they were added; the first one is the
/// fixture window's remote folder.
pub const REMOTE_BOOKMARKS: [&str; 4] = [
    "/var/www/shop",
    "/var/log/nginx",
    "/home/deploy/backups",
    "/srv/storage/photos/2026/holiday",
];

/// The local bookmarks of the fixture window.
pub const LOCAL_BOOKMARKS: [&str; 2] = [r"D:\Photos\2026", r"D:\Work\Clients"];

/// The places of the fixture window (screen 2.13): its remote bookmarks and the local ones.
///
/// @param host the fixture window's host key.
/// @return the content of a places store.
pub fn places(host: &str) -> crate::places::PlacesData {
    let mut data = crate::places::PlacesData::default();
    data.local.bookmarks = LOCAL_BOOKMARKS
        .iter()
        .map(|path| (*path).to_owned())
        .collect();
    data.hosts.insert(
        host.to_owned(),
        crate::places::HostPlaces {
            last_remote: None,
            last_local: None,
            bookmarks: REMOTE_BOOKMARKS
                .iter()
                .map(|path| (*path).to_owned())
                .collect(),
        },
    );
    data
}

/// Builds the local fixture listing (`D:\Photos\2026`), sorted by name.
///
/// @return 2 folders and 10 510 photos and videos.
pub fn local_listing() -> Vec<Entry> {
    let mut entries = vec![
        folder("Holiday", unix_time(2026, 12, 1, 9, 14, 0)),
        folder("Screenshots", unix_time(2026, 11, 28, 17, 2, 0)),
    ];

    // The first photos are the ones the mockup shows, with the same sizes.
    let shown: [(i64, i64, i64, u64); 6] = [
        (18, 15, 2, 4_928_307),
        (18, 15, 30, 5_347_738),
        (18, 16, 11, 5_138_022),
        (18, 17, 44, 5_557_453),
        (18, 20, 15, 4_823_449),
        (18, 22, 40, 5_242_880),
    ];
    let mut time = 0;
    for (hour, minute, second, size) in shown {
        time = unix_time(2026, 11, 24, hour, minute, second);
        entries.push(file(&photo_name("IMG", time, "jpg"), size, time));
    }

    // The rest follow at irregular intervals, with sizes between about 3.8 and 6.2 MB.
    let mut random = Lcg::new(2026);
    while entries.len() < LOCAL_ENTRY_COUNT {
        time += 20 + random.below(900);
        let is_video = random.below(40) == 0;
        if is_video {
            let size = 40_000_000 + random.below_u64(300_000_000);
            entries.push(file(&photo_name("VID", time, "mp4"), size, time));
        } else {
            let size = 4_000_000 + random.below_u64(2_500_000);
            entries.push(file(&photo_name("IMG", time, "jpg"), size, time));
        }
    }

    sort_by_name(&mut entries);
    entries
}

/// An account of the fixture server: name and ID (users and groups alike).
type Account = (&'static str, u32);

/// The owners of the fixture server (also used as groups).
const DEPLOY: Account = ("deploy", 1000);
const WWW_DATA: Account = ("www-data", 33);
const ROOT: Account = ("root", 0);

/// The rights of one fixture entry: name, mode, owner, group.
type Rights = (&'static str, u32, Account, Account);

/// The permissions, owner and group of the remote fixture entries (mockups 2.11 to 2.12b).
/// Entries not named here are `deploy:www-data` with 0644 for files and 0755 for folders.
const REMOTE_RIGHTS: [Rights; 8] = [
    ("html", 0o755, DEPLOY, DEPLOY),
    ("logs", 0o750, DEPLOY, WWW_DATA),
    ("uploads", 0o775, WWW_DATA, WWW_DATA),
    ("current", 0o777, DEPLOY, DEPLOY),
    (".env", 0o600, DEPLOY, WWW_DATA),
    ("composer.json", 0o644, DEPLOY, WWW_DATA),
    ("index.php", 0o644, DEPLOY, WWW_DATA),
    ("robots.txt", 0o644, ROOT, ROOT),
];

/// Gives fixture remote entries their permissions, owner and group, as a listing session
/// would: the named ones from [`REMOTE_RIGHTS`], the others the defaults (folders at the top
/// of the server belong to root).
///
/// @param entries the entries of one remote folder.
/// @param top true for the server's `/`.
fn add_rights(entries: &mut [Entry], top: bool) {
    for entry in entries {
        let named = REMOTE_RIGHTS.iter().find(|(name, ..)| *name == entry.name);
        let (mode, owner, group) = match named {
            Some((_, mode, owner, group)) => (*mode, *owner, *group),
            None if top => (0o755, ROOT, ROOT),
            None if entry.kind == EntryKind::File => (0o644, DEPLOY, WWW_DATA),
            None => (0o755, DEPLOY, WWW_DATA),
        };
        entry.permissions = Some(mode);
        entry.owner = Some(owner.0.to_owned());
        entry.uid = Some(owner.1);
        entry.group = Some(group.0.to_owned());
        entry.gid = Some(group.1);
    }
}

/// Builds the remote fixture listing (`/var/www/shop`), sorted by name, with the permissions
/// and owners of mockup 2.11.
///
/// @return 12 entries: folders, a symlink, a hidden file and plain files.
pub fn remote_listing() -> Vec<Entry> {
    let mut entries = vec![
        folder("html", unix_time(2026, 12, 5, 11, 20, 0)),
        folder("logs", unix_time(2026, 12, 9, 7, 59, 0)),
        folder("uploads", unix_time(2026, 12, 8, 23, 14, 0)),
        Entry {
            link_target: Some("releases/42".to_owned()),
            link_to_folder: true,
            ..Entry::new(
                "current",
                EntryKind::Symlink,
                0,
                Some(unix_time(2026, 12, 5, 11, 21, 0)),
            )
        },
        file(".env", 612, unix_time(2026, 11, 30, 10, 2, 0)),
        file("composer.json", 2_150, unix_time(2026, 11, 18, 15, 44, 0)),
        file("index.php", 418, unix_time(2026, 11, 2, 9, 12, 0)),
        file("robots.txt", 68, unix_time(2026, 8, 2, 12, 0, 0)),
        file("sitemap.xml", 18_204, unix_time(2026, 12, 9, 3, 0, 0)),
        file("version.txt", 9, unix_time(2026, 12, 5, 11, 21, 0)),
        file("web.config", 1_311, unix_time(2026, 6, 14, 16, 40, 0)),
        file("yarn.lock", 412_877, unix_time(2026, 11, 18, 15, 44, 0)),
    ];
    add_rights(&mut entries, false);
    sort_by_name(&mut entries);
    entries
}

/// The fixture drives of the local pane: letter and label (screen 2.6c).
pub const DRIVES: [(&str, &str); 3] = [("C:", "Windows"), ("D:", "Data"), ("E:", "USB drive")];

/// Lists a local fixture folder, so the prototype can open folders, go up and change drives.
///
/// @param drive the drive letter with its colon: "D:".
/// @param path the path parts after the drive: ["Photos", "2026"].
/// @return the sorted listing, or None when the folder does not exist in the fixtures.
pub fn local_folder(drive: &str, path: &[&str]) -> Option<Vec<Entry>> {
    let day = unix_time(2026, 11, 20, 10, 0, 0);
    let mut entries = match (drive, path) {
        ("C:", []) => vec![
            folder("Program Files", day),
            folder("Users", day),
            folder("Windows", day),
        ],
        ("C:", ["Users"]) => vec![folder("Public", day)],
        ("D:", []) => vec![
            folder("Backups", day),
            folder("Photos", unix_time(2026, 12, 1, 9, 14, 0)),
            folder("Projects", day),
            file("notes.txt", 1_204, day),
        ],
        ("D:", ["Photos"]) => vec![
            folder("2025", day),
            folder("2026", unix_time(2026, 12, 1, 9, 14, 0)),
        ],
        ("D:", ["Photos", "2026"]) => return Some(local_listing()),
        ("E:", []) => vec![folder("Install", day), file("readme.txt", 320, day)],
        // Folders shown in a listing above but not filled in: empty.
        ("C:", ["Program Files" | "Windows"] | ["Users", "Public"])
        | (
            "D:",
            ["Backups" | "Projects"]
            | ["Photos", "2025"]
            | ["Photos", "2026", "Holiday" | "Screenshots"],
        )
        | ("E:", ["Install"]) => Vec::new(),
        _ => return None,
    };
    sort_by_name(&mut entries);
    Some(entries)
}

/// Lists a remote fixture folder.
///
/// @param path the path parts after `/`: ["var", "www", "shop"].
/// @return the sorted listing, or None when the folder does not exist in the fixtures.
pub fn remote_folder(path: &[&str]) -> Option<Vec<Entry>> {
    let day = unix_time(2026, 12, 1, 8, 0, 0);
    let mut entries = match path {
        [] => vec![
            folder("etc", day),
            folder("home", day),
            folder("srv", day),
            folder("var", day),
        ],
        ["home"] => vec![folder("deploy", day)],
        ["var"] => vec![folder("log", day), folder("www", day)],
        ["var", "www"] => vec![folder("shop", unix_time(2026, 12, 5, 11, 20, 0))],
        ["var", "www", "shop"] => return Some(remote_listing()),
        ["var", "www", "shop", "uploads"] => vec![
            file(
                "IMG_20261124_181744.jpg",
                5_242_880,
                unix_time(2026, 11, 20, 9, 2, 0),
            ),
            file("banner.png", 184_220, unix_time(2026, 10, 2, 14, 30, 0)),
        ],
        ["etc" | "srv"]
        | ["home", "deploy"]
        | ["var", "log"]
        | ["var", "www", "shop", "html" | "logs" | "current"] => Vec::new(),
        _ => return None,
    };
    add_rights(&mut entries, path.is_empty());
    sort_by_name(&mut entries);
    Some(entries)
}

/// Builds one fixture profile.
///
/// @param name the profile name, also its id.
/// @param user_host `user@host`.
/// @param port the port.
/// @param login how it logs in.
/// @param key_file the key file for `Login::Key`, else empty.
/// @param terminal the terminal.
/// @return the profile.
fn profile(
    name: &str,
    user_host: &str,
    port: u16,
    login: Login,
    key_file: &str,
    terminal: TerminalKind,
) -> Profile {
    let (user, host) = user_host.split_once('@').unwrap_or(("", user_host));
    Profile {
        id: name.to_owned(),
        name: name.to_owned(),
        host: host.to_owned(),
        port,
        user: user.to_owned(),
        login,
        key_file: key_file.to_owned(),
        proxy_jump: String::new(),
        terminal: Some(terminal),
        remote_folder: if name == "shop-staging" {
            "/var/www/shop".to_owned()
        } else {
            String::new()
        },
    }
}

/// Builds the app's own fixture profiles (screen 1.1).
///
/// @return five profiles; the last one logs in with a key but has no key file yet ("No key").
pub fn profiles() -> Vec<Profile> {
    vec![
        profile(
            "web-01",
            "deploy@web-01.example.com",
            22,
            Login::Key,
            "~/.ssh/servers_ed25519",
            TerminalKind::WindowsTerminal,
        ),
        profile(
            "shop-staging",
            "deploy@staging.shop.example.com",
            2222,
            Login::Key,
            "~/.ssh/servers_ed25519",
            TerminalKind::WindowsTerminal,
        ),
        profile(
            "db-backup",
            "backup@10.0.4.17",
            22,
            Login::Password,
            "",
            TerminalKind::Pwsh,
        ),
        profile(
            "storage",
            "files@storage.example.net",
            22,
            Login::Key,
            r"D:\keys\storage.ppk",
            TerminalKind::WindowsTerminal,
        ),
        profile(
            "web-02",
            "deploy@web-02.example.com",
            22,
            Login::Key,
            "",
            TerminalKind::WindowsTerminal,
        ),
    ]
}

/// Builds the fixture hosts of `~/.ssh/config` (screen 1.1).
///
/// @return three hosts.
pub fn config_hosts() -> Vec<ConfigHost> {
    vec![
        ConfigHost {
            name: "bastion".to_owned(),
            host_name: Some("bastion.example.com".to_owned()),
            user: Some("ops".to_owned()),
            port: None,
            identity_files: vec!["~/.ssh/ops_rsa".to_owned()],
            ..ConfigHost::default()
        },
        ConfigHost {
            name: "build-runner".to_owned(),
            host_name: Some("build.example.com".to_owned()),
            user: Some("ci".to_owned()),
            port: None,
            proxy_jump: Some("bastion".to_owned()),
            ..ConfigHost::default()
        },
        ConfigHost {
            name: "pi-home".to_owned(),
            host_name: Some("192.168.1.40".to_owned()),
            user: Some("pi".to_owned()),
            port: None,
            ..ConfigHost::default()
        },
    ]
}

/// Builds the fixture agent: running, two keys unlocked (the first one locks in 12 minutes) and
/// one locked (screens 1.1 and 1.2f).
///
/// @return the snapshot.
pub fn agent_snapshot() -> AgentSnapshot {
    let now = Instant::now();
    let key =
        |name: &str, key_type: &str, fingerprint: &str, path: &str, minutes: Option<u64>| KeyView {
            id: path.to_owned(),
            name: name.to_owned(),
            path: path.to_owned(),
            type_label: Some(key_type.to_owned()),
            fingerprint: Some(fingerprint.to_owned()),
            sha256: Some(fingerprint.to_owned()),
            file: std::path::PathBuf::from(path),
            state: match minutes {
                Some(minutes) => KeyState::Unlocked {
                    locks_at: Some(now + Duration::from_secs(minutes * 60)),
                },
                None => KeyState::Locked,
            },
            warnings: Vec::new(),
            can_unlock: true,
        };
    let mut ops = key(
        "ops_rsa",
        "RSA 3072",
        "SHA256:Zx0pYv5uTnQ8…a7HcE2",
        "~/.ssh/ops_rsa",
        Some(12),
    );
    ops.warnings
        .push(crate::agent::keys::NO_PASSPHRASE_WARNING.to_owned());
    AgentSnapshot {
        pipe_name: r"\\.\pipe\penssh-agent-dev".to_owned(),
        terminal_pipe_name: r"\\.\pipe\penssh-agent-dev-3f9a0c71d2e4b856".to_owned(),
        status: AgentStatus::Running,
        lock_after: LockAfter::Hour1,
        keys: vec![
            key(
                "servers_ed25519",
                "ED25519",
                "SHA256:q3VtR0hN6l1y…Pz8X9w",
                "~/.ssh/servers_ed25519",
                Some(48),
            ),
            key(
                "storage.ppk",
                "RSA 4096 · PPK v3",
                "SHA256:7bK2mWcE9aQh…Lr41dQ",
                r"D:\keys\storage.ppk",
                None,
            ),
            ops,
        ],
        prompt: None,
        message: None,
        terminal_pipe_stopped: false,
    }
}

/// A passphrase dialog that no terminal waits for.
///
/// @param wrong true after a wrong passphrase.
/// @return the prompt.
pub fn unlock_prompt(wrong: bool) -> UnlockPrompt {
    UnlockPrompt {
        key: "~/.ssh/work_ed25519".to_owned(),
        name: "work_ed25519".to_owned(),
        path: "~/.ssh/work_ed25519".to_owned(),
        type_label: Some("ED25519".to_owned()),
        wrong,
        checking: false,
        profile: None,
    }
}

/// The passphrase dialog before a terminal of web-01 (screens 1.6 and 1.6b).
///
/// @param wrong true after a wrong passphrase (screen 1.6b).
/// @return the prompt.
pub fn terminal_unlock_prompt(wrong: bool) -> UnlockPrompt {
    UnlockPrompt {
        key: "~/.ssh/servers_ed25519".to_owned(),
        name: "servers_ed25519".to_owned(),
        path: "~/.ssh/servers_ed25519".to_owned(),
        type_label: Some("ED25519".to_owned()),
        wrong,
        checking: false,
        profile: Some("web-01".to_owned()),
    }
}

/// A fixture key's details without warnings or a saved passphrase.
///
/// @param name the file name.
/// @param type_label the type chip.
/// @param fingerprint the fingerprint.
/// @param encrypted true for a key with a passphrase.
/// @return the details.
fn fixture_key_info(name: &str, type_label: &str, fingerprint: &str, encrypted: bool) -> KeyInfo {
    KeyInfo {
        name: name.to_owned(),
        type_label: Some(type_label.to_owned()),
        fingerprint: Some(fingerprint.to_owned()),
        encrypted,
        warnings: Vec::new(),
        passphrase_saved: false,
    }
}

/// What the profile dialog shows about a fixture profile's key file (screens 1.2 and 1.2f).
///
/// @param key_file the profile's key file as stored: `~/.ssh/servers_ed25519`.
/// @return the key's details, or None for a file the fixtures do not know.
pub fn key_info(key_file: &str) -> Option<KeyInfo> {
    match key_file {
        "~/.ssh/servers_ed25519" => Some(KeyInfo {
            warnings: vec![crate::agent::keys::LOOSE_ACL_WARNING.to_owned()],
            ..fixture_key_info(
                "servers_ed25519",
                "ED25519",
                "SHA256:q3VtR0hN6l1y…Pz8X9w",
                true,
            )
        }),
        r"D:\keys\storage.ppk" => Some(KeyInfo {
            passphrase_saved: true,
            ..fixture_key_info(
                "storage.ppk",
                "RSA 4096 · PPK v3",
                "SHA256:7bK2mWcE9aQh…Lr41dQ",
                true,
            )
        }),
        "~/.ssh/ops_rsa" => Some(KeyInfo {
            warnings: vec![crate::agent::keys::NO_PASSPHRASE_WARNING.to_owned()],
            ..fixture_key_info("ops_rsa", "RSA 3072", "SHA256:Zx0pYv5uTnQ8…a7HcE2", false)
        }),
        _ => None,
    }
}

/// The state of a fixture transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferState {
    /// Not started yet.
    Waiting,
    /// Sending or receiving.
    Running,
    /// Finished.
    Done,
    /// Stopped with an error.
    Failed,
    /// Waiting for the connection to come back.
    Paused,
}

/// One transfer of the fixture Queue tab (screen 2.1b).
pub struct TransferFixture {
    /// File or folder name.
    pub name: &'static str,
    /// Why it failed, empty otherwise.
    pub note: &'static str,
    /// Bytes in all.
    pub size: u64,
    /// Bytes done.
    pub done: u64,
    /// Bytes per second while running.
    pub speed: u64,
    /// Seconds left while running.
    pub seconds_left: u64,
    /// The state.
    pub state: TransferState,
}

/// Builds the fixture Queue tab: one done, two running, one failed, one waiting.
///
/// @return the transfers in queue order.
pub fn transfers() -> Vec<TransferFixture> {
    vec![
        TransferFixture {
            name: "IMG_20261124_181530.jpg",
            note: "",
            size: 5_347_738,
            done: 5_347_738,
            speed: 0,
            seconds_left: 0,
            state: TransferState::Done,
        },
        TransferFixture {
            name: "IMG_20261124_181611.jpg",
            note: "",
            size: 5_138_022,
            done: 3_288_334,
            speed: 3_355_443,
            seconds_left: 1,
            state: TransferState::Running,
        },
        TransferFixture {
            name: "Holiday/ (37 of 128 files, tar stream)",
            note: "",
            size: 641_728_512,
            done: 198_935_839,
            speed: 11_953_766,
            seconds_left: 37,
            state: TransferState::Running,
        },
        TransferFixture {
            name: "IMG_20261124_181744.jpg",
            note: "Permission denied (uploads/ is read-only)",
            size: 5_557_453,
            done: 666_894,
            speed: 0,
            seconds_left: 0,
            state: TransferState::Failed,
        },
        TransferFixture {
            name: "VID_20261124_183001.mp4",
            note: "",
            size: 222_717_542,
            done: 0,
            speed: 0,
            seconds_left: 0,
            state: TransferState::Waiting,
        },
    ]
}

/// Builds one fixture queue row.
///
/// @param id the row id.
/// @param icon upload, download or edit.
/// @param name the name.
/// @param state the state.
/// @param bytes (done, total).
/// @param speed bytes per second while running.
/// @param status the status text.
/// @return the row.
fn queue_row(
    id: u64,
    icon: RowIcon,
    name: &str,
    state: RowState,
    bytes: (u64, u64),
    speed: u64,
    status: &str,
) -> QueueRow {
    let (done, total) = bytes;
    QueueRow {
        id,
        icon,
        name: name.to_owned(),
        note: String::new(),
        state,
        status: status.to_owned(),
        progress: queue::fraction(
            done,
            total,
            matches!(state, RowState::Done | RowState::Editing),
        ),
        size: queue::format_size(total),
        speed: if speed > 0 {
            queue::format_speed(speed)
        } else {
            String::new()
        },
        buttons: queue::buttons_for(state),
        bytes_done: done,
        bytes_total: total,
        speed_bytes: speed,
        files_done: usize::from(matches!(state, RowState::Done | RowState::Editing)),
        files_total: 1,
        files_known: true,
        waiting_for_connection: false,
    }
}

/// The Queue tab of screen 2.1b (and, paused, of 2.5 and 2.5b): one done, two running, one
/// failed, one waiting.
///
/// @param paused true to show the running rows as paused (the window is disconnected).
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1b(paused: bool) -> (Vec<QueueRow>, QueueSummary) {
    let mut rows = Vec::new();
    for (index, transfer) in transfers().into_iter().enumerate() {
        let id = u64::try_from(index).unwrap_or(0) + 1;
        let mut state = match transfer.state {
            TransferState::Waiting => RowState::Waiting,
            TransferState::Running => RowState::Running,
            TransferState::Done => RowState::Done,
            TransferState::Failed => RowState::Failed,
            TransferState::Paused => RowState::Paused,
        };
        if paused && state == RowState::Running {
            state = RowState::Paused;
        }
        let status = match state {
            RowState::Running => queue::format_time_left(transfer.seconds_left),
            RowState::Done => "Done".to_owned(),
            RowState::Failed => "Failed".to_owned(),
            RowState::Paused => "Paused".to_owned(),
            _ => "Waiting".to_owned(),
        };
        let speed = if state == RowState::Running {
            transfer.speed
        } else {
            0
        };
        let mut row = queue_row(
            id,
            RowIcon::Upload,
            transfer.name,
            state,
            (transfer.done, transfer.size),
            speed,
            &status,
        );
        transfer.note.clone_into(&mut row.note);
        row.waiting_for_connection = paused && state == RowState::Paused;
        if transfer.name.starts_with("Holiday/") {
            row.files_done = 37;
            row.files_total = 128;
        }
        rows.push(row);
    }
    let rate = if paused {
        "38 % · paused"
    } else {
        "38 % · 14.6 MB/s · about 1 min left"
    };
    let summary = QueueSummary {
        counts: "1 of 5 done · 38 of 132 files · 1 failed".to_owned(),
        progress: 0.38,
        rate: rate.to_owned(),
    };
    (rows, summary)
}

/// The Queue tab of screen 2.1f: a file open for editing, a download, selected files sent as
/// one tar stream, a folder being checked and a running download.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1f() -> (Vec<QueueRow>, QueueSummary) {
    let mut edited = queue_row(
        1,
        RowIcon::Edit,
        "config.php",
        RowState::Editing,
        (3_482, 3_482),
        0,
        "Saved 12:47",
    );
    crate::transfer::edit::NOTE.clone_into(&mut edited.note);
    let mut checking = queue_row(
        4,
        RowIcon::Upload,
        "Holiday/ (128 files)",
        RowState::Checking,
        (0, 641_728_512),
        0,
        "Checking…",
    );
    checking.progress = 0.0;
    checking.files_done = 0;
    checking.files_total = 0;
    checking.files_known = false;
    let mut tar_row = queue_row(
        3,
        RowIcon::Upload,
        "412 files (226 of 412, tar stream)",
        RowState::Running,
        (55_538_073, 100_978_688),
        8_598_323,
        "5 s",
    );
    tar_row.files_done = 226;
    tar_row.files_total = 412;
    let rows = vec![
        edited,
        queue_row(
            2,
            RowIcon::Download,
            "invoice-2026-11.pdf",
            RowState::Done,
            (186_368, 186_368),
            0,
            "Done",
        ),
        tar_row,
        checking,
        queue_row(
            5,
            RowIcon::Download,
            "backup-2026-12-08.sql.gz",
            RowState::Running,
            (283_467_841, 1_288_490_189),
            6_396_314,
            "2 min",
        ),
    ];
    let summary = QueueSummary {
        counts: "1 of 4 done · 227 of 414+ files · 1 open for editing".to_owned(),
        progress: 0.21,
        rate: "21 % · 14.3 MB/s · about 3 min left".to_owned(),
    };
    (rows, summary)
}

/// The Queue tab of screen 2.1g: a file that went on from where it stopped, two rows the user
/// paused and one waiting.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1g() -> (Vec<QueueRow>, QueueSummary) {
    let mut resumed = queue_row(
        2,
        RowIcon::Upload,
        "VID_20261124_183001.mp4",
        RowState::Running,
        (104_677_244, 222_717_542),
        10_276_659,
        "11 s",
    );
    "resumed at 64.0 MB".clone_into(&mut resumed.note);
    let mut tar_row = queue_row(
        3,
        RowIcon::Upload,
        "Holiday/ (37 of 128 files, tar stream)",
        RowState::Paused,
        (198_935_839, 641_728_512),
        0,
        "Paused",
    );
    tar_row.files_done = 37;
    tar_row.files_total = 128;
    let mut screenshots = queue_row(
        5,
        RowIcon::Upload,
        "Screenshots/ (42 files)",
        RowState::Waiting,
        (0, 19_293_798),
        0,
        "Waiting",
    );
    screenshots.files_total = 42;
    let rows = vec![
        queue_row(
            1,
            RowIcon::Upload,
            "IMG_20261124_181530.jpg",
            RowState::Done,
            (5_347_738, 5_347_738),
            0,
            "Done",
        ),
        resumed,
        tar_row,
        queue_row(
            4,
            RowIcon::Download,
            "backup-2026-12-08.sql.gz",
            RowState::Paused,
            (283_467_841, 1_288_490_189),
            0,
            "Paused",
        ),
        screenshots,
    ];
    let summary = QueueSummary {
        counts: "1 of 5 done · 38 of 172 files · 2 paused".to_owned(),
        progress: 0.27,
        rate: "27 % · 9.8 MB/s".to_owned(),
    };
    (rows, summary)
}

/// The Queue tab of screen 2.1h: three rows taken back from an earlier run, all paused. Their
/// notes start with "interrupted", which the fixture window's Discard looks for.
///
/// @return the rows and the summary as the mockup shows them.
pub fn queue_2_1h() -> (Vec<QueueRow>, QueueSummary) {
    let mut video = queue_row(
        1,
        RowIcon::Upload,
        "VID_20261124_183001.mp4",
        RowState::Paused,
        (66_815_262, 222_717_542),
        0,
        "Paused",
    );
    "interrupted, 64.0 MB on the server".clone_into(&mut video.note);
    let mut folder = queue_row(
        2,
        RowIcon::Upload,
        "Holiday/ (37 of 128 files)",
        RowState::Paused,
        (198_935_839, 641_728_512),
        0,
        "Paused",
    );
    "interrupted".clone_into(&mut folder.note);
    folder.files_done = 37;
    folder.files_total = 128;
    let mut backup = queue_row(
        3,
        RowIcon::Download,
        "backup-2026-12-08.sql.gz",
        RowState::Paused,
        (283_467_841, 1_288_490_189),
        0,
        "Paused",
    );
    "interrupted, 264 MB on this PC".clone_into(&mut backup.note);
    let summary = QueueSummary {
        counts: "0 of 3 done · 37 of 130 files · 3 paused".to_owned(),
        progress: 0.24,
        rate: "24 %".to_owned(),
    };
    (vec![video, folder, backup], summary)
}

/// The hosts of screen 1.1h whose transfers did not finish last time: a profile with 3 rows and
/// a config host with 1.
///
/// @return the hosts as `journal::left_over` returns them.
pub fn left_over_hosts() -> Vec<crate::transfer::journal::LeftOver> {
    vec![
        crate::transfer::journal::LeftOver {
            host: "profile/web-01".to_owned(),
            title: "web-01".to_owned(),
            rows: 3,
        },
        crate::transfer::journal::LeftOver {
            host: "config/storage".to_owned(),
            title: "storage".to_owned(),
            rows: 1,
        },
    ]
}

/// The file-exists question of screen 2.2: an upload onto an older file, six more clashes.
///
/// @param direction upload (the mockup) or download (the same shape).
/// @return the question.
pub fn file_exists_question(direction: Direction) -> FileExistsQuestion {
    let folder = match direction {
        Direction::Upload => "/var/www/shop/uploads",
        Direction::Download => "D:\\Photos\\2026",
    };
    FileExistsQuestion {
        serial: 1,
        row: 4,
        direction,
        name: "IMG_20261124_181744.jpg".to_owned(),
        folder: folder.to_owned(),
        existing_size: 5_242_880,
        existing_modified: Some(unix_time(2026, 11, 20, 9, 2, 0)),
        incoming_size: 5_557_453,
        incoming_modified: Some(unix_time(2026, 11, 24, 18, 17, 44)),
        incoming_newer: true,
        free_name: "IMG_20261124_181744 (1).jpg".to_owned(),
        others: 6,
        suggested: ClashAnswer::OverwriteIfNewer,
    }
}

/// The "changed on the server" question of screen 2.2b: a save of the opened `config.php`
/// (row 1 of screen 2.1f) after someone changed the file on the server.
///
/// @return the question.
pub fn edit_changed_question() -> EditChangedQuestion {
    EditChangedQuestion {
        serial: 1,
        row: 1,
        name: "config.php".to_owned(),
        folder: "/var/www/shop".to_owned(),
        server: Some(RemoteFacts {
            size: 3_686,
            modified: Some(unix_time(2026, 12, 9, 12, 46, 0)),
        }),
        copy_size: 3_482,
        copy_modified: Some(unix_time(2026, 12, 9, 12, 47, 0)),
        free_name: "config (1).php".to_owned(),
    }
}

/// One line of the fixture Log tab.
pub struct LogFixture {
    /// The time, `12:40:02`.
    pub time: &'static str,
    /// 0 info, 1 warning, 2 error.
    pub level: u8,
    /// The message.
    pub text: &'static str,
}

/// Builds the fixture Log tab of the SFTP window (screen 2.1c).
///
/// @return the log lines, oldest first.
pub fn log_lines() -> Vec<LogFixture> {
    vec![
        LogFixture {
            time: "12:40:02",
            level: 0,
            text: "Connecting to web-01.example.com:22 (via ProxyJump bastion.example.com)",
        },
        LogFixture {
            time: "12:40:03",
            level: 0,
            text: "Host key ED25519 SHA256:q3Vt…X9w matches ~/.ssh/known_hosts",
        },
        LogFixture {
            time: "12:40:03",
            level: 0,
            text: "Authenticated as deploy with key servers_ed25519 (built-in agent)",
        },
        LogFixture {
            time: "12:40:04",
            level: 0,
            text: "SFTP ready, home /home/deploy, tar found on the server",
        },
        LogFixture {
            time: "12:41:10",
            level: 0,
            text: "Upload 3 files to /var/www/shop/uploads",
        },
        LogFixture {
            time: "12:41:12",
            level: 1,
            text: "IMG_20261124_181744.jpg: Permission denied, will not retry",
        },
        LogFixture {
            time: "12:41:15",
            level: 0,
            text: "Upload Holiday/ as a tar stream (128 files, 612 MB)",
        },
    ]
}

/// Builds a camera-style file name such as `IMG_20261124_181502.jpg`.
///
/// @param prefix `IMG` or `VID`.
/// @param time the time the photo was taken, seconds since 1970 UTC.
/// @param extension the file extension without the dot.
/// @return the file name.
fn photo_name(prefix: &str, time: i64, extension: &str) -> String {
    // format_minutes gives "2026-11-24 18:15"; seconds are added separately.
    let stamp = format_minutes(time)
        .replace(['-', ':'], "")
        .replace(' ', "_");
    let seconds = time.rem_euclid(60);
    format!("{prefix}_{stamp}{seconds:02}.{extension}")
}

/// Makes a folder entry.
///
/// @param name the folder name.
/// @param modified the modification time.
/// @return the entry.
fn folder(name: &str, modified: i64) -> Entry {
    Entry::new(name, EntryKind::Folder, 0, Some(modified))
}

/// Makes a file entry.
///
/// @param name the file name.
/// @param size the size in bytes.
/// @param modified the modification time.
/// @return the entry.
fn file(name: &str, size: u64, modified: i64) -> Entry {
    Entry::new(name, EntryKind::File, size, Some(modified))
}

/// A tiny fixed-seed random generator, so the fixtures are the same on every run.
struct Lcg {
    state: u64,
}

impl Lcg {
    /// Starts a generator.
    ///
    /// @param seed the starting value.
    /// @return the generator.
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Gives the next number below a limit.
    ///
    /// @param limit the exclusive upper bound, above 0.
    /// @return a number from 0 to limit - 1.
    fn below_u64(&mut self, limit: u64) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.state >> 33) % limit
    }

    /// Same as `below_u64` for small signed values.
    ///
    /// @param limit the exclusive upper bound, from 1 to u32::MAX.
    /// @return a number from 0 to limit - 1.
    fn below(&mut self, limit: u32) -> i64 {
        i64::from(u32::try_from(self.below_u64(u64::from(limit))).unwrap_or(0))
    }
}

/// The program of the access fixtures: Claude Code, as the mockups show it.
///
/// @param pid the process id.
/// @param started the start time.
/// @param command_line the program's own command line.
/// @return the program.
fn fixture_program(pid: u32, started: &str, command_line: &str) -> ProgramView {
    ProgramView {
        name: "claude.exe".to_owned(),
        path: Some(r"C:\Users\dev\.local\bin\claude.exe".to_owned()),
        signer: Some(Signer::Signed("Anthropic, PBC".to_owned())),
        pid: Some(pid),
        started: Some(started.to_owned()),
        command_line: Some(command_line.to_owned()),
    }
}

/// A profile of the access fixtures.
///
/// @param name the profile name.
/// @param user the user name.
/// @param address `user@host:port`.
/// @return the reference.
fn fixture_profile_ref(name: &str, user: &str, address: &str) -> ProfileRef {
    ProfileRef {
        id: name.to_owned(),
        name: name.to_owned(),
        user: user.to_owned(),
        address: address.to_owned(),
    }
}

/// The key `servers_ed25519` as an access card names it.
///
/// @return the key.
fn fixture_card_key() -> KeyRef {
    KeyRef {
        name: "servers_ed25519".to_owned(),
        file: std::path::PathBuf::from("~/.ssh/servers_ed25519"),
        fingerprint: "SHA256:q3VtR0hN6l1y…Pz8X9w".to_owned(),
        type_label: Some("ED25519".to_owned()),
    }
}

/// Claude Code asks to use web-01 (screens 1.8, 1.8e and 1.8g).
///
/// @param id the card id.
/// @return the card.
pub fn access_card_web_01(id: u64) -> AccessCard {
    AccessCard {
        id,
        kind: CardKind::Access,
        program: fixture_program(4812, "12:31:05", "claude --resume"),
        chain: "ssh.exe ← bash.exe ← claude.exe".to_owned(),
        command: Some("uptime".to_owned()),
        profiles: vec![fixture_profile_ref(
            "web-01",
            "deploy",
            "deploy@web-01.example.com",
        )],
        key: Some(fixture_card_key()),
        needs_passphrase: false,
        needs_password: false,
        password_rejected: false,
        wrong_passphrase: false,
        checking: false,
        requests: 1,
        stopped_waiting: false,
        root: false,
    }
}

/// A second Claude Code session asks to use shop-staging (screen 1.8e).
///
/// @param id the card id.
/// @return the card.
pub fn access_card_shop_staging(id: u64) -> AccessCard {
    AccessCard {
        program: fixture_program(9316, "12:40:52", "claude"),
        command: None,
        profiles: vec![fixture_profile_ref(
            "shop-staging",
            "deploy",
            "deploy@staging.shop.example.com:2222",
        )],
        ..access_card_web_01(id)
    }
}

/// Claude Code asks to log in to db-backup, a password profile with no saved password (screen
/// 1.8c): no key, and a Password field.
///
/// @param id the card id.
/// @return the card.
pub fn access_card_db_backup(id: u64) -> AccessCard {
    AccessCard {
        command: Some("ls /backups".to_owned()),
        profiles: vec![fixture_profile_ref(
            "db-backup",
            "backup",
            "backup@10.0.4.17",
        )],
        key: None,
        needs_password: true,
        ..access_card_web_01(id)
    }
}

/// Claude Code is allowed to use db-backup, but the server did not accept the password it got
/// (screen 1.8f): only the password prompt, with the red line.
///
/// @param id the card id.
/// @return the card.
pub fn password_card_db_backup(id: u64) -> AccessCard {
    AccessCard {
        kind: CardKind::Password,
        needs_password: false,
        password_rejected: true,
        ..access_card_db_backup(id)
    }
}

/// An unsigned program whose parent has ended asks to use storage, whose key is locked and whose
/// user is root (screen 1.8b).
///
/// @param id the card id.
/// @return the card.
pub fn access_card_storage(id: u64) -> AccessCard {
    AccessCard {
        id,
        kind: CardKind::Access,
        program: ProgramView {
            name: "bash.exe".to_owned(),
            path: Some(r"C:\Program Files\Git\usr\bin\bash.exe".to_owned()),
            signer: Some(Signer::NotSigned),
            pid: Some(4812),
            started: Some("12:31:05".to_owned()),
            command_line: Some(r#"bash -c "ssh storage df -h""#.to_owned()),
        },
        chain: "ssh.exe ← bash.exe ← (ended)".to_owned(),
        command: None,
        profiles: vec![fixture_profile_ref(
            "storage",
            "root",
            "root@storage.example.net",
        )],
        key: Some(KeyRef {
            name: "storage.ppk".to_owned(),
            file: std::path::PathBuf::from(r"D:\keys\storage.ppk"),
            fingerprint: "SHA256:7bK2mWcE9aQh…Lr41dQ".to_owned(),
            type_label: Some("RSA 4096".to_owned()),
        }),
        needs_passphrase: true,
        needs_password: false,
        password_rejected: false,
        wrong_passphrase: false,
        checking: false,
        requests: 1,
        stopped_waiting: false,
        root: true,
    }
}

/// Claude Code is allowed already, but the key of web-01 is locked (screen 1.8d). The key is
/// shown as one PenSSH keeps itself: a key without a file.
///
/// @param id the card id.
/// @return the card.
pub fn unlock_card_web_01(id: u64) -> AccessCard {
    let mut key = fixture_card_key();
    key.file = std::path::PathBuf::new();
    AccessCard {
        kind: CardKind::Unlock,
        key: Some(key),
        needs_passphrase: false,
        ..access_card_web_01(id)
    }
}

/// Claude Code's ssh meets a host key (screens 1.11 and 1.11b).
///
/// @param id the dialog id.
/// @param changed true for a saved key that differs (screen 1.11b).
/// @return the dialog.
pub fn host_key_card(id: u64, changed: bool) -> HostKeyCard {
    let saved = "SHA256:q3VtR0hN6l1yW8cKsB2fJ5eD0aTgUu4oMiPz8X9w";
    let other = "SHA256:H7nLw2QeR9sTzY0vXc3bK8pMaJ1uGd6fE4iO5lNq";
    HostKeyCard {
        id,
        host: "web-01.example.com".to_owned(),
        port: 22,
        key_type: "ED25519".to_owned(),
        fingerprint: if changed { other } else { saved }.to_owned(),
        changed,
        saved_fingerprint: changed.then(|| saved.to_owned()),
        program: "claude.exe".to_owned(),
        chain: "ssh.exe ← bash.exe ← claude.exe".to_owned(),
        stopped_waiting: false,
        requests: 1,
    }
}

/// The Program access log of screen 1.9, newest first.
///
/// @return the lines.
pub fn program_access_log() -> Vec<LogLine> {
    let line = |time: &str, program: &str, profile: &str, what: &str, result: &str| LogLine {
        time: time.to_owned(),
        program: program.to_owned(),
        profile: profile.to_owned(),
        what: what.to_owned(),
        result: result.to_owned(),
    };
    vec![
        line(
            "12:44:31",
            "claude.exe",
            "web-01",
            "key servers_ed25519",
            "used, allowed until 13:41",
        ),
        line("12:42:10", "codex.exe", "db-backup", "password", "denied"),
        line(
            "12:41:55",
            "claude.exe",
            "web-01",
            "key servers_ed25519",
            "allowed for 1 hour",
        ),
        line(
            "12:41:40",
            "claude.exe",
            "web-01",
            "host key of web-01.example.com:22",
            "trusted",
        ),
        line(
            "12:30:02",
            "node.exe",
            "storage",
            "key storage.ppk",
            "no answer",
        ),
    ]
}

/// The grant of screen 1.9: Claude Code may use web-01 until 13:41.
///
/// @return the grant.
pub fn grant_web_01() -> GrantView {
    GrantView {
        program: "claude.exe".to_owned(),
        program_path: Some(r"C:\Users\dev\.local\bin\claude.exe".to_owned()),
        profile: "web-01".to_owned(),
        until: Some("13:41".to_owned()),
        once: false,
    }
}

#[cfg(test)]
mod tests {
    use super::{LOCAL_ENTRY_COUNT, local_listing, remote_listing};

    #[test]
    fn local_listing_matches_the_mockup() {
        let entries = local_listing();
        assert_eq!(entries.len(), LOCAL_ENTRY_COUNT);
        let first: Vec<&str> = entries
            .iter()
            .take(4)
            .map(|item| item.name.as_str())
            .collect();
        assert_eq!(
            first,
            [
                "Holiday",
                "Screenshots",
                "IMG_20261124_181502.jpg",
                "IMG_20261124_181530.jpg"
            ]
        );
    }

    #[test]
    fn remote_listing_has_twelve_entries() {
        assert_eq!(remote_listing().len(), 12);
    }

    #[test]
    fn remote_entries_have_the_rights_of_mockup_2_11() {
        let entries = remote_listing();
        let shown: Vec<(&str, String, String)> = entries
            .iter()
            .take(8)
            .map(|entry| {
                (
                    entry.name.as_str(),
                    entry.permissions_text(),
                    entry.owner_text(),
                )
            })
            .collect();
        let expected = [
            ("html", "rwxr-xr-x", "deploy"),
            ("logs", "rwxr-x---", "deploy"),
            ("uploads", "rwxrwxr-x", "www-data"),
            ("current", "rwxrwxrwx", "deploy"),
            (".env", "rw-------", "deploy"),
            ("composer.json", "rw-r--r--", "deploy"),
            ("index.php", "rw-r--r--", "deploy"),
            ("robots.txt", "rw-r--r--", "root"),
        ];
        let expected: Vec<(&str, String, String)> = expected
            .iter()
            .map(|(name, mode, owner)| (*name, (*mode).to_owned(), (*owner).to_owned()))
            .collect();
        assert_eq!(shown, expected);
        let index = entries.iter().find(|entry| entry.name == "index.php");
        assert_eq!(
            index.map(crate::entry::Entry::rights_tooltip).as_deref(),
            Some("Owner deploy (1000) · group www-data (33) · 0644")
        );
        // Every fixture remote entry has its columns filled, in other folders too.
        let uploads = super::remote_folder(&["var", "www", "shop", "uploads"]).unwrap_or_default();
        assert!(!uploads.is_empty());
        assert!(
            uploads
                .iter()
                .all(|entry| entry.permissions.is_some() && entry.owner.is_some())
        );
    }
}
