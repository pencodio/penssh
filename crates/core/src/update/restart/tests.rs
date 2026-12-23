//! Unit tests of this module, with a fake start, pipe and clock and the files in a temporary
//! folder.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use super::{Answering, RestartPlan, Started, System, run_on};
use crate::update::lock::NamedLock;
use crate::update::pending::{StartBanner, at_start};
use crate::update::swap::replace;
use crate::update::test_files::{
    Installed, NEW_VERSION, OLD_VERSION, new_version, new_zip, old_version,
};

const OUR_CHILD: u32 = 100;
const SOMEBODY_ELSE: u32 = 200;

#[derive(Default)]
struct Child {
    exits_at: Option<(Duration, i32)>,
    ended_by_us: Cell<bool>,
    cannot_be_ended: bool,
}

struct FakeSystem<'a> {
    installed: &'a Installed,
    start_mutex: String,
    clock: Rc<Cell<Duration>>,
    pipe_free_at: Duration,
    child: Rc<Child>,
    first_start_fails: bool,
    answers: Box<dyn Fn(Duration) -> Option<Answering>>,
    starts: RefCell<Vec<(String, Duration)>>,
}

struct FakeStarted {
    child: Rc<Child>,
    clock: Rc<Cell<Duration>>,
}

impl Started for FakeStarted {
    fn exit_code(&mut self) -> Option<i32> {
        let (at, code) = self.child.exits_at?;
        (self.clock.get() >= at).then_some(code)
    }

    fn end(&mut self) -> bool {
        self.child.ended_by_us.set(true);
        !self.child.cannot_be_ended
    }
}

impl FakeSystem<'_> {
    fn a_command_may_start_penssh(&self) -> bool {
        let name = self.start_mutex.clone();
        std::thread::spawn(move || NamedLock::take(&name, Duration::ZERO).is_some())
            .join()
            .unwrap()
    }
}

impl System for FakeSystem<'_> {
    fn lock_start(&self) -> Option<NamedLock> {
        NamedLock::take(&self.start_mutex, Duration::ZERO)
    }

    fn pipe_is_taken(&self) -> bool {
        self.clock.get() < self.pipe_free_at
    }

    fn who_answers(&self) -> Option<Answering> {
        (self.answers)(self.clock.get())
    }

    fn start(&self, exe: &Path) -> io::Result<Box<dyn Started>> {
        assert!(!self.a_command_may_start_penssh());
        assert_eq!(exe, self.installed.places.exe);
        if self.starts.borrow().is_empty() {
            self.installed.assert_all("new", "at the first start");
        } else {
            assert!(
                self.first_start_fails
                    || self.child.exits_at.is_some()
                    || self.child.ended_by_us.get(),
                "the undo waits for the end of the new version"
            );
        }
        let content = self.installed.text("penssh.exe").unwrap();
        self.starts.borrow_mut().push((content, self.clock.get()));
        if self.first_start_fails && self.starts.borrow().len() == 1 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Box::new(FakeStarted {
            child: self.child.clone(),
            clock: self.clock.clone(),
        }))
    }

    fn now(&self) -> Duration {
        self.clock.get()
    }

    fn sleep(&self, time: Duration) {
        assert!(!self.a_command_may_start_penssh());
        self.clock.set(self.clock.get() + time);
    }
}

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn replaced() -> (Installed, RestartPlan) {
    let installed = Installed::new();
    let pending = replace(&installed.places, &new_zip(), old_version(), &|| true).unwrap();
    let plan = RestartPlan {
        places: installed.places.clone(),
        pending,
    };
    (installed, plan)
}

fn system<'a>(
    installed: &'a Installed,
    child: Child,
    answers: impl Fn(Duration) -> Option<Answering> + 'static,
) -> FakeSystem<'a> {
    FakeSystem {
        installed,
        start_mutex: format!(r"Local\penssh-start-test-{}", crate::profiles::new_id(&[])),
        clock: Rc::default(),
        pipe_free_at: Duration::ZERO,
        child: Rc::new(child),
        first_start_fails: false,
        answers: Box::new(answers),
        starts: RefCell::default(),
    }
}

fn answer(version: &str, pid: u32) -> Option<Answering> {
    Some(Answering {
        version: version.to_owned(),
        pid,
    })
}

fn assert_undone(system: &FakeSystem<'_>, reason: &str) {
    system.installed.assert_all("old", reason);
    let starts = system.starts.borrow();
    assert_eq!(starts.len(), 2);
    assert_eq!(starts[1].0, "old penssh.exe");
    let start = at_start(&system.installed.places, old_version());
    assert_eq!(
        start.banner,
        Some(StartBanner::Undone {
            from: old_version(),
            to: new_version(),
            reason: reason.to_owned(),
        })
    );
}

#[test]
fn a_new_version_that_answers_for_three_seconds_has_started() {
    let (installed, plan) = replaced();
    let mut system = system(&installed, Child::default(), |now| {
        (now >= seconds(9)).then(|| answer(NEW_VERSION, OUR_CHILD))?
    });
    system.pipe_free_at = seconds(4);
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_eq!(system.clock.get(), seconds(12));
    assert_eq!(
        *system.starts.borrow(),
        [("new penssh.exe".to_owned(), seconds(4))],
        "started once, after the pipe was free"
    );
    assert!(!system.child.ended_by_us.get());
    installed.assert_all("new", "started");
}

#[test]
fn a_command_starts_no_second_penssh_until_the_watch_has_ended() {
    let (installed, plan) = replaced();
    let system = system(&installed, Child::default(), |_| {
        answer(NEW_VERSION, OUR_CHILD)
    });
    assert!(system.a_command_may_start_penssh());
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert!(system.a_command_may_start_penssh());
}

#[test]
fn a_pipe_that_stays_taken_does_not_hold_up_the_start_for_ever() {
    let (installed, plan) = replaced();
    let mut system = system(&installed, Child::default(), |_| {
        answer(NEW_VERSION, SOMEBODY_ELSE)
    });
    system.pipe_free_at = seconds(1000);
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_eq!(system.starts.borrow()[0].1, seconds(10));
}

#[test]
fn a_new_version_started_by_somebody_else_counts_although_our_process_ended() {
    let (installed, plan) = replaced();
    let child = Child {
        exits_at: Some((seconds(1), 0)),
        ..Child::default()
    };
    let system = system(&installed, child, |now| {
        (now >= seconds(8)).then(|| answer(NEW_VERSION, SOMEBODY_ELSE))?
    });
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert!(!system.child.ended_by_us.get());
    installed.assert_all("new", "started by somebody else");
}

#[test]
fn a_new_version_that_ends_at_once_is_undone() {
    let (installed, plan) = replaced();
    let child = Child {
        exits_at: Some((seconds(0), 3)),
        ..Child::default()
    };
    let system = system(&installed, child, |_| None);
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_eq!(system.clock.get(), seconds(10));
    assert_undone(&system, "PenSSH 9.8.7 ended with exit code 3.");
}

#[test]
fn a_new_version_that_is_gone_within_three_seconds_is_undone() {
    let (installed, plan) = replaced();
    let child = Child {
        exits_at: Some((seconds(4), 1)),
        ..Child::default()
    };
    let system = system(&installed, child, |now| {
        (now >= seconds(2) && now < seconds(4)).then(|| answer(NEW_VERSION, OUR_CHILD))?
    });
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_undone(&system, "PenSSH 9.8.7 ended with exit code 1.");
}

#[test]
fn a_new_version_that_never_answers_is_ended_and_undone_after_120_seconds() {
    let (installed, plan) = replaced();
    let system = system(&installed, Child::default(), |_| None);
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_eq!(system.clock.get(), seconds(120));
    assert!(system.child.ended_by_us.get());
    assert_undone(
        &system,
        "PenSSH 9.8.7 did not finish starting in 120 seconds.",
    );
}

#[test]
fn an_answer_of_another_version_does_not_count_as_started() {
    let (installed, plan) = replaced();
    let system = system(&installed, Child::default(), |_| {
        answer(OLD_VERSION, SOMEBODY_ELSE)
    });
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_undone(
        &system,
        "PenSSH 9.8.7 did not finish starting in 120 seconds.",
    );
}

#[test]
fn a_new_version_that_only_brought_a_running_penssh_to_the_front_did_not_fail() {
    let (installed, plan) = replaced();
    let child = Child {
        exits_at: Some((seconds(1), 0)),
        ..Child::default()
    };
    let system = system(&installed, child, |now| {
        (now >= seconds(2)).then(|| answer(OLD_VERSION, SOMEBODY_ELSE))?
    });
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_eq!(system.clock.get(), seconds(2), "the watch ends at once");
    assert_eq!(system.starts.borrow().len(), 1);
    installed.assert_all("new", "no undo");
    let start = at_start(&installed.places, new_version());
    assert_eq!(
        start.banner,
        Some(StartBanner::Updated { to: new_version() })
    );
    assert!(start.clean_up.unwrap().run());
    assert_eq!(installed.leftovers(), Vec::<String>::new());
}

#[test]
fn a_crash_is_undone_although_another_version_answers() {
    let (installed, plan) = replaced();
    let child = Child {
        exits_at: Some((seconds(1), 3)),
        ..Child::default()
    };
    let system = system(&installed, child, |_| answer(OLD_VERSION, SOMEBODY_ELSE));
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_undone(
        &system,
        "PenSSH 9.8.7 did not finish starting in 120 seconds.",
    );
}

#[test]
fn a_new_version_that_ends_without_an_error_and_without_a_penssh_is_undone() {
    let (installed, plan) = replaced();
    let child = Child {
        exits_at: Some((seconds(0), 0)),
        ..Child::default()
    };
    let system = system(&installed, child, |_| None);
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert_undone(&system, "PenSSH 9.8.7 ended with exit code 0.");
}

#[test]
fn a_new_version_that_windows_cannot_start_is_undone_at_once() {
    let (installed, plan) = replaced();
    let mut system = system(&installed, Child::default(), |_| None);
    system.first_start_fails = true;
    assert_eq!(run_on(&system, &plan), Vec::<String>::new());
    assert!(!system.child.ended_by_us.get());
    assert_undone(
        &system,
        "Windows could not start PenSSH 9.8.7: permission denied.",
    );
}

#[test]
fn no_file_goes_back_while_the_new_version_still_runs() {
    let (installed, plan) = replaced();
    let child = Child {
        cannot_be_ended: true,
        ..Child::default()
    };
    let system = system(&installed, child, |_| None);
    let problems = run_on(&system, &plan);
    assert_eq!(
        problems,
        [
            "PenSSH 9.8.7 did not finish starting in 120 seconds. It could not be ended either, \
             so the old files were not put back."
        ]
    );
    installed.assert_all("new", "still running");
    assert_eq!(system.starts.borrow().len(), 1);
}

#[test]
fn a_new_penssh_exe_that_stays_is_not_started_again_and_the_user_is_told() {
    let (installed, plan) = replaced();
    std::fs::remove_file(installed.file("penssh.exe.old")).unwrap();
    let child = Child {
        exits_at: Some((seconds(0), 3)),
        ..Child::default()
    };
    let system = system(&installed, child, |_| None);
    let problems = run_on(&system, &plan);
    assert_eq!(problems.len(), 2);
    assert_eq!(problems[0], "PenSSH 9.8.7 ended with exit code 3.");
    assert!(problems[1].starts_with("penssh.exe.old is missing"));
    assert_eq!(system.starts.borrow().len(), 1);
    installed.assert_all("new", "not mixed");
}

#[test]
fn a_real_process_is_ended_before_its_end_is_reported() {
    let ping = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\ping.exe");
    let mut child = std::process::Command::new(ping)
        .args(["-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    assert_eq!(Started::exit_code(&mut child), None);
    assert!(Started::end(&mut child));
    assert!(Started::exit_code(&mut child).is_some());
    assert!(Started::end(&mut child), "one that has ended is fine");
}
