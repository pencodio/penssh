//! The app's handle on the updater (docs/spec.md, Milestone 19, "Core API for the UI"): what the
//! Updates dialog and the banners show, and the commands behind their buttons. The work is done on
//! the thread "penssh-update" in `updater/worker.rs`; what both share is in `updater/shared.rs`.

mod shared;
mod worker;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use super::UpdatePlaces;
use super::pending::{CleanUp, Start, StartBanner, at_start};
use super::release::Version;
use super::restart::RestartPlan;
use super::swap::StuckFile;
use crate::agent::Notify;
use crate::other_programs::process_exit::{ExitWait, ProcessExit};
use shared::{Files, Shared};
use worker::{GitHub, Job, Outside, Worker};

const FIRST_LOOK: Duration = Duration::from_secs(10);
// Less than the hour of the spec, so a check is not late by up to an hour.
const LOOK_EVERY: Duration = Duration::from_secs(10 * 60);

// Only the release zip has this file, so a PenSSH built from source never replaces itself.
const FILE_OF_THE_ZIP: &str = "THIRD-PARTY-NOTICES.html";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateCommand {
    /// Asks GitHub at once. A zip that is ready to install stays, and is shown instead.
    Check,
    /// Asks GitHub again, then downloads and checks the zip.
    Download,
    /// Ends a check or a download; the state is at once what it was before.
    Cancel,
    /// Replaces the files. Ask about open SFTP windows first.
    Install,
    SetDaily(bool),
    HideBanner,
    HideStuck,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// "Updates are not available in this build."
    ThisBuild,
    /// "This PenSSH was not installed from the release zip, so it cannot update itself."
    NotFromZip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    NotAvailable(Unavailable),
    /// Nothing was checked since the start: send [`UpdateCommand::Check`] when the dialog opens.
    Idle,
    Checking,
    NothingNewer,
    Newer {
        version: Version,
        size: u64,
    },
    Downloading {
        version: Version,
        received: u64,
        size: u64,
    },
    Verifying {
        version: Version,
    },
    Ready {
        version: Version,
    },
    Installing {
        version: Version,
    },
    Installed(RestartPlan),
    Failed(UpdateFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailedStep {
    Check,
    Download,
    Install,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateFailure {
    pub step: FailedStep,
    /// The version whose release page helps; None when no newer one is known.
    pub version: Option<Version>,
    pub reason: String,
}

impl UpdateFailure {
    pub fn title(&self) -> String {
        match (self.step, self.version) {
            (FailedStep::Download | FailedStep::Install, Some(version)) => {
                format!("PenSSH {version} was not installed.")
            }
            _ => "Could not check for updates.".to_owned(),
        }
    }

    /// The command of Try again.
    pub fn retry(&self) -> UpdateCommand {
        match self.step {
            FailedStep::Check => UpdateCommand::Check,
            FailedStep::Download => UpdateCommand::Download,
            FailedStep::Install => UpdateCommand::Install,
        }
    }
}

/// The one banner that shows, by priority: ready to install, how the last update ended, available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateBanner {
    Ready(Version),
    LastUpdate(StartBanner),
    Available(Version),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateView {
    /// The running version: "0.7.0".
    pub own: String,
    pub state: UpdateState,
    /// The newer version the last good check found, also when its banner is hidden.
    pub newest: Option<Version>,
    /// The last good check, in seconds since 1970-01-01 UTC.
    pub last_check: Option<i64>,
    pub daily_check: bool,
    /// Why the switch could not be saved; it holds until PenSSH quits.
    pub daily_check_error: Option<String>,
    pub banner: Option<UpdateBanner>,
    /// Files that could not be put back at this start, one sentence each: part of the banner
    /// [`UpdateBanner::LastUpdate`], or a banner of their own when another one or none shows.
    pub stuck: Vec<String>,
}

impl UpdateView {
    pub fn not_available(reason: Unavailable) -> UpdateView {
        UpdateView {
            own: crate::VERSION.to_owned(),
            state: UpdateState::NotAvailable(reason),
            newest: None,
            last_check: None,
            daily_check: false,
            daily_check_error: None,
            banner: None,
            stuck: Vec::new(),
        }
    }
}

/// What the start found about the last update.
#[derive(Default)]
pub struct FoundAtStart {
    places: Option<UpdatePlaces>,
    start: Start,
}

/// Puts files back when the last update did not go through. Call it after the check for a running
/// PenSSH and before the window: the copy of the command is made from these files.
pub fn look_at_start() -> FoundAtStart {
    let places = UpdatePlaces::from_environment();
    let start = match (&places, Version::own()) {
        (Some(places), Some(own)) => at_start(places, own),
        _ => Start::default(),
    };
    FoundAtStart { places, start }
}

pub struct Updater {
    link: Link,
}

enum Link {
    Live(Live),
    Fixed {
        view: Box<UpdateView>,
        sent: Vec<UpdateCommand>,
    },
}

struct Live {
    shared: Arc<Shared>,
    jobs: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

struct Setup {
    places: UpdatePlaces,
    settings: Option<PathBuf>,
    own: Version,
    outside: Box<dyn Outside + Send>,
    first_look: Duration,
    look_every: Duration,
}

impl Updater {
    /// Starts the update thread, unless updates are not available, and the clean-up after the last
    /// update.
    pub fn start(found: FoundAtStart, notify: Notify) -> Updater {
        let FoundAtStart { places, start } = found;
        let (Some(places), Some(own)) = (places, Version::own()) else {
            return Updater::fixed(UpdateView::not_available(Unavailable::ThisBuild));
        };
        Updater::start_with(
            Setup {
                places,
                settings: crate::paths::settings_file(),
                own,
                outside: Box::new(GitHub {
                    pipe: crate::pipe_names::control_pipe(),
                }),
                first_look: FIRST_LOOK,
                look_every: LOOK_EVERY,
            },
            start,
            notify,
        )
    }

    fn start_with(setup: Setup, start: Start, notify: Notify) -> Updater {
        let stuck = start.stuck.iter().map(StuckFile::to_string).collect();
        if let Some(clean_up) = start.clean_up {
            clean_up_later(clean_up);
        }
        let files = Files {
            check: setup.places.check.clone(),
            settings: setup.settings,
        };
        if !setup.places.app_dir().join(FILE_OF_THE_ZIP).is_file() {
            let shared = Shared::not_available(setup.own, files, start.banner, stuck, notify);
            return Updater::live(Arc::new(shared), None, None);
        }
        let shared = Arc::new(Shared::new(setup.own, files, start.banner, stuck, notify));
        let (jobs, received) = mpsc::channel();
        let worker = Worker::new(shared.clone(), setup.places, setup.own, setup.outside);
        let started = std::thread::Builder::new()
            .name("penssh-update".to_owned())
            .spawn(move || worker.run(&received, setup.first_look, setup.look_every));
        match started {
            Ok(thread) => Updater::live(shared, Some(jobs), Some(thread)),
            Err(_) => Updater::fixed(UpdateView::not_available(Unavailable::ThisBuild)),
        }
    }

    fn live(
        shared: Arc<Shared>,
        jobs: Option<Sender<Job>>,
        thread: Option<JoinHandle<()>>,
    ) -> Updater {
        Updater {
            link: Link::Live(Live {
                shared,
                jobs,
                thread,
            }),
        }
    }

    /// A handle that shows a fixed state and keeps the commands it gets: no thread, no request.
    pub fn fixed(view: UpdateView) -> Updater {
        Updater {
            link: Link::Fixed {
                view: Box::new(view),
                sent: Vec::new(),
            },
        }
    }

    pub fn view(&self) -> UpdateView {
        match &self.link {
            Link::Live(live) => live.shared.view(),
            Link::Fixed { view, .. } => view.as_ref().clone(),
        }
    }

    /// Never waits. A command that does not fit the state does nothing.
    pub fn send(&mut self, command: UpdateCommand) {
        match &mut self.link {
            Link::Live(live) => {
                let Some(job) = live.shared.accept(command) else {
                    return;
                };
                let arrived = live
                    .jobs
                    .as_ref()
                    .is_some_and(|jobs| jobs.send(job).is_ok());
                if !arrived {
                    live.shared.thread_has_died();
                }
            }
            Link::Fixed { sent, .. } => sent.push(command),
        }
    }

    /// The commands a fixed handle got (UI tests).
    pub fn sent(&self) -> &[UpdateCommand] {
        match &self.link {
            Link::Live(_) => &[],
            Link::Fixed { sent, .. } => sent,
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.shared.close();
        self.jobs = None;
        self.shared.save_changes();
        if self.shared.is_installing()
            && let Some(thread) = self.thread.take()
        {
            // A panic on the thread has nothing left to wait for.
            let _ = thread.join();
        }
    }
}

fn clean_up_later(clean_up: CleanUp) {
    // Without the thread, or when PenSSH quits first, the next start cleans up.
    let _ = std::thread::Builder::new()
        .name("penssh-update-clean-up".to_owned())
        .spawn(move || {
            if watcher_has_ended(clean_up.watcher_pid()) {
                clean_up.run();
            }
        });
}

// Waits for the PenSSH that watches this one: it may still need the old files.
//
// @return false when it runs but cannot be waited for.
fn watcher_has_ended(pid: u32) -> bool {
    const NO_SUCH_PROCESS: i32 = 87;
    if pid == std::process::id() {
        return true;
    }
    match ProcessExit::try_open(pid) {
        Ok(process) => process.wait(),
        Err(error) => error.raw_os_error() == Some(NO_SUCH_PROCESS),
    }
}

#[cfg(test)]
mod tests;
