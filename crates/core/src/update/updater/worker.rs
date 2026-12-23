//! The thread "penssh-update": the daily check, and the check, download and install that the user
//! asks for, one at a time.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::shared::{Shared, Ticket};
use super::{FailedStep, UpdateState};
use crate::other_programs::control::{ANSWER_TIME, ControlAnswer, ControlRequest, ask_blocking};
use crate::update::UpdatePlaces;
use crate::update::http::{Client, HttpError, Watch};
use crate::update::release::{CheckError, LatestRelease, Release, Version};
use crate::update::restart::RestartPlan;
use crate::update::swap::replace;
use crate::update::verify::{VerifiedZip, verify};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Work {
    Check,
    Download,
    Install,
    Save,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Job {
    pub ticket: Ticket,
    pub work: Work,
}

impl Job {
    pub fn save() -> Job {
        Job {
            ticket: 0,
            work: Work::Save,
        }
    }
}

pub(super) trait Outside {
    fn unix_time(&self) -> i64;
    fn check(&self, own: Version, watch: &mut Watch<'_>) -> Result<LatestRelease, CheckError>;
    fn download(&self, release: &Release, watch: &mut Watch<'_>) -> Result<Vec<u8>, HttpError>;
    fn own_pipe_answers(&self) -> bool;
}

pub(super) struct GitHub {
    pub pipe: String,
}

impl Outside for GitHub {
    fn unix_time(&self) -> i64 {
        crate::time::now_unix()
    }

    fn check(&self, own: Version, watch: &mut Watch<'_>) -> Result<LatestRelease, CheckError> {
        crate::update::check(&Client::new()?, own, watch)
    }

    fn download(&self, release: &Release, watch: &mut Watch<'_>) -> Result<Vec<u8>, HttpError> {
        Client::new()?.download(release, watch)
    }

    fn own_pipe_answers(&self) -> bool {
        matches!(
            ask_blocking(&self.pipe, &ControlRequest::Status, ANSWER_TIME),
            Ok(ControlAnswer::Status(status)) if status.pid == std::process::id()
        )
    }
}

pub(super) struct Worker {
    shared: Arc<Shared>,
    places: UpdatePlaces,
    own: Version,
    outside: Box<dyn Outside + Send>,
    zip: Option<VerifiedZip>,
}

struct TellsOfDeath(Arc<Shared>);

impl Drop for TellsOfDeath {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.thread_has_died();
        }
    }
}

impl Worker {
    pub fn new(
        shared: Arc<Shared>,
        places: UpdatePlaces,
        own: Version,
        outside: Box<dyn Outside + Send>,
    ) -> Worker {
        Worker {
            shared,
            places,
            own,
            outside,
            zip: None,
        }
    }

    pub fn run(mut self, jobs: &Receiver<Job>, first_look: Duration, look_every: Duration) {
        let _tells_of_death = TellsOfDeath(self.shared.clone());
        let mut next_look = Instant::now() + first_look;
        loop {
            let wait = next_look.saturating_duration_since(Instant::now());
            match jobs.recv_timeout(wait) {
                Ok(job) => self.handle(job),
                Err(RecvTimeoutError::Timeout) => {
                    self.look();
                    next_look = Instant::now() + look_every;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    pub fn look(&self) {
        if let Some(ticket) = self.shared.due_daily_check(self.outside.unix_time())
            && let Ok(latest) = self.ask(ticket, true)
        {
            self.note(&latest);
            self.shared.rest(ticket);
        }
    }

    pub fn handle(&mut self, job: Job) {
        self.shared.save_changes();
        if !self.shared.is_wanted(job.ticket) {
            return;
        }
        match job.work {
            Work::Check => self.check(job.ticket),
            Work::Download => self.download(job.ticket),
            Work::Install => self.install(job.ticket),
            Work::Save => {}
        }
    }

    fn ask(&self, ticket: Ticket, daily: bool) -> Result<LatestRelease, CheckError> {
        self.shared.note_try(self.outside.unix_time());
        self.outside.check(self.own, &mut |_| {
            self.shared.save_changes();
            let wanted = self.shared.is_wanted(ticket);
            go_on_if(wanted && (!daily || self.shared.daily_check_is_on()))
        })
    }

    fn note(&self, latest: &LatestRelease) {
        self.shared.note_answer(self.outside.unix_time(), latest);
    }

    fn check(&self, ticket: Ticket) {
        match self.ask(ticket, false) {
            Ok(latest) => {
                self.note(&latest);
                self.shared.rest(ticket);
            }
            Err(error) => self.check_failed(ticket, &error),
        }
    }

    fn check_failed(&self, ticket: Ticket, error: &CheckError) {
        if *error == CheckError::Http(HttpError::Cancelled) {
            return;
        }
        let version = match error {
            CheckError::CannotInstall { version, .. } => Some(*version),
            _ => None,
        };
        self.shared
            .fail(ticket, FailedStep::Check, version, error.to_string());
    }

    fn download(&mut self, ticket: Ticket) {
        let release = match self.ask(ticket, false) {
            Ok(latest) => {
                self.note(&latest);
                match latest {
                    LatestRelease::Newer(release) => release,
                    LatestRelease::NothingNewer => return self.shared.rest(ticket),
                }
            }
            Err(error) => return self.check_failed(ticket, &error),
        };
        let version = release.version();
        let show_received = |received| {
            self.shared.show(
                ticket,
                UpdateState::Downloading {
                    version,
                    received,
                    size: release.size(),
                },
            );
        };
        show_received(0);
        let downloaded = self.outside.download(&release, &mut |received| {
            self.shared.save_changes();
            show_received(received);
            go_on_if(self.shared.is_wanted(ticket))
        });
        let failed = |reason: String| {
            self.shared
                .fail(ticket, FailedStep::Download, Some(version), reason);
        };
        let bytes = match downloaded {
            Ok(bytes) => bytes,
            Err(HttpError::Cancelled) => return,
            Err(error) => return failed(error.to_string()),
        };
        self.shared.show(ticket, UpdateState::Verifying { version });
        match verify(&release, bytes) {
            Ok(zip) => {
                if self.shared.show_ready(ticket, version) {
                    self.zip = Some(zip);
                }
            }
            Err(error) => failed(error.to_string()),
        }
    }

    fn install(&self, ticket: Ticket) {
        let Some(zip) = &self.zip else {
            return self.shared.rest(ticket);
        };
        let pipe_answers = || self.outside.own_pipe_answers();
        match replace(&self.places, zip, self.own, &pipe_answers) {
            Ok(pending) => self.shared.show_installed(
                ticket,
                RestartPlan {
                    places: self.places.clone(),
                    pending,
                },
            ),
            Err(error) => self.shared.fail(
                ticket,
                FailedStep::Install,
                Some(zip.version()),
                error.to_string(),
            ),
        }
    }
}

fn go_on_if(wanted: bool) -> ControlFlow<()> {
    if wanted {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(())
    }
}
