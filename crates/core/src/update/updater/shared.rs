//! What the update thread and the UI share: the state, which command may follow which, and the
//! only place that writes `check.json` while PenSSH runs.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::worker::{Job, Work};
use super::{FailedStep, Unavailable, UpdateBanner, UpdateCommand, UpdateFailure, UpdateState};
use super::{StartBanner, UpdateView};
use crate::agent::Notify;
use crate::update::release::{LatestRelease, Release, Version};
use crate::update::restart::RestartPlan;
use crate::update::state::CheckState;

pub(super) struct Files {
    pub check: PathBuf,
    pub settings: Option<PathBuf>,
}

pub(super) struct Shared {
    own: Version,
    files: Files,
    facts: Mutex<Facts>,
    // Held while the files are written, so an older state never lands on a newer one.
    saving: Mutex<()>,
    closing: AtomicBool,
    notify: Notify,
}

// Every command that starts or ends work takes the next number; work with an older one is not
// wanted any more.
pub(super) type Ticket = u64;

struct Facts {
    state: UpdateState,
    ticket: Ticket,
    found_since_start: Option<LatestRelease>,
    ready_zip: Option<Version>,
    check: CheckState,
    check_unsaved: bool,
    daily_check: bool,
    daily_check_unsaved: bool,
    daily_check_error: Option<String>,
    last_update: Option<StartBanner>,
    stuck: Vec<String>,
}

impl Facts {
    fn found_release(&self) -> Option<&Release> {
        match &self.found_since_start {
            Some(LatestRelease::Newer(release)) => Some(release),
            _ => None,
        }
    }

    fn resting_state(&self) -> UpdateState {
        if let Some(version) = self.ready_zip {
            return UpdateState::Ready { version };
        }
        match &self.found_since_start {
            Some(LatestRelease::Newer(release)) => UpdateState::Newer {
                version: release.version(),
                size: release.size(),
            },
            Some(LatestRelease::NothingNewer) => UpdateState::NothingNewer,
            None => UpdateState::Idle,
        }
    }

    fn banner(&self, own: Version) -> Option<UpdateBanner> {
        let not_hidden = |version: &Version| self.check.hidden != Some(*version);
        if let Some(version) = self.ready_zip.filter(not_hidden) {
            return Some(UpdateBanner::Ready(version));
        }
        if let Some(last_update) = &self.last_update {
            return Some(UpdateBanner::LastUpdate(last_update.clone()));
        }
        self.check.banner_version(own).map(UpdateBanner::Available)
    }

    fn begin(&mut self, state: UpdateState, work: Work) -> Option<Job> {
        self.ticket += 1;
        self.state = state;
        Some(Job {
            ticket: self.ticket,
            work,
        })
    }

    fn is_free(&self) -> bool {
        matches!(
            self.state,
            UpdateState::Idle
                | UpdateState::NothingNewer
                | UpdateState::Newer { .. }
                | UpdateState::Ready { .. }
                | UpdateState::Failed(_)
        )
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub fn new(
        own: Version,
        files: Files,
        last_update: Option<StartBanner>,
        stuck: Vec<String>,
        notify: Notify,
    ) -> Shared {
        let check = CheckState::read(&files.check);
        // Without APPDATA nobody can say that the daily check is wanted.
        let daily_check = files
            .settings
            .as_deref()
            .is_some_and(crate::settings::read_daily_check);
        Shared {
            own,
            files,
            facts: Mutex::new(Facts {
                state: UpdateState::Idle,
                ticket: 0,
                found_since_start: None,
                ready_zip: None,
                check,
                check_unsaved: false,
                daily_check,
                daily_check_unsaved: false,
                daily_check_error: None,
                last_update,
                stuck,
            }),
            saving: Mutex::new(()),
            closing: AtomicBool::new(false),
            notify,
        }
    }

    pub fn not_available(
        own: Version,
        files: Files,
        last_update: Option<StartBanner>,
        stuck: Vec<String>,
        notify: Notify,
    ) -> Shared {
        let shared = Shared::new(own, files, last_update, stuck, notify);
        {
            let mut facts = lock(&shared.facts);
            facts.state = UpdateState::NotAvailable(Unavailable::NotFromZip);
            facts.check = CheckState::default();
            facts.daily_check = false;
        }
        shared
    }

    pub fn view(&self) -> UpdateView {
        let facts = lock(&self.facts);
        UpdateView {
            own: self.own.to_string(),
            state: facts.state.clone(),
            newest: facts.check.newest.filter(|newest| *newest > self.own),
            last_check: facts.check.last_ok,
            daily_check: facts.daily_check,
            daily_check_error: facts.daily_check_error.clone(),
            banner: facts.banner(self.own),
            stuck: facts.stuck.clone(),
        }
    }

    pub fn accept(&self, command: UpdateCommand) -> Option<Job> {
        let mut facts = lock(&self.facts);
        if matches!(facts.state, UpdateState::NotAvailable(_)) {
            match command {
                UpdateCommand::HideBanner => {
                    facts.last_update = None;
                    facts.stuck.clear();
                }
                UpdateCommand::HideStuck => facts.stuck.clear(),
                _ => {}
            }
            return None;
        }
        match command {
            UpdateCommand::Check if facts.is_free() => {
                if facts.ready_zip.is_some() {
                    facts.state = facts.resting_state();
                    return None;
                }
                facts.begin(UpdateState::Checking, Work::Check)
            }
            UpdateCommand::Download if facts.is_free() && facts.ready_zip.is_none() => {
                let state = match facts.found_release() {
                    Some(release) => UpdateState::Downloading {
                        version: release.version(),
                        received: 0,
                        size: release.size(),
                    },
                    None => UpdateState::Checking,
                };
                facts.begin(state, Work::Download)
            }
            UpdateCommand::Cancel => {
                if matches!(
                    facts.state,
                    UpdateState::Checking
                        | UpdateState::Downloading { .. }
                        | UpdateState::Verifying { .. }
                ) {
                    facts.ticket += 1;
                    facts.state = facts.resting_state();
                }
                None
            }
            UpdateCommand::Install if facts.is_free() => {
                let version = facts.ready_zip?;
                facts.begin(UpdateState::Installing { version }, Work::Install)
            }
            UpdateCommand::SetDaily(daily_check) => {
                facts.daily_check = daily_check;
                facts.daily_check_unsaved = true;
                facts.daily_check_error = None;
                Some(Job::save())
            }
            UpdateCommand::HideStuck => {
                facts.stuck.clear();
                None
            }
            UpdateCommand::HideBanner => {
                match facts.banner(self.own)? {
                    UpdateBanner::LastUpdate(_) => {
                        facts.last_update = None;
                        facts.stuck.clear();
                        return None;
                    }
                    UpdateBanner::Ready(version) | UpdateBanner::Available(version) => {
                        facts.check.hidden = Some(version);
                        facts.check_unsaved = true;
                    }
                }
                Some(Job::save())
            }
            UpdateCommand::Check | UpdateCommand::Download | UpdateCommand::Install => None,
        }
    }

    pub fn close(&self) {
        self.closing.store(true, Ordering::Release);
    }

    pub fn is_closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }

    pub fn is_installing(&self) -> bool {
        matches!(lock(&self.facts).state, UpdateState::Installing { .. })
    }

    pub fn is_wanted(&self, ticket: Ticket) -> bool {
        !self.is_closing() && lock(&self.facts).ticket == ticket
    }

    pub fn daily_check_is_on(&self) -> bool {
        lock(&self.facts).daily_check
    }

    pub fn due_daily_check(&self, now: i64) -> Option<Ticket> {
        let facts = lock(&self.facts);
        let due = facts.is_free()
            && facts.ready_zip.is_none()
            && facts.check.is_due(facts.daily_check, now)
            && !self.is_closing();
        due.then_some(facts.ticket)
    }

    pub fn note_try(&self, now: i64) {
        let mut facts = lock(&self.facts);
        facts.check.last_try = Some(now);
        facts.check_unsaved = true;
        drop(facts);
        self.save_changes();
    }

    pub fn note_answer(&self, now: i64, latest: &LatestRelease) {
        let mut facts = lock(&self.facts);
        facts.check.last_ok = Some(now);
        facts.check.newest = match latest {
            LatestRelease::Newer(release) => Some(release.version()),
            LatestRelease::NothingNewer => None,
        };
        facts.found_since_start = Some(latest.clone());
        facts.check_unsaved = true;
        drop(facts);
        self.save_changes();
        (self.notify)();
    }

    pub fn rest(&self, ticket: Ticket) {
        self.change(ticket, |facts| facts.state = facts.resting_state());
    }

    pub fn show(&self, ticket: Ticket, state: UpdateState) {
        self.change(ticket, |facts| facts.state = state);
    }

    pub fn show_ready(&self, ticket: Ticket, version: Version) -> bool {
        self.change(ticket, |facts| {
            facts.ready_zip = Some(version);
            facts.state = UpdateState::Ready { version };
        })
    }

    pub fn show_installed(&self, ticket: Ticket, plan: RestartPlan) {
        self.change(ticket, |facts| facts.state = UpdateState::Installed(plan));
    }

    pub fn fail(&self, ticket: Ticket, step: FailedStep, version: Option<Version>, reason: String) {
        self.change(ticket, |facts| {
            facts.state = UpdateState::Failed(UpdateFailure {
                step,
                version,
                reason,
            });
        });
    }

    fn change(&self, ticket: Ticket, change: impl FnOnce(&mut Facts)) -> bool {
        let mut facts = lock(&self.facts);
        if facts.ticket != ticket {
            return false;
        }
        change(&mut facts);
        drop(facts);
        (self.notify)();
        true
    }

    // Ends every wait of the UI: a window that ignores closing while installing would stay for
    // ever.
    pub fn thread_has_died(&self) {
        let mut facts = lock(&self.facts);
        let (step, version) = match facts.state {
            UpdateState::Checking => (FailedStep::Check, None),
            UpdateState::Downloading { version, .. } | UpdateState::Verifying { version } => {
                (FailedStep::Download, Some(version))
            }
            UpdateState::Installing { version } => (FailedStep::Install, Some(version)),
            _ => return,
        };
        facts.state = UpdateState::Failed(UpdateFailure {
            step,
            version,
            reason: "The updater stopped. Quit PenSSH, start it again and try again.".to_owned(),
        });
        drop(facts);
        (self.notify)();
    }

    pub fn save_changes(&self) {
        let _one_at_a_time = lock(&self.saving);
        let (check, daily_check) = {
            let mut facts = lock(&self.facts);
            let check = std::mem::take(&mut facts.check_unsaved).then(|| facts.check.clone());
            let daily_check =
                std::mem::take(&mut facts.daily_check_unsaved).then_some(facts.daily_check);
            (check, daily_check)
        };
        if let Some(check) = check {
            let _ = check.write(&self.files.check);
        }
        if let Some(daily_check) = daily_check {
            let saved = match &self.files.settings {
                Some(path) => crate::settings::save_daily_check(path, daily_check),
                None => Err("APPDATA is not set.".to_owned()),
            };
            if let Err(message) = saved {
                lock(&self.facts).daily_check_error = Some(message);
                (self.notify)();
            }
        }
    }
}
