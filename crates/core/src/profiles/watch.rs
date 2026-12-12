//! Watches the profile store and `~/.ssh/config` (with the files it includes) for changes made
//! outside PenSSH. A thread checks the files' modified times about once a second, reads and
//! parses a changed file there, hands the result over and calls the redraw hook. While the
//! files stay the same nothing is sent and nothing is redrawn, so an idle app stays asleep.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime};

use super::ssh_config::{ConfigFiles, SshConfig};
use super::store::{KeySources, ProfileRead, modified_time};

/// How often the watcher checks the files.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// Called after a change was handed over, from the watcher thread: redraws the window.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

/// The profile file to watch.
#[derive(Debug, Clone)]
pub struct ProfilesToWatch {
    /// `profiles.toml`.
    pub path: PathBuf,
    /// Its modified time when the store last read or wrote it.
    pub seen: Option<SystemTime>,
    /// Where migrated profiles find their key file, for parsing.
    pub sources: KeySources,
}

/// The ssh config to watch.
#[derive(Debug, Clone)]
pub struct ConfigToWatch {
    /// `~/.ssh/config`.
    pub path: PathBuf,
    /// `~/.ssh`, where relative `Include` paths start.
    pub ssh_dir: PathBuf,
    /// The user folder, for `~`.
    pub home: Option<PathBuf>,
    /// The files of the config read last, with their modified times then.
    pub files: ConfigFiles,
}

/// A file that changed, read and parsed on the watcher thread.
#[derive(Debug)]
pub enum FileChange {
    /// The profile file changed (or appeared, or went away); take it with
    /// [`super::store::ProfileStore::take_read`].
    Profiles(ProfileRead),
    /// The ssh config or a file it includes changed: the config read again.
    Config(SshConfig),
}

/// The handle of the watcher thread. Dropping it stops the thread.
pub struct FileWatcher {
    /// The changes found and not taken yet.
    changes: Receiver<FileChange>,
    /// Dropped with the handle, which ends the thread's wait.
    _stop: Sender<()>,
}

impl FileWatcher {
    /// A watcher that watches nothing (fixtures, tests).
    ///
    /// @return the watcher.
    pub fn none() -> FileWatcher {
        let (_, changes) = mpsc::channel();
        let (stop, _) = mpsc::channel();
        FileWatcher {
            changes,
            _stop: stop,
        }
    }

    /// Starts the watcher thread.
    ///
    /// @param profiles the profile file, or None.
    /// @param config the ssh config, or None.
    /// @param interval how often to check: [`CHECK_INTERVAL`] (tests use less).
    /// @param notify called once after each check that found a change.
    /// @return the handle; a thread that cannot start watches nothing.
    pub fn start(
        profiles: Option<ProfilesToWatch>,
        config: Option<ConfigToWatch>,
        interval: Duration,
        notify: Notify,
    ) -> FileWatcher {
        let (sender, changes) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let watch = Watch {
            profiles,
            config,
            sender,
            notify,
        };
        let started = std::thread::Builder::new()
            .name("penssh-file-watch".to_owned())
            .spawn(move || watch.run(&stopped, interval));
        // Without the thread nothing is watched; the window keeps what it read at the start.
        drop(started);
        FileWatcher {
            changes,
            _stop: stop,
        }
    }

    /// Takes the changes found since the last call.
    ///
    /// @return the changes, oldest first; empty when nothing changed.
    pub fn take(&self) -> Vec<FileChange> {
        self.changes.try_iter().collect()
    }
}

/// What the watcher thread watches and where it sends what it finds.
struct Watch {
    profiles: Option<ProfilesToWatch>,
    config: Option<ConfigToWatch>,
    sender: Sender<FileChange>,
    notify: Notify,
}

impl Watch {
    /// Checks the files every interval until the handle is dropped.
    ///
    /// @param stopped ends the wait when the handle is dropped.
    /// @param interval the time between checks.
    fn run(mut self, stopped: &Receiver<()>, interval: Duration) {
        loop {
            match stopped.recv_timeout(interval) {
                Err(RecvTimeoutError::Timeout) => {}
                Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
            }
            let Some(found) = self.check() else {
                // The handle was dropped.
                return;
            };
            if found {
                (self.notify)();
            }
        }
    }

    /// Checks each file once and sends what changed.
    ///
    /// @return Some(true) when a change was sent, Some(false) when nothing changed, None when
    ///   the handle is gone.
    fn check(&mut self) -> Option<bool> {
        let mut found = false;
        if let Some(profiles) = self.profiles.as_mut()
            && modified_time(&profiles.path) != profiles.seen
        {
            let read = ProfileRead::read(&profiles.path, &profiles.sources);
            profiles.seen = read.seen();
            self.sender.send(FileChange::Profiles(read)).ok()?;
            found = true;
        }
        if let Some(config) = self.config.as_mut()
            && config.files.changed()
        {
            let fresh = SshConfig::load(&config.path, &config.ssh_dir, config.home.as_deref());
            config.files = fresh.files();
            self.sender.send(FileChange::Config(fresh)).ok()?;
            found = true;
        }
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use super::*;
    use crate::profiles::store::ProfileStore;

    /// A fresh folder under the system temp folder, removed when dropped.
    struct TempFolder(PathBuf);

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

    /// Writes a file and gives it a modified time, so a change never hides behind the clock's
    /// resolution.
    fn write(path: &std::path::Path, text: &str, seconds: u64) {
        std::fs::write(path, text).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + seconds))
            .unwrap();
    }

    /// Waits until a condition holds, at most two seconds.
    fn wait_for(condition: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if condition() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        condition()
    }

    /// A watcher of a profile file and a config with one include, and its notify count.
    fn watched(folder: &TempFolder) -> (FileWatcher, Arc<AtomicUsize>) {
        let profiles = folder.0.join("profiles.toml");
        let config = folder.0.join("config");
        let included = folder.0.join("work.conf");
        write(&profiles, "", 1);
        write(
            &config,
            "Include work.conf\nHost web\n  HostName web.example.com\n",
            1,
        );
        write(&included, "Host db\n", 1);
        let loaded = SshConfig::load(&config, &folder.0, None);
        assert_eq!(loaded.hosts.len(), 2);
        let notified = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&notified);
        let watcher = FileWatcher::start(
            Some(ProfilesToWatch {
                path: profiles.clone(),
                seen: modified_time(&profiles),
                sources: KeySources::default(),
            }),
            Some(ConfigToWatch {
                path: config,
                ssh_dir: folder.0.clone(),
                home: None,
                files: loaded.files(),
            }),
            Duration::from_millis(10),
            Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        );
        (watcher, notified)
    }

    #[test]
    fn files_that_stay_the_same_send_nothing_and_wake_nobody() {
        let folder = TempFolder::new("watch-idle");
        let (watcher, notified) = watched(&folder);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(notified.load(Ordering::SeqCst), 0);
        assert!(watcher.take().is_empty());
    }

    #[test]
    fn a_changed_include_reads_the_config_again_and_notifies_once() {
        let folder = TempFolder::new("watch-config");
        let (watcher, notified) = watched(&folder);
        write(&folder.0.join("work.conf"), "Host db\nHost cache\n", 2);
        assert!(wait_for(|| notified.load(Ordering::SeqCst) > 0));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(notified.load(Ordering::SeqCst), 1);
        let changes = watcher.take();
        assert_eq!(changes.len(), 1);
        let Some(FileChange::Config(config)) = changes.first() else {
            panic!("a config change");
        };
        let names: Vec<&str> = config.hosts.iter().map(|host| host.name.as_str()).collect();
        assert_eq!(names, ["db", "cache", "web"]);
        assert!(watcher.take().is_empty());
    }

    #[test]
    fn a_changed_profile_file_is_read_on_the_thread_and_notifies_once() {
        let folder = TempFolder::new("watch-profiles");
        let (watcher, notified) = watched(&folder);
        let path = folder.0.join("profiles.toml");
        // The window's store read the file before it changed.
        let mut store = ProfileStore::open(path.clone(), KeySources::default());
        assert!(store.load_error().is_none());
        write(&path, "this is not toml [", 3);
        assert!(wait_for(|| notified.load(Ordering::SeqCst) > 0));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(notified.load(Ordering::SeqCst), 1);
        let mut changes = watcher.take();
        assert_eq!(changes.len(), 1);
        let Some(FileChange::Profiles(read)) = changes.pop() else {
            panic!("a profile change");
        };
        // The store takes the read once: its error shows, the same read again changes nothing.
        assert!(store.take_read(read.clone()));
        assert!(store.load_error().is_some());
        assert!(!store.take_read(read));
    }
}
