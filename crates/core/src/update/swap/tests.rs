//! Unit tests of this module. The crash after every operation is tested in `pending/tests.rs`,
//! together with the start that repairs it.

use super::{FILES, StuckFile, SwapError, replace, replace_on, undo, undo_on};
use crate::update::lock::FilesLock;
use crate::update::pending::{Pending, StartBanner, at_start};
use crate::update::test_files::{
    Installed, Operation, Stoppable, new_version, new_zip, new_zip_with, old_version,
};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

fn answers() -> bool {
    true
}

/// A copy of `ping.exe` running under another name.
struct Running(Child);

impl Running {
    fn start(exe: &Path) -> Running {
        Running(
            Command::new(exe)
                .args(["-n", "60", "127.0.0.1"])
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn runs(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }

    fn end(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

fn ping_exe() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\ping.exe")
}

/// Brings the folder back to the old version, as the next start of PenSSH does.
fn back_to_old(installed: &Installed, pending: &Pending) {
    assert_eq!(
        undo(&installed.places, pending, "test"),
        Vec::<String>::new()
    );
    let start = at_start(&installed.places, old_version());
    assert!(start.clean_up.unwrap().run());
    installed.assert_all("old", "back to the old version");
}

/// Asserts that nothing but the seven names and PenSSH's own data was touched.
pub fn assert_only_known_names(installed: &Installed, operations: &[Operation]) {
    let mut allowed = Vec::new();
    for name in FILES {
        for suffix in ["", ".new", ".old", ".bad"] {
            allowed.push(installed.file(&format!("{name}{suffix}")));
        }
    }
    allowed.push(installed.places.pending.clone());
    allowed.push(installed.places.pending.with_extension("json.tmp"));
    for operation in operations {
        let paths = match operation {
            Operation::Write(path) | Operation::Remove(path) => vec![path],
            Operation::Rename(from, to) => vec![from, to],
        };
        for path in paths {
            assert!(allowed.contains(path), "{operation:?}");
        }
    }
    assert_eq!(installed.text("notes.txt").as_deref(), Some("of the user"));
}

#[test]
fn all_seven_files_are_replaced_and_the_old_ones_kept() {
    let installed = Installed::new();
    let disk = Stoppable::refusing(&|_| false);
    let pending = disk
        .run(|disk| replace_on(disk, &installed.places, &new_zip(), old_version(), &answers))
        .unwrap()
        .unwrap();
    installed.assert_all("new", "after the replacement");
    for name in FILES {
        let old = installed.text(&format!("{name}.old"));
        assert_eq!(old, Some(format!("old {name}")));
    }
    assert_eq!(installed.leftovers().len(), 7);
    assert_eq!(
        Pending::read(&installed.places.pending),
        Some(pending.clone())
    );
    assert_eq!((pending.from, pending.to), (old_version(), new_version()));
    assert_eq!(pending.app_dir, installed.places.app_dir());
    assert_eq!(pending.watcher_pid, std::process::id());
    assert_eq!(pending.failed, None);

    let operations = disk.operations.borrow();
    assert_only_known_names(&installed, &operations);
    let noted = operations
        .iter()
        .position(|operation| operation.renames("pending.json.tmp", "pending.json"))
        .unwrap();
    let first_move = operations
        .iter()
        .position(|operation| operation.renames("penssh-cli.exe", "penssh-cli.exe.old"))
        .unwrap();
    assert!(noted < first_move, "the note is on the disk first");
    let last = &operations[operations.len() - 2..];
    assert!(last[0].renames("penssh.exe", "penssh.exe.old"));
    assert!(last[1].renames("penssh.exe.new", "penssh.exe"));
}

#[test]
fn a_failure_at_any_operation_leaves_the_old_version_untouched() {
    let installed = Installed::new();
    let zip = new_zip();
    let clean_run = Stoppable::refusing(&|_| false);
    let pending = clean_run
        .run(|disk| replace_on(disk, &installed.places, &zip, old_version(), &answers))
        .unwrap()
        .unwrap();
    back_to_old(&installed, &pending);
    let operations = clean_run.operations.into_inner();
    assert_eq!(operations.len(), 7 + 2 + 14);
    for refused in &operations {
        let refuse = |operation: &Operation| operation == refused;
        let disk = Stoppable::refusing(&refuse);
        let error = disk
            .run(|disk| replace_on(disk, &installed.places, &zip, old_version(), &answers))
            .unwrap()
            .unwrap_err();
        let context = format!("{refused:?}: {error}");
        installed.assert_all("old", &context);
        assert_eq!(installed.leftovers(), Vec::<String>::new(), "{context}");
        assert!(!installed.places.pending.exists(), "{context}");
        assert_only_known_names(&installed, &disk.operations.borrow());
        let expected = match refused {
            Operation::Write(path) if path.ends_with("pending.json.tmp") => "pending.json could",
            Operation::Write(_) => "PenSSH cannot write to its own folder, ",
            Operation::Rename(_, to) if to.ends_with("pending.json") => "pending.json could",
            _ => "Could not replace ",
        };
        assert!(error.to_string().contains(expected), "{context}");
    }
}

#[test]
fn a_file_that_is_busy_for_a_moment_is_tried_again() {
    let installed = Installed::new();
    let refusals = std::cell::Cell::new(0);
    let refuse = |operation: &Operation| {
        let busy = operation.renames("penssh.exe.new", "penssh.exe") && refusals.get() < 4;
        if busy {
            refusals.set(refusals.get() + 1);
        }
        busy
    };
    let disk = Stoppable::refusing(&refuse);
    let result =
        disk.run(|disk| replace_on(disk, &installed.places, &new_zip(), old_version(), &answers));
    assert!(result.unwrap().is_ok());
    assert_eq!(refusals.get(), 4);
    installed.assert_all("new", "after four refusals");
}

#[test]
fn an_old_file_that_can_only_be_read_goes_back_as_a_copy() {
    let installed = Installed::new();
    let refuse = |operation: &Operation| {
        operation.renames("penssh.exe.new", "penssh.exe")
            && installed.text("penssh.exe.new").as_deref() == Some("new penssh.exe")
            || operation.renames("penssh.exe.old", "penssh.exe")
    };
    let disk = Stoppable::refusing(&refuse);
    let error = disk
        .run(|disk| replace_on(disk, &installed.places, &new_zip(), old_version(), &answers))
        .unwrap()
        .unwrap_err();
    assert!(matches!(error, SwapError::CannotReplace { ref stuck, .. } if stuck.is_empty()));
    installed.assert_all("old", "a copy");
    assert_eq!(installed.leftovers(), Vec::<String>::new());
}

#[test]
fn an_undo_goes_on_after_a_file_that_cannot_go_back() {
    let installed = Installed::new();
    let undoing = std::cell::Cell::new(false);
    let refuse = |operation: &Operation| {
        if operation.renames("penssh.exe.new", "penssh.exe") {
            undoing.set(true);
            return true;
        }
        let puts_license_back = operation.renames("LICENSE.old", "LICENSE")
            || operation.renames("LICENSE.new", "LICENSE");
        undoing.get() && puts_license_back
    };
    let disk = Stoppable::refusing(&refuse);
    let error = disk
        .run(|disk| replace_on(disk, &installed.places, &new_zip(), old_version(), &answers))
        .unwrap()
        .unwrap_err();
    let SwapError::CannotReplace { name, stuck, .. } = &error else {
        panic!("{error}");
    };
    assert_eq!(*name, "penssh.exe");
    let names: Vec<&str> = stuck.iter().map(|file| file.name).collect();
    assert_eq!(names, ["LICENSE"]);
    assert!(
        error
            .to_string()
            .ends_with("Rename LICENSE.old to LICENSE by hand."),
        "{error}"
    );
    for name in FILES.iter().filter(|name| **name != "LICENSE") {
        assert_eq!(installed.text(name), Some(format!("old {name}")));
    }
    assert_eq!(
        installed.text("LICENSE.old").as_deref(),
        Some("old LICENSE")
    );

    // The next start puts it back, without a banner: the user has seen the error.
    let start = at_start(&installed.places, old_version());
    assert_eq!((start.banner, start.stuck), (None, Vec::<StuckFile>::new()));
    installed.assert_all("old", "after the next start");
    assert!(start.clean_up.unwrap().run());
    assert_eq!(installed.leftovers(), Vec::<String>::new());
}

#[test]
fn nothing_is_touched_when_penssh_may_not_replace_itself() {
    let installed = Installed::new();
    let refused = |places, answers: &dyn Fn() -> bool| {
        let disk = Stoppable::refusing(&|_| false);
        let result = disk.run(|disk| replace_on(disk, places, &new_zip(), old_version(), answers));
        assert_eq!(*disk.operations.borrow(), []);
        result.unwrap().unwrap_err().to_string()
    };
    let mut renamed = installed.places.clone();
    renamed.exe = installed.file("PenSSH 0.7.exe");
    assert_eq!(
        refused(&renamed, &answers),
        "PenSSH runs as PenSSH 0.7.exe, not as penssh.exe, so it cannot replace itself."
    );
    assert_eq!(
        refused(&installed.places, &|| false),
        "PenSSH's control pipe does not answer. Quit PenSSH, start it again and try again."
    );
    // The .old file is the only copy: it must not be deleted.
    std::fs::rename(installed.file("LICENSE"), installed.file("LICENSE.old")).unwrap();
    assert_eq!(
        refused(&installed.places, &answers),
        "Could not replace LICENSE: no such file or folder."
    );
    assert_eq!(
        installed.text("LICENSE.old").as_deref(),
        Some("old LICENSE")
    );
}

#[test]
fn a_folder_without_write_access_is_named() {
    let installed = Installed::new();
    let app_dir = installed.places.app_dir();
    let icacls = |arguments: &[&str]| {
        let status = Command::new("icacls.exe")
            .arg(app_dir)
            .args(arguments)
            .stdout(Stdio::null())
            .status();
        assert!(status.unwrap().success());
    };
    // *S-1-1-0 is Everyone, WD the right to add files.
    icacls(&["/deny", "*S-1-1-0:(WD)"]);
    let result = replace(&installed.places, &new_zip(), old_version(), &answers);
    icacls(&["/remove:d", "*S-1-1-0"]);
    assert_eq!(
        result.unwrap_err().to_string(),
        format!(
            "PenSSH cannot write to its own folder, {}: permission denied. Move the folder to a \
             place you can write to, or unpack the new version by hand.",
            app_dir.display()
        )
    );
    installed.assert_all("old", "without write access");
    assert_eq!(installed.leftovers(), Vec::<String>::new());
}

#[test]
fn a_running_program_is_replaced_and_its_old_file_stops_the_next_update() {
    let installed = Installed::new();
    std::fs::copy(ping_exe(), installed.file("penssh-cli.exe")).unwrap();
    let mut ssh = Running::start(&installed.file("penssh-cli.exe"));
    replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    installed.assert_all("new", "with a running penssh-cli.exe");
    assert!(ssh.runs(), "it goes on from its .old file");

    // The new version starts: the banner shows once, the file in use stays.
    let start = at_start(&installed.places, new_version());
    assert!(start.banner.is_some());
    assert!(!start.clean_up.unwrap().run());
    assert_eq!(installed.leftovers(), ["penssh-cli.exe.old"]);
    let start = at_start(&installed.places, new_version());
    assert_eq!(start.banner, None);

    let error = replace(&installed.places, &new_zip(), new_version(), &answers).unwrap_err();
    assert_eq!(
        error.to_string(),
        "penssh-cli.exe.old from an earlier update is still in use. Close the terminals that use \
         penssh and try again."
    );
    installed.assert_all("new", "after the refused update");
    assert_eq!(installed.leftovers(), ["penssh-cli.exe.old"]);

    assert!(ssh.runs());
    ssh.end();
    assert!(start.clean_up.unwrap().run());
    assert_eq!(installed.leftovers(), Vec::<String>::new());
    assert!(!installed.places.pending.exists());
}

#[test]
fn an_undo_moves_a_new_penssh_that_still_runs_out_of_the_way() {
    let installed = Installed::new();
    let ping = std::fs::read(ping_exe()).unwrap();
    let zip = new_zip_with(&[("penssh.exe", &ping)]);
    let pending = replace(&installed.places, &zip, old_version(), &answers).unwrap();
    let mut new_penssh = Running::start(&installed.file("penssh.exe"));
    let problems = undo(&installed.places, &pending, "PenSSH 9.8.7 ended.");
    assert_eq!(problems, Vec::<String>::new());
    assert!(new_penssh.runs());
    installed.assert_all("old", "after the undo");
    assert_eq!(installed.leftovers(), ["penssh.exe.bad"]);
    new_penssh.end();
    let start = at_start(&installed.places, old_version());
    assert!(start.clean_up.unwrap().run());
    assert_eq!(installed.leftovers(), Vec::<String>::new());
}

#[test]
fn a_new_version_that_waited_for_the_undo_leaves_the_note_to_the_old_one() {
    let under_a_running_process = |operation: &Operation| {
        operation.renames("penssh.exe.old", "penssh.exe")
            && matches!(operation, Operation::Rename(_, to) if to.is_file())
    };
    let only_a_copy_goes_back = |operation: &Operation| matches!(operation, Operation::Rename(from, _) if from.ends_with("penssh.exe.old"));
    let refusals: [&dyn Fn(&Operation) -> bool; 2] =
        [&under_a_running_process, &only_a_copy_goes_back];
    for refuses in refusals {
        let installed = Installed::new();
        let pending = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
        Stoppable::refusing(refuses)
            .run(|disk| undo_on(disk, &installed.places, &pending, "It ended."));
        installed.assert_all("old", "after the undo");
        let note = std::fs::read(&installed.places.pending).unwrap();
        let leftovers = installed.leftovers();

        let start = at_start(&installed.places, new_version());
        assert_eq!(start.banner, None);
        assert!(start.clean_up.is_none());
        assert_eq!(std::fs::read(&installed.places.pending).unwrap(), note);
        assert_eq!(installed.leftovers(), leftovers);

        let start = at_start(&installed.places, old_version());
        assert_eq!(
            start.banner,
            Some(StartBanner::Undone {
                from: old_version(),
                to: new_version(),
                reason: "It ended.".to_owned(),
            })
        );
    }
}

#[test]
fn an_undo_that_cannot_be_noted_still_puts_the_files_back() {
    let installed = Installed::new();
    let pending = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    let refuse = |operation: &Operation| operation.renames("pending.json.tmp", "pending.json");
    let disk = Stoppable::refusing(&refuse);
    let problems = disk
        .run(|disk| undo_on(disk, &installed.places, &pending, "It ended."))
        .unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("pending.json could not be saved"));
    installed.assert_all("old", "after the undo");
    let operations = disk.operations.borrow();
    let first_back = operations
        .iter()
        .find(|operation| matches!(operation, Operation::Rename(from, _) if from.extension().is_some_and(|end| end == "old")))
        .unwrap();
    assert!(first_back.renames("penssh.exe.old", "penssh.exe"));
}

/// Refuses the last rename of a replacement, and then puts neither LICENSE back nor a copy of it.
fn license_cannot_go_back(undoing: &std::cell::Cell<bool>, operation: &Operation) -> bool {
    if operation.renames("penssh.exe.new", "penssh.exe") {
        undoing.set(true);
        return true;
    }
    undoing.get()
        && (operation.renames("LICENSE.old", "LICENSE")
            || operation.renames("LICENSE.new", "LICENSE"))
}

/// A folder where the old LICENSE could not go back after a failed replacement.
fn with_a_stuck_license() -> Installed {
    let installed = Installed::new();
    let undoing = std::cell::Cell::new(false);
    let refuse = |operation: &Operation| license_cannot_go_back(&undoing, operation);
    let result = Stoppable::refusing(&refuse)
        .run(|disk| replace_on(disk, &installed.places, &new_zip(), old_version(), &answers));
    assert!(result.unwrap().is_err());
    assert_eq!(installed.text("LICENSE").as_deref(), Some("new LICENSE"));
    installed
}

#[test]
fn trying_again_after_an_incomplete_undo_keeps_the_only_old_copy() {
    let installed = with_a_stuck_license();
    let refuse = |operation: &Operation| {
        operation.renames("LICENSE.old", "LICENSE") || operation.renames("LICENSE.new", "LICENSE")
    };
    let disk = Stoppable::refusing(&refuse);
    let error = disk
        .run(|disk| replace_on(disk, &installed.places, &new_zip(), old_version(), &answers))
        .unwrap()
        .unwrap_err();
    assert!(matches!(&error, SwapError::NotUndone(stuck) if stuck.len() == 1));
    let text = error.to_string();
    assert!(
        text.starts_with("An earlier update is not undone yet. Could not put LICENSE back: "),
        "{text}"
    );
    assert_eq!(
        installed.text("LICENSE.old").as_deref(),
        Some("old LICENSE")
    );
    assert!(installed.places.pending.exists());

    // Once it can go back it does, before anything of the new update can fail.
    let refuse = |operation: &Operation| matches!(operation, Operation::Write(_));
    let disk = Stoppable::refusing(&refuse);
    let result =
        disk.run(|disk| replace_on(disk, &installed.places, &new_zip(), old_version(), &answers));
    assert!(matches!(
        result.unwrap(),
        Err(SwapError::CannotWrite { .. })
    ));
    installed.assert_all("old", "after the second try");
    replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    installed.assert_all("new", "after the third try");
}

#[test]
fn a_second_replacement_before_the_restart_is_refused() {
    let installed = Installed::new();
    replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    let error = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap_err();
    assert_eq!(error, SwapError::AlreadyReplaced);
    installed.assert_all("new", "after the second click");
}

#[test]
fn an_undo_stops_when_the_new_penssh_exe_cannot_be_moved_away() {
    let cannot_move_away = |operation: &Operation| {
        operation.renames("penssh.exe.old", "penssh.exe")
            || operation.renames("penssh.exe", "penssh.exe.bad")
    };
    let old_file_is_locked = |operation: &Operation| {
        operation.renames("penssh.exe.old", "penssh.exe")
            || operation.renames("penssh.exe.new", "penssh.exe")
    };
    let refusals: [&dyn Fn(&Operation) -> bool; 2] = [&cannot_move_away, &old_file_is_locked];
    for refuse in refusals {
        let installed = Installed::new();
        let pending = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
        let problems = Stoppable::refusing(refuse)
            .run(|disk| undo_on(disk, &installed.places, &pending, "It ended."))
            .unwrap();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("Could not put penssh.exe back: "));
        installed.assert_all("new", "the versions are not mixed");
        for name in FILES {
            let old = installed.text(&format!("{name}.old"));
            assert_eq!(old, Some(format!("old {name}")));
        }

        // The user does what the sentence says; the old version then puts the rest back.
        std::fs::remove_file(installed.file("penssh.exe")).unwrap();
        std::fs::rename(
            installed.file("penssh.exe.old"),
            installed.file("penssh.exe"),
        )
        .unwrap();
        let start = at_start(&installed.places, old_version());
        assert!(matches!(start.banner, Some(StartBanner::Undone { .. })));
        installed.assert_all("old", "after the manual rename");
        assert!(start.clean_up.unwrap().run());
        assert_eq!(installed.leftovers(), Vec::<String>::new());
    }
}

#[test]
fn an_undo_that_stopped_counts_as_updated_when_the_new_version_starts_after_all() {
    let installed = Installed::new();
    let pending = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    let refuse = |operation: &Operation| {
        matches!(operation, Operation::Rename(from, _) if from.ends_with("penssh.exe.old"))
            || operation.renames("penssh.exe", "penssh.exe.bad")
    };
    Stoppable::refusing(&refuse)
        .run(|disk| undo_on(disk, &installed.places, &pending, "It ended."));
    let start = at_start(&installed.places, new_version());
    assert_eq!(
        start.banner,
        Some(StartBanner::Updated { to: new_version() })
    );
    assert!(start.clean_up.unwrap().run());
    installed.assert_all("new", "updated");
    assert_eq!(installed.leftovers(), Vec::<String>::new());
}

#[test]
fn an_undo_leaves_files_alone_that_somebody_else_has_put_right() {
    let installed = Installed::new();
    let pending = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    back_to_old(&installed, &pending);
    assert_eq!(
        undo(&installed.places, &pending, "late"),
        Vec::<String>::new()
    );
    assert!(!installed.places.pending.exists());

    let mut earlier = pending;
    earlier.watcher_pid += 1;
    let current = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    assert_eq!(
        undo(&installed.places, &earlier, "late"),
        Vec::<String>::new()
    );
    assert_eq!(Pending::read(&installed.places.pending), Some(current));
    installed.assert_all("new", "the later update");
}

#[test]
fn a_bad_file_never_takes_the_place_of_another_one() {
    let installed = Installed::new();
    let pending = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    std::fs::write(installed.file("LICENSE.bad"), "the only copy").unwrap();
    let refuse = |operation: &Operation| {
        operation.renames("LICENSE.old", "LICENSE") && installed.file("LICENSE").exists()
    };
    let problems = Stoppable::refusing(&refuse)
        .run(|disk| undo_on(disk, &installed.places, &pending, "It ended."))
        .unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    let bad = installed.text("LICENSE.bad");
    assert_eq!(bad.as_deref(), Some("the only copy"));
    assert_eq!(
        installed.text("LICENSE.old").as_deref(),
        Some("old LICENSE")
    );
}

#[test]
fn an_unfinished_update_in_another_folder_is_not_forgotten() {
    let refused = |other: &Installed, places: &crate::update::UpdatePlaces| {
        let error = replace(places, &new_zip(), old_version(), &answers).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "The update of the PenSSH in {} is not finished. Start that PenSSH once, then try \
                 again.",
                other.places.app_dir().display()
            )
        );
    };
    let mine = Installed::new();
    let mut places = mine.places.clone();

    // Replaced, but not started yet.
    let other = Installed::new();
    replace(&other.places, &new_zip(), old_version(), &answers).unwrap();
    places.pending = other.places.pending.clone();
    refused(&other, &places);
    mine.assert_all("old", "refused");

    // The user has been told, but one file still has to go back.
    let stuck = with_a_stuck_license();
    places.pending = stuck.places.pending.clone();
    assert!(Pending::read(&places.pending).unwrap().shown);
    refused(&stuck, &places);

    // Only a file in use is left there: its note may go.
    places.pending = other.places.pending.clone();
    let refuse = |operation: &Operation| matches!(operation, Operation::Remove(path) if path.ends_with("LICENSE.old"));
    let clean_up = at_start(&other.places, new_version()).clean_up.unwrap();
    let clean = Stoppable::refusing(&refuse).run(|disk| clean_up.run_on(disk));
    assert_eq!(clean, Some(false));
    replace(&places, &new_zip(), old_version(), &answers).unwrap();
    mine.assert_all("new", "the other one only waits for its clean-up");

    // A folder that is gone does not count.
    let again = Installed::new();
    let mut note = Pending::read(&places.pending).unwrap();
    note.app_dir = again.file("gone");
    std::fs::create_dir_all(again.places.pending.parent().unwrap()).unwrap();
    std::fs::write(&again.places.pending, serde_json::to_string(&note).unwrap()).unwrap();
    replace(&again.places, &new_zip(), old_version(), &answers).unwrap();
}

#[test]
fn nothing_is_touched_while_another_penssh_works_on_the_files() {
    let installed = Installed::new();
    let places = &installed.places;
    let other_has_them = |work: &mut dyn FnMut()| {
        let (taken, wait_until_taken) = std::sync::mpsc::channel();
        let (done, wait_until_done) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let lock = FilesLock::take(&places.lock, std::time::Duration::ZERO);
                taken.send(lock.is_some()).unwrap();
                let _ = wait_until_done.recv();
            });
            assert!(wait_until_taken.recv().unwrap());
            work();
            drop(done);
        });
    };
    other_has_them(&mut || {
        let error = replace(places, &new_zip(), old_version(), &answers).unwrap_err();
        assert_eq!(error, SwapError::Busy);
    });
    installed.assert_all("old", "busy");
    assert_eq!(installed.leftovers(), Vec::<String>::new());

    let pending = replace(places, &new_zip(), old_version(), &answers).unwrap();
    other_has_them(&mut || {
        let problems = undo(places, &pending, "It ended.");
        assert_eq!(
            problems,
            ["The old files were not put back: another PenSSH is still working on them."]
        );
        let start = at_start(places, new_version());
        assert!(start.busy && start.banner.is_none() && start.clean_up.is_none());
    });
    let clean_up = at_start(places, new_version()).clean_up.unwrap();
    let mut clean_up = Some(clean_up);
    other_has_them(&mut || assert!(!clean_up.take().unwrap().run()));
    installed.assert_all("new", "busy");
    assert_eq!(installed.leftovers().len(), 7);
    assert_eq!(Pending::read(&places.pending), Some(pending));
}

#[test]
fn a_start_of_the_old_version_waits_for_the_undo_of_the_other_process() {
    let installed = Installed::new();
    let places = &installed.places;
    let pending = replace(places, &new_zip(), old_version(), &answers).unwrap();
    let (reached, wait_until_reached) = std::sync::mpsc::channel();
    let (started, start_result) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        // The old penssh.exe is back, and the undo is about to retry the command's file.
        scope.spawn(move || {
            wait_until_reached.recv().unwrap();
            started.send(at_start(places, old_version())).unwrap();
        });
        let start_waits = std::cell::Cell::new(None);
        let refuse = |operation: &Operation| {
            let retried = operation.renames("penssh-cli.exe.old", "penssh-cli.exe")
                && installed.text("penssh-cli.exe").as_deref() == Some("new penssh-cli.exe");
            if retried && start_waits.get().is_none() {
                assert_eq!(
                    installed.text("penssh.exe").as_deref(),
                    Some("old penssh.exe")
                );
                reached.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(300));
                start_waits.set(Some(start_result.try_recv().is_err()));
            }
            retried
        };
        let problems = Stoppable::refusing(&refuse)
            .run(|disk| undo_on(disk, places, &pending, "It ended."))
            .unwrap();
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(start_waits.get(), Some(true), "the start waits");
        let start = start_result.recv().unwrap();
        assert!(matches!(start.banner, Some(StartBanner::Undone { .. })));
        assert_eq!(start.stuck, []);
        assert!(start.clean_up.unwrap().run());
    });
    installed.assert_all("old", "after both");
    assert_eq!(installed.leftovers(), Vec::<String>::new());
}

#[test]
fn a_note_for_a_folder_without_a_penssh_does_not_block_updates_for_ever() {
    let mine = Installed::new();
    let other = Installed::new();
    replace(&other.places, &new_zip(), old_version(), &answers).unwrap();
    let mut places = mine.places.clone();
    places.pending = other.places.pending.clone();
    std::fs::remove_file(other.file("penssh.exe")).unwrap();
    let error = replace(&places, &new_zip(), old_version(), &answers).unwrap_err();
    assert!(
        matches!(error, SwapError::UnfinishedElsewhere(_)),
        "its penssh.exe.old can still go back"
    );
    std::fs::remove_file(other.file("penssh.exe.old")).unwrap();
    replace(&places, &new_zip(), old_version(), &answers).unwrap();
    mine.assert_all("new", "the other PenSSH was moved away");
}

#[test]
fn an_undo_without_the_old_penssh_exe_mixes_nothing_and_says_so() {
    let installed = Installed::new();
    let pending = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    std::fs::remove_file(installed.file("penssh.exe.old")).unwrap();
    assert_eq!(
        undo(&installed.places, &pending, "It ended."),
        [
            "penssh.exe.old is missing, so the old files were not put back. Unpack a release by \
             hand."
        ]
    );
    installed.assert_all("new", "nothing went back");
}

#[test]
fn a_note_that_cannot_be_read_stops_the_replacement_and_names_the_file() {
    let installed = Installed::new();
    let note = &installed.places.pending;
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    let refused = || {
        let error = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap_err();
        assert!(matches!(error, SwapError::UnreadableNote { .. }));
        installed.assert_all("old", "refused");
        assert_eq!(installed.leftovers(), Vec::<String>::new());
        error.to_string()
    };
    std::fs::write(note, "{ half").unwrap();
    assert_eq!(
        refused(),
        format!(
            "{} cannot be read: the file is damaged. Delete that file, then try again.",
            note.display()
        )
    );
    std::fs::remove_file(note).unwrap();
    std::fs::create_dir(note).unwrap();
    refused();
    std::fs::remove_dir(note).unwrap();
    replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
}
