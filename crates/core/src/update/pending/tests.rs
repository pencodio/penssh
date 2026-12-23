//! Unit tests of this module: each case of a start, and the power failing after every single
//! operation of a replacement, an undo and a start.

use super::{CleanUp, Pending, Start, StartBanner, at_start, at_start_on};
use crate::update::state::CheckState;
use crate::update::swap::{replace, replace_on, undo, undo_on};
use crate::update::test_files::{
    Installed, NEW_VERSION, OLD_VERSION, Operation, Stoppable, new_version, new_zip, old_version,
};

const REASON: &str = "PenSSH 9.8.7 ended with exit code 1.";

fn answers() -> bool {
    true
}

fn replaced() -> (Installed, Pending) {
    let installed = Installed::new();
    let pending = replace(&installed.places, &new_zip(), old_version(), &answers).unwrap();
    (installed, pending)
}

/// The version of `penssh.exe` in the folder. When there is none, the test does what the guide
/// tells the user: rename `penssh.exe.old` back.
///
/// @return "old" or "new", and whether the file was missing.
fn installed_age(installed: &Installed) -> (&'static str, bool) {
    let missing = installed.text("penssh.exe").is_none();
    if missing {
        let old = installed.text("penssh.exe.old");
        assert_eq!(old.as_deref(), Some("old penssh.exe"));
        std::fs::rename(
            installed.file("penssh.exe.old"),
            installed.file("penssh.exe"),
        )
        .unwrap();
    }
    match installed.text("penssh.exe").as_deref() {
        Some("old penssh.exe") => ("old", missing),
        Some("new penssh.exe") => ("new", missing),
        other => panic!("penssh.exe is damaged: {other:?}"),
    }
}

/// What a start of PenSSH left behind by a power loss did.
struct Recovery {
    age: &'static str,
    was_missing: bool,
    banner: Option<StartBanner>,
}

/// Starts the version that is in the folder and asserts that all files fit it afterwards.
fn recover(installed: &Installed, context: &str) -> Recovery {
    let had_note = installed.places.pending.exists();
    let (age, was_missing) = installed_age(installed);
    let own = if age == "old" {
        old_version()
    } else {
        new_version()
    };
    let start = at_start(&installed.places, own);
    assert_eq!(start.stuck, [], "{context}");
    if let Some(clean_up) = start.clean_up {
        assert!(clean_up.run(), "{context}");
    }
    installed.assert_all(age, context);
    let left = installed.leftovers();
    if had_note {
        assert_eq!(left, Vec::<String>::new(), "{context}");
    } else {
        // Nothing was replaced yet; the next update writes over them.
        let only_new = left.iter().all(|name| name.ends_with(".new"));
        assert!(only_new, "{context}: {left:?}");
    }
    assert!(!installed.places.pending.exists(), "{context}");
    Recovery {
        age,
        was_missing,
        banner: start.banner,
    }
}

#[test]
fn a_power_loss_after_any_operation_of_the_replacement_is_repaired() {
    let zip = new_zip();
    let mut times_missing = 0;
    let mut number = 0;
    loop {
        let installed = Installed::new();
        let disk = Stoppable::goes_off_before(number);
        let result =
            disk.run(|disk| replace_on(disk, &installed.places, &zip, old_version(), &answers));
        let had_note = installed.places.pending.exists();
        let recovery = recover(&installed, &format!("before operation {number}"));
        times_missing += u32::from(recovery.was_missing);
        if result.is_some() {
            assert_eq!(recovery.age, "new");
            assert_eq!(
                recovery.banner,
                Some(StartBanner::Updated { to: new_version() })
            );
            break;
        }
        assert_eq!(recovery.age, "old", "before operation {number}");
        let interrupted = StartBanner::Interrupted {
            from: old_version(),
            to: new_version(),
        };
        assert_eq!(recovery.banner, had_note.then_some(interrupted));
        number += 1;
    }
    assert_eq!(number, 7 + 2 + 14);
    assert_eq!(times_missing, 1, "only between the two last renames");
}

/// Goes off after every operation of an undo and starts PenSSH again.
///
/// @param refuses the operations that Windows refuses.
/// @return how often `penssh.exe` was missing.
fn power_losses_in_an_undo(refuses: &dyn Fn(&Operation) -> bool) -> u32 {
    let mut times_missing = 0;
    let mut number = 0;
    loop {
        let (installed, pending) = replaced();
        let disk = Stoppable::goes_off_before(number).and_refusing(refuses);
        let result = disk.run(|disk| undo_on(disk, &installed.places, &pending, REASON));
        let recovery = recover(&installed, &format!("undo, before operation {number}"));
        times_missing += u32::from(recovery.was_missing);
        let expected = match recovery.age {
            "old" => StartBanner::Undone {
                from: old_version(),
                to: new_version(),
                reason: REASON.to_owned(),
            },
            _ => StartBanner::Updated { to: new_version() },
        };
        assert_eq!(recovery.banner, Some(expected), "{number}");
        if let Some(problems) = result {
            assert_eq!(problems, Vec::<String>::new());
            assert_eq!(recovery.age, "old");
            return times_missing;
        }
        number += 1;
    }
}

#[test]
fn a_power_loss_after_any_operation_of_an_undo_is_repaired() {
    assert_eq!(power_losses_in_an_undo(&|_| false), 0);
}

#[test]
fn an_undo_under_a_running_new_version_has_one_moment_without_penssh_exe() {
    let still_runs = |operation: &Operation| {
        operation.renames("penssh.exe.old", "penssh.exe")
            && matches!(operation, Operation::Rename(_, to) if to.is_file())
    };
    assert_eq!(power_losses_in_an_undo(&still_runs), 1);
}

/// Goes off after every operation of a start, then starts PenSSH again.
fn power_losses_in_a_start(prepare: &dyn Fn() -> Installed) {
    let mut number = 0;
    loop {
        let installed = prepare();
        let (age, _) = installed_age(&installed);
        let own = if age == "old" {
            old_version()
        } else {
            new_version()
        };
        let disk = Stoppable::goes_off_before(number);
        let result = disk.run(|disk| {
            let start = at_start_on(disk, &installed.places, own);
            start.clean_up.is_none_or(|clean_up| clean_up.run_on(disk))
        });
        let recovery = recover(&installed, &format!("start, before operation {number}"));
        assert_eq!((recovery.age, recovery.was_missing), (age, false));
        if let Some(clean) = result {
            assert!(clean);
            return;
        }
        number += 1;
    }
}

#[test]
fn a_power_loss_after_any_operation_of_a_start_is_repaired() {
    power_losses_in_a_start(&|| replaced().0);
    power_losses_in_a_start(&|| {
        let (installed, pending) = replaced();
        let disk = Stoppable::goes_off_before(5);
        assert!(
            disk.run(|disk| undo_on(disk, &installed.places, &pending, REASON))
                .is_none()
        );
        installed
    });
    power_losses_in_a_start(&|| {
        let installed = Installed::new();
        // Half of the files are replaced, and LICENSES/e-sh-MIT.txt is only there as .old.
        let disk = Stoppable::goes_off_before(7 + 2 + 7);
        let result = disk
            .run(|disk| replace_on(disk, &installed.places, &new_zip(), old_version(), &answers));
        assert!(result.is_none());
        assert_eq!(installed.text("LICENSES/e-sh-MIT.txt"), None);
        installed
    });
}

#[test]
fn a_start_without_a_note_or_in_another_folder_does_nothing() {
    let nothing = |start: Start| start.banner.is_none() && start.clean_up.is_none();
    let fresh = Installed::new();
    assert!(nothing(at_start(&fresh.places, old_version())));

    let (installed, pending) = replaced();
    let mut other = fresh.places.clone();
    other.pending = installed.places.pending.clone();
    assert!(nothing(at_start(&other, new_version())));

    let mut renamed = installed.places.clone();
    renamed.exe = installed.file("penssh.exe.old");
    assert!(nothing(at_start(&renamed, old_version())));

    assert_eq!(installed.leftovers().len(), 7);
    assert_eq!(Pending::read(&installed.places.pending), Some(pending));
    std::fs::write(&installed.places.pending, "{").unwrap();
    assert!(nothing(at_start(&installed.places, new_version())));
}

#[test]
fn the_same_folder_is_found_under_another_spelling() {
    let (installed, mut pending) = replaced();
    let spelled = installed.places.app_dir().display().to_string();
    pending.app_dir = format!("{}\\.\\", spelled.to_uppercase()).into();
    let text = serde_json::to_string(&pending).unwrap();
    std::fs::write(&installed.places.pending, text).unwrap();
    let start = at_start(&installed.places, new_version());
    assert_eq!(
        start.banner,
        Some(StartBanner::Updated { to: new_version() })
    );
}

#[test]
fn a_version_that_did_not_start_is_not_offered_again() {
    let (installed, pending) = replaced();
    let found = CheckState {
        last_ok: Some(1),
        newest: Some(new_version()),
        ..CheckState::default()
    };
    found.write(&installed.places.check).unwrap();
    undo(&installed.places, &pending, REASON);
    recover(&installed, "undone");
    let state = CheckState::read(&installed.places.check);
    assert_eq!(state.hidden, Some(new_version()));
    assert_eq!(state.last_ok, Some(1));
    assert_eq!(state.banner_version(old_version()), None);
}

#[test]
fn a_version_unpacked_by_hand_only_cleans_up() {
    let (installed, _) = replaced();
    let by_hand = crate::update::release::Version::parse("9.9.0").unwrap();
    let start = at_start(&installed.places, by_hand);
    assert_eq!(start.banner, None);
    assert!(start.clean_up.unwrap().run());
    installed.assert_all("new", "by hand");
    assert_eq!(installed.leftovers(), Vec::<String>::new());
    assert!(!installed.places.pending.exists());
}

#[test]
fn the_clean_up_leaves_the_files_to_a_watcher_that_undid_the_update() {
    let (installed, pending) = replaced();
    let start = at_start(&installed.places, new_version());
    let clean_up: CleanUp = start.clean_up.unwrap();
    assert_eq!(clean_up.watcher_pid(), std::process::id());
    let disk = Stoppable::goes_off_before(5);
    disk.run(|disk| undo_on(disk, &installed.places, &pending, REASON));
    let before = installed.leftovers();
    assert!(!clean_up.run());
    assert_eq!(installed.leftovers(), before);
    assert_eq!(recover(&installed, "after the clean-up").age, "old");
}

#[test]
fn the_last_copy_of_a_file_is_never_deleted() {
    let (installed, _) = replaced();
    std::fs::remove_file(installed.file("LICENSE")).unwrap();
    let start = at_start(&installed.places, new_version());
    assert!(!start.clean_up.unwrap().run());
    assert_eq!(installed.leftovers(), ["LICENSE.old"]);
}

#[test]
fn the_note_is_read_as_this_version_writes_it() {
    // Every later release must read this text (docs/spec.md, "Rules for every later release").
    let text = format!(
        "{{\"from\":\"{OLD_VERSION}\",\"to\":\"{NEW_VERSION}\",\"app_dir\":\"C:\\\\PenSSH\",\
         \"watcher_pid\":7,\"failed\":null,\"shown\":false}}"
    );
    let pending = Pending {
        from: old_version(),
        to: new_version(),
        app_dir: r"C:\PenSSH".into(),
        watcher_pid: 7,
        failed: None,
        shown: false,
    };
    assert_eq!(serde_json::to_string(&pending).unwrap(), text);
    assert_eq!(serde_json::from_str::<Pending>(&text).unwrap(), pending);
}

#[test]
fn a_power_loss_after_any_operation_of_a_rollback_is_repaired() {
    let app_is_busy = |operation: &Operation| operation.renames("penssh.exe.new", "penssh.exe");
    let notices_are_busy = |operation: &Operation| {
        operation.renames("THIRD-PARTY-NOTICES.html", "THIRD-PARTY-NOTICES.html.old")
    };
    // LICENSE goes back as a copy.
    let old_license_is_locked = |operation: &Operation| {
        operation.renames("penssh.exe", "penssh.exe.old")
            || operation.renames("LICENSE.old", "LICENSE")
    };
    let refusals: [&dyn Fn(&Operation) -> bool; 3] =
        [&app_is_busy, &notices_are_busy, &old_license_is_locked];
    // Only the first one fails after the old penssh.exe has moved away. It is missing from then,
    // through five attempts, to its way back.
    for (refuse, expected_missing) in refusals.into_iter().zip([6, 0, 0]) {
        let mut times_missing = 0;
        let mut number = 0;
        loop {
            let installed = Installed::new();
            let disk = Stoppable::goes_off_before(number).and_refusing(refuse);
            let result = disk.run(|disk| {
                replace_on(disk, &installed.places, &new_zip(), old_version(), &answers)
            });
            if let Some(result) = result {
                assert!(result.is_err());
                installed.assert_all("old", "rolled back");
                assert_eq!(installed.leftovers(), Vec::<String>::new());
                assert!(!installed.places.pending.exists());
                break;
            }
            let recovery = recover(&installed, &format!("rollback, before operation {number}"));
            assert_eq!(recovery.age, "old");
            times_missing += u32::from(recovery.was_missing);
            number += 1;
        }
        assert!(number > 7 + 2, "it went off during the rollback too");
        assert_eq!(times_missing, expected_missing);
    }
}

#[test]
fn equal_paths_are_the_same_folder_even_when_windows_cannot_resolve_them() {
    use super::is_same_folder;
    use std::path::Path;
    let unresolved = Path::new(r"Q:\no such drive\PenSSH");
    assert!(is_same_folder(unresolved, unresolved));
    assert!(!is_same_folder(unresolved, Path::new(r"Q:\another")));
}
