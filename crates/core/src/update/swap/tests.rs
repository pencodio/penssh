//! Unit tests of this module. The crash after every operation is tested in `pending/tests.rs`,
//! together with the start that repairs it.

use super::{FILES, StuckFile, SwapError, replace, replace_on, undo, undo_on};
use crate::update::pending::{Pending, at_start};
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
