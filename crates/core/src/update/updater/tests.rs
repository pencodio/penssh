//! Unit tests of this module, with a fake GitHub and clock and the files in a temporary folder.

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::shared::{Files, Shared};
use super::worker::{Outside, Worker};
use super::{
    FailedStep, FoundAtStart, Setup, Unavailable, UpdateBanner, UpdateCommand, UpdateState,
    UpdateView, Updater,
};
use crate::update::http::{HttpError, Watch};
use crate::update::pending::{Pending, Start, StartBanner, at_start};
use crate::update::release::{CheckError, LatestRelease, Release, Version};
use crate::update::state::CheckState;
use crate::update::swap::{StuckFile, replace};
use crate::update::test_files::{
    Installed, content, new_version, new_zip, old_version, path_in_zip, release_for, zip_of,
};
use crate::update::{FILES, UpdatePlaces};

const NOW: i64 = 1_800_000_000;
const HOUR: i64 = 3600;
const LONG: Duration = Duration::from_secs(20);

type During = Box<dyn FnMut() + Send>;

struct FakeGitHub {
    now: AtomicI64,
    checks: AtomicUsize,
    downloads: AtomicUsize,
    answer: Mutex<Result<LatestRelease, CheckError>>,
    zip: Mutex<Result<Vec<u8>, HttpError>>,
    during: Mutex<During>,
    pipe_answers: AtomicBool,
}

struct Link(Arc<FakeGitHub>);

impl FakeGitHub {
    fn go_on(&self, watch: &mut Watch<'_>, received: u64) -> Result<(), HttpError> {
        (self.during.lock().unwrap())();
        match watch(received) {
            ControlFlow::Continue(()) => Ok(()),
            ControlFlow::Break(()) => Err(HttpError::Cancelled),
        }
    }
}

impl Outside for Link {
    fn unix_time(&self) -> i64 {
        self.0.now.load(Ordering::SeqCst)
    }

    fn check(&self, own: Version, watch: &mut Watch<'_>) -> Result<LatestRelease, CheckError> {
        assert_eq!(own, old_version());
        self.0.checks.fetch_add(1, Ordering::SeqCst);
        self.0.go_on(watch, 0)?;
        self.0.answer.lock().unwrap().clone()
    }

    fn download(&self, _: &Release, watch: &mut Watch<'_>) -> Result<Vec<u8>, HttpError> {
        self.0.downloads.fetch_add(1, Ordering::SeqCst);
        self.0.go_on(watch, 5)?;
        self.0.zip.lock().unwrap().clone()
    }

    fn own_pipe_answers(&self) -> bool {
        self.0.pipe_answers.load(Ordering::SeqCst)
    }
}

fn zip_bytes() -> Vec<u8> {
    let files: Vec<(String, Vec<u8>)> = FILES
        .iter()
        .map(|name| (path_in_zip(name), content("new", name)))
        .collect();
    zip_of(&files)
}

fn github() -> Arc<FakeGitHub> {
    let zip = zip_bytes();
    Arc::new(FakeGitHub {
        now: AtomicI64::new(NOW),
        checks: AtomicUsize::new(0),
        downloads: AtomicUsize::new(0),
        answer: Mutex::new(Ok(LatestRelease::Newer(release_for(&zip)))),
        zip: Mutex::new(Ok(zip)),
        during: Mutex::new(Box::new(|| ())),
        pipe_answers: AtomicBool::new(true),
    })
}

struct Bench {
    installed: Installed,
    github: Arc<FakeGitHub>,
    shared: Arc<Shared>,
    worker: Worker,
}

fn settings_file(places: &UpdatePlaces) -> PathBuf {
    places.check.with_file_name("settings.toml")
}

fn bench_in(installed: Installed) -> Bench {
    let github = github();
    let files = Files {
        check: installed.places.check.clone(),
        settings: Some(settings_file(&installed.places)),
    };
    let shared = Arc::new(Shared::new(
        old_version(),
        files,
        None,
        Vec::new(),
        Arc::new(|| ()),
    ));
    let worker = Worker::new(
        shared.clone(),
        installed.places.clone(),
        old_version(),
        Box::new(Link(github.clone())),
    );
    Bench {
        installed,
        github,
        shared,
        worker,
    }
}

fn bench() -> Bench {
    bench_in(Installed::new())
}

impl Bench {
    fn send(&mut self, command: UpdateCommand) {
        if let Some(job) = self.shared.accept(command) {
            self.worker.handle(job);
        }
    }

    fn state(&self) -> UpdateState {
        self.shared.view().state
    }

    fn checks(&self) -> usize {
        self.github.checks.load(Ordering::SeqCst)
    }

    fn pass(&self, seconds: i64) {
        self.github.now.fetch_add(seconds, Ordering::SeqCst);
    }

    fn answer(&self, answer: Result<LatestRelease, CheckError>) {
        *self.github.answer.lock().unwrap() = answer;
    }

    fn during_requests(&self, action: impl FnMut() + Send + 'static) {
        *self.github.during.lock().unwrap() = Box::new(action);
    }

    fn saved(&self) -> CheckState {
        CheckState::read(&self.installed.places.check)
    }
}

fn newer() -> UpdateState {
    let release = release_for(&zip_bytes());
    UpdateState::Newer {
        version: release.version(),
        size: release.size(),
    }
}

fn ready() -> UpdateState {
    UpdateState::Ready {
        version: new_version(),
    }
}

fn unreachable() -> CheckError {
    CheckError::Http(HttpError::Unreachable("connection refused".to_owned()))
}

#[test]
fn the_daily_check_asks_once_a_day_and_offers_the_newer_version() {
    let bench = bench();
    bench.worker.look();
    assert_eq!(bench.checks(), 1);
    let view = bench.shared.view();
    assert_eq!(view.state, newer());
    assert_eq!(view.last_check, Some(NOW));
    assert_eq!(view.banner, Some(UpdateBanner::Available(new_version())));
    assert_eq!(bench.saved().newest, Some(new_version()));

    bench.pass(24 * HOUR - 1);
    bench.worker.look();
    assert_eq!(bench.checks(), 1);
    bench.pass(1);
    bench.worker.look();
    assert_eq!(bench.checks(), 2);
}

#[test]
fn nothing_is_downloaded_or_replaced_without_a_command() {
    let mut bench = bench();
    for _ in 0..3 {
        bench.pass(24 * HOUR);
        bench.worker.look();
    }
    assert_eq!(bench.github.downloads.load(Ordering::SeqCst), 0);
    bench.send(UpdateCommand::Download);
    bench.pass(24 * HOUR);
    bench.worker.look();
    assert_eq!(bench.state(), ready());
    bench.installed.assert_all("old", "only downloaded");
    assert!(!bench.installed.places.pending.exists());
}

#[test]
fn a_daily_check_that_fails_stays_quiet_and_is_tried_again_after_an_hour() {
    let bench = bench();
    bench.answer(Err(unreachable()));
    bench.worker.look();
    assert_eq!(bench.state(), UpdateState::Idle);
    bench.pass(HOUR - 1);
    bench.worker.look();
    assert_eq!(bench.checks(), 1);
    bench.pass(1);
    bench.worker.look();
    assert_eq!(bench.checks(), 2);
}

#[test]
fn a_last_try_that_cannot_be_saved_still_holds_back_the_next_one() {
    let bench = bench();
    std::fs::create_dir_all(&bench.installed.places.check).unwrap();
    bench.answer(Err(unreachable()));
    bench.worker.look();
    bench.worker.look();
    assert_eq!(bench.checks(), 1);
}

#[test]
fn the_daily_check_can_be_switched_off_even_while_it_runs() {
    let mut bench = bench();
    let shared = bench.shared.clone();
    bench.during_requests(move || {
        shared.accept(UpdateCommand::SetDaily(false));
    });
    bench.worker.look();
    assert_eq!(bench.checks(), 1);
    assert_eq!(bench.state(), UpdateState::Idle);
    assert_eq!(bench.shared.view().last_check, None);
    bench.during_requests(|| ());
    bench.pass(48 * HOUR);
    bench.worker.look();
    assert_eq!(bench.checks(), 1);
    let settings = settings_file(&bench.installed.places);
    assert!(!crate::settings::read_daily_check(&settings));

    bench.send(UpdateCommand::Check);
    assert_eq!(bench.checks(), 2, "the user may always ask");
    bench.send(UpdateCommand::SetDaily(true));
    assert!(crate::settings::read_daily_check(&settings));
}

#[test]
fn a_switch_that_cannot_be_saved_says_so() {
    let mut bench = bench();
    std::fs::create_dir_all(settings_file(&bench.installed.places)).unwrap();
    bench.send(UpdateCommand::SetDaily(false));
    let view = bench.shared.view();
    assert!(!view.daily_check);
    assert!(view.daily_check_error.is_some());
}

#[test]
fn a_check_the_user_asked_for_ignores_the_times_and_shows_the_reason() {
    let mut bench = bench();
    bench.send(UpdateCommand::Check);
    bench.answer(Ok(LatestRelease::NothingNewer));
    bench.send(UpdateCommand::Check);
    assert_eq!(bench.checks(), 2);
    assert_eq!(bench.state(), UpdateState::NothingNewer);
    assert_eq!(bench.shared.view().banner, None, "that release was removed");

    bench.answer(Err(CheckError::RateLimited));
    bench.send(UpdateCommand::Check);
    let UpdateState::Failed(failure) = bench.state() else {
        panic!("not failed");
    };
    assert_eq!(failure.title(), "Could not check for updates.");
    assert_eq!(failure.reason, CheckError::RateLimited.to_string());
    assert_eq!(failure.retry(), UpdateCommand::Check);
}

#[test]
fn a_download_asks_github_again_and_shows_the_bytes() {
    let mut bench = bench();
    bench.send(UpdateCommand::Check);
    let states = Arc::new(Mutex::new(Vec::new()));
    let (shared, seen) = (bench.shared.clone(), states.clone());
    bench.during_requests(move || seen.lock().unwrap().push(shared.view().state));
    bench.send(UpdateCommand::Download);
    assert_eq!(bench.checks(), 2);
    let size = release_for(&zip_bytes()).size();
    let downloading = UpdateState::Downloading {
        version: new_version(),
        received: 0,
        size,
    };
    assert_eq!(
        *states.lock().unwrap(),
        [downloading.clone(), downloading],
        "at once, and still before the first byte"
    );
    assert_eq!(bench.state(), ready());
    assert_eq!(
        bench.shared.view().banner,
        Some(UpdateBanner::Ready(new_version()))
    );
}

#[test]
fn a_damaged_download_is_thrown_away_and_can_be_tried_again() {
    let mut bench = bench();
    let mut damaged = zip_bytes();
    damaged[100] ^= 1;
    *bench.github.zip.lock().unwrap() = Ok(damaged);
    bench.send(UpdateCommand::Download);
    let UpdateState::Failed(failure) = bench.state() else {
        panic!("not failed");
    };
    assert_eq!(failure.title(), "PenSSH 9.8.7 was not installed.");
    assert_eq!(failure.step, FailedStep::Download);
    assert!(failure.reason.contains("SHA-256"));
    assert!(bench.shared.accept(UpdateCommand::Install).is_none());
    *bench.github.zip.lock().unwrap() = Ok(zip_bytes());
    bench.send(failure.retry());
    assert_eq!(bench.state(), ready());
}

#[test]
fn a_cancelled_download_leaves_no_error_and_changes_nothing_later() {
    let mut bench = bench();
    bench.send(UpdateCommand::Check);
    let download = bench.shared.accept(UpdateCommand::Download).unwrap();
    let shared = bench.shared.clone();
    let mut requests = 0;
    bench.during_requests(move || {
        requests += 1;
        if requests == 2 {
            shared.accept(UpdateCommand::Cancel);
            assert_eq!(shared.view().state, newer(), "at once");
        }
    });
    bench.worker.handle(download);
    assert_eq!(bench.state(), newer());

    // Cancelled just as the last byte arrived: the zip is not taken.
    let download = bench.shared.accept(UpdateCommand::Download).unwrap();
    bench.shared.accept(UpdateCommand::Cancel);
    bench.during_requests(|| panic!("a cancelled job asks for nothing"));
    bench.worker.handle(download);
    assert_eq!(bench.state(), newer());
}

#[test]
fn an_install_replaces_the_files_and_hands_over_the_plan() {
    let mut bench = bench();
    bench.send(UpdateCommand::Install);
    assert_eq!(bench.state(), UpdateState::Idle, "nothing is downloaded");
    bench.send(UpdateCommand::Download);
    let install = bench.shared.accept(UpdateCommand::Install).unwrap();
    assert!(bench.shared.is_installing());
    for command in [
        UpdateCommand::Check,
        UpdateCommand::Download,
        UpdateCommand::Cancel,
        UpdateCommand::Install,
    ] {
        assert!(bench.shared.accept(command).is_none());
        assert!(bench.shared.is_installing(), "{command:?}");
    }
    bench.installed.assert_all("old", "not begun yet");
    bench.worker.handle(install);
    let UpdateState::Installed(plan) = bench.state() else {
        panic!("not installed");
    };
    assert_eq!(plan.places, bench.installed.places);
    assert_eq!(
        Pending::read(&bench.installed.places.pending),
        Some(plan.pending)
    );
    bench.installed.assert_all("new", "installed");
}

#[test]
fn a_failed_install_keeps_the_download_for_the_next_try() {
    let mut bench = bench();
    bench.send(UpdateCommand::Download);
    bench.github.pipe_answers.store(false, Ordering::SeqCst);
    bench.send(UpdateCommand::Install);
    let UpdateState::Failed(failure) = bench.state() else {
        panic!("not failed");
    };
    assert_eq!(failure.title(), "PenSSH 9.8.7 was not installed.");
    assert_eq!(failure.retry(), UpdateCommand::Install);
    bench.installed.assert_all("old", "failed");
    bench.send(UpdateCommand::Check);
    assert_eq!(bench.state(), ready(), "the zip is still there");
    bench.github.pipe_answers.store(true, Ordering::SeqCst);
    bench.send(UpdateCommand::Install);
    assert!(matches!(bench.state(), UpdateState::Installed(_)));
    assert_eq!(bench.github.downloads.load(Ordering::SeqCst), 1);
}

#[test]
fn a_hidden_banner_stays_hidden_after_the_next_start() {
    let mut first = bench();
    first.send(UpdateCommand::Check);
    first.send(UpdateCommand::HideBanner);
    assert_eq!(first.shared.view().banner, None);
    assert_eq!(first.shared.view().newest, Some(new_version()));
    let second = bench_in(first.installed);
    assert_eq!(second.shared.view().banner, None);
}

#[test]
fn the_banner_of_the_last_start_comes_from_the_file_without_a_request() {
    let first = bench();
    first.worker.look();
    let second = bench_in(first.installed);
    assert_eq!(
        second.shared.view().banner,
        Some(UpdateBanner::Available(new_version()))
    );
    assert_eq!(second.checks(), 0);
}

fn updater(
    installed: &Installed,
    github: &Arc<FakeGitHub>,
    first_look: Duration,
    start: Start,
) -> Updater {
    let setup = Setup {
        places: installed.places.clone(),
        settings: Some(settings_file(&installed.places)),
        own: old_version(),
        outside: Box::new(Link(github.clone())),
        first_look,
        look_every: LONG * 1000,
    };
    Updater::start_with(setup, start, Arc::new(|| ()))
}

fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let begun = Instant::now();
    while !condition() {
        assert!(begun.elapsed() < LONG, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_thread_looks_by_itself_after_the_first_wait() {
    let installed = Installed::new();
    let github = github();
    let updater = updater(
        &installed,
        &github,
        Duration::from_millis(50),
        Start::default(),
    );
    assert_eq!(updater.view().state, UpdateState::Idle);
    wait_until("the daily check", || updater.view().state == newer());
}

#[test]
fn a_request_that_hangs_holds_up_neither_the_window_nor_quitting() {
    let installed = Installed::new();
    let github = github();
    let (release, hangs) = mpsc::channel::<()>();
    let (entered, wait_until_entered) = mpsc::channel();
    *github.during.lock().unwrap() = Box::new(move || {
        let _ = entered.send(());
        let _ = hangs.recv();
    });
    let mut updater = updater(&installed, &github, LONG, Start::default());
    updater.send(UpdateCommand::Check);
    wait_until_entered.recv_timeout(LONG).unwrap();
    let begun = Instant::now();
    updater.send(UpdateCommand::Cancel);
    assert_eq!(updater.view().state, UpdateState::Idle);
    updater.send(UpdateCommand::SetDaily(false));
    drop(updater);
    assert!(begun.elapsed() < LONG / 2);
    assert!(
        !crate::settings::read_daily_check(&settings_file(&installed.places)),
        "saved although the thread hangs"
    );
    drop(release);
}

#[test]
fn quitting_waits_for_an_install() {
    let installed = Installed::new();
    let github = github();
    let mut updater = updater(&installed, &github, LONG, Start::default());
    updater.send(UpdateCommand::Download);
    wait_until("the download", || updater.view().state == ready());
    updater.send(UpdateCommand::Install);
    wait_until("the first replaced file", || {
        installed.places.pending.exists()
    });
    drop(updater);
    installed.assert_all("new", "the install went through");
}

#[test]
fn a_dead_thread_does_not_leave_the_window_installing_for_ever() {
    let installed = Installed::new();
    let github = github();
    let mut updater = updater(&installed, &github, LONG, Start::default());
    *github.during.lock().unwrap() = Box::new(|| std::panic::resume_unwind(Box::new(())));
    updater.send(UpdateCommand::Check);
    wait_until("the failure", || {
        matches!(updater.view().state, UpdateState::Failed(_))
    });
    updater.send(UpdateCommand::Check);
    wait_until("the second failure", || {
        matches!(updater.view().state, UpdateState::Failed(_))
    });
}

#[test]
fn a_penssh_that_is_not_from_the_zip_asks_for_nothing() {
    let installed = Installed::new();
    std::fs::remove_file(installed.file("THIRD-PARTY-NOTICES.html")).unwrap();
    let github = github();
    let start = Start {
        banner: Some(StartBanner::Updated { to: old_version() }),
        ..Start::default()
    };
    let mut updater = updater(&installed, &github, Duration::ZERO, start);
    updater.send(UpdateCommand::Check);
    updater.send(UpdateCommand::Download);
    updater.send(UpdateCommand::Install);
    updater.send(UpdateCommand::SetDaily(true));
    std::thread::sleep(Duration::from_millis(100));
    let view = updater.view();
    assert_eq!(
        view.state,
        UpdateState::NotAvailable(Unavailable::NotFromZip)
    );
    assert!(!view.daily_check);
    assert!(matches!(view.banner, Some(UpdateBanner::LastUpdate(_))));
    updater.send(UpdateCommand::HideBanner);
    assert_eq!(updater.view().banner, None);
    assert_eq!(github.checks.load(Ordering::SeqCst), 0);
    assert!(!settings_file(&installed.places).exists());
}

#[test]
fn a_debug_build_has_no_updates() {
    assert_eq!(UpdatePlaces::from_environment(), None);
    let updater = Updater::start(FoundAtStart::default(), Arc::new(|| ()));
    assert_eq!(
        updater.view(),
        UpdateView::not_available(Unavailable::ThisBuild)
    );
}

#[test]
fn the_old_files_stay_until_the_watching_penssh_has_ended() {
    let installed = Installed::new();
    let places = &installed.places;
    replace(places, &new_zip(), old_version(), &|| true).unwrap();
    let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\ping.exe");
    let mut watcher = std::process::Command::new(ping)
        .args(["-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let note = Pending {
        watcher_pid: watcher.id(),
        ..Pending::read(&places.pending).unwrap()
    };
    std::fs::write(&places.pending, serde_json::to_string(&note).unwrap()).unwrap();

    let start = at_start(places, new_version());
    let updater = updater(&installed, &github(), LONG, start);
    assert_eq!(
        updater.view().banner,
        Some(UpdateBanner::LastUpdate(StartBanner::Updated {
            to: new_version()
        }))
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(installed.leftovers().len(), 7);
    watcher.kill().unwrap();
    watcher.wait().unwrap();
    wait_until("the clean-up", || !places.pending.exists());
    assert_eq!(installed.leftovers(), Vec::<String>::new());
}

#[test]
fn the_files_an_undo_left_can_be_hidden_without_hiding_the_newer_version() {
    let stuck = StuckFile {
        name: "LICENSE",
        reason: "in use".to_owned(),
    };
    let start = Start {
        stuck: vec![stuck],
        ..Start::default()
    };
    let installed = Installed::new();
    CheckState {
        newest: Some(new_version()),
        ..CheckState::default()
    }
    .write(&installed.places.check)
    .unwrap();
    let mut updater = updater(&installed, &github(), Duration::from_secs(60), start);
    assert_eq!(updater.view().stuck.len(), 1);
    updater.send(UpdateCommand::HideStuck);
    let view = updater.view();
    assert_eq!(view.stuck, Vec::<String>::new());
    assert_eq!(view.banner, Some(UpdateBanner::Available(new_version())));
}
