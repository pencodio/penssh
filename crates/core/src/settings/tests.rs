//! Unit tests of this module.

use super::{
    DEFAULT_PARALLEL, LockAfter, SettingsChange, SettingsWriter, parse, read, read_at_start, save,
};
use crate::terminal::TerminalKind;
use std::path::PathBuf;

/// A fresh folder under the system temp folder, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        let path = std::env::temp_dir().join(format!(
            "penssh-settings-test-{}",
            crate::profiles::new_id(&[])
        ));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_dialog_and_the_path_record_write_at_once_without_losing_a_value() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    let rounds = 40;
    let dialog_path = path.clone();
    let dialog = std::thread::spawn(move || {
        for round in 0..rounds {
            let lock_after = if round % 2 == 0 {
                LockAfter::Hours4
            } else {
                LockAfter::Minutes15
            };
            super::save_change(
                &dialog_path,
                &SettingsChange {
                    lock_after: Some(lock_after),
                    default_terminal: Some(Some(TerminalKind::Pwsh)),
                },
            )
            .unwrap();
        }
    });
    let rows_path = path.clone();
    let rows = std::thread::spawn(move || {
        for round in 0..rounds {
            let folders = vec![PathBuf::from(format!(r"D:\PenSSH-{round}\cli"))];
            super::save_path_folders(&rows_path, &folders).unwrap();
        }
    });
    dialog.join().unwrap();
    rows.join().unwrap();
    // Each writer's last value is there: neither wrote over the other's.
    let settings = read(Some(&path));
    assert_eq!(settings.lock_after, Some(LockAfter::Minutes15));
    assert_eq!(settings.default_terminal, Some(TerminalKind::Pwsh));
    assert_eq!(
        super::read_path_folders(&path),
        [PathBuf::from(format!(r"D:\PenSSH-{}\cli", rounds - 1))]
    );
    // No temporary file is left.
    let names: Vec<String> = std::fs::read_dir(&folder.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["settings.toml"]);
}

#[test]
fn a_missing_file_or_key_means_four() {
    let folder = Folder::new();
    let missing = read(Some(&folder.0.join("settings.toml")));
    assert_eq!(missing.transfers.parallel, DEFAULT_PARALLEL);
    assert_eq!(missing.warning, None);
    assert_eq!(missing.lock_after, None);
    assert_eq!(missing.default_terminal, None);
    assert_eq!(read(None).transfers.parallel, DEFAULT_PARALLEL);

    let empty = parse("", "settings.toml");
    assert_eq!(empty.transfers.parallel, DEFAULT_PARALLEL);
    assert_eq!(empty.warning, None);
    let other = parse("[transfers]\nother = 1\n", "settings.toml");
    assert_eq!(other.transfers.parallel, DEFAULT_PARALLEL);
    assert_eq!(other.warning, None);
}

#[test]
fn a_value_from_one_to_eight_is_used() {
    for parallel in 1..=8 {
        let read = parse(
            &format!("[transfers]\nparallel = {parallel}  # 1 to 8\n"),
            "settings.toml",
        );
        assert_eq!(read.transfers.parallel, parallel);
        assert_eq!(read.warning, None);
    }
}

#[test]
fn a_value_out_of_range_means_four_with_a_warning() {
    for text in [
        "[transfers]\nparallel = 0\n",
        "[transfers]\nparallel = 9\n",
        "[transfers]\nparallel = -2\n",
        "[transfers]\nparallel = \"six\"\n",
    ] {
        let read = parse(text, "settings.toml");
        assert_eq!(read.transfers.parallel, DEFAULT_PARALLEL, "{text}");
        let warning = read.warning.unwrap_or_default();
        assert!(warning.contains("from 1 to 8"), "{warning}");
    }
    let broken = parse("[transfers\nparallel = 2\n", "settings.toml");
    assert_eq!(broken.transfers.parallel, DEFAULT_PARALLEL);
    assert!(broken.warning.is_some());
}

#[test]
fn a_file_on_disk_is_read() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    std::fs::write(&path, "[transfers]\nparallel = 2\n").unwrap();
    let read = read(Some(&path));
    assert_eq!(read.transfers.parallel, 2);
}

#[test]
fn the_lock_time_and_the_default_terminal_are_read() {
    let read = parse(
        "[keys]\nlock_after = \"never\"\n\n[terminal]\ndefault = \"pwsh\"\n",
        "settings.toml",
    );
    assert_eq!(read.lock_after, Some(LockAfter::Never));
    assert_eq!(read.default_terminal, Some(TerminalKind::Pwsh));
    assert_eq!(read.warning, None);

    // Values PenSSH does not know fall back to the defaults.
    let unknown = parse(
        "[keys]\nlock_after = \"2h\"\n\n[terminal]\ndefault = \"cmd\"\n",
        "settings.toml",
    );
    assert_eq!(unknown.lock_after, None);
    assert_eq!(unknown.default_terminal, None);
}

#[test]
fn saving_writes_the_three_values_and_keeps_the_others() {
    let folder = Folder::new();
    let path = folder.0.join("sub").join("settings.toml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        "# my notes\n[transfers]\nparallel = 6  # faster\nother = \"kept\"\n\n[later]\nx = 1\n",
    )
    .unwrap();
    save(&path, LockAfter::Minutes15, Some(TerminalKind::Powershell)).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("# my notes"), "{text}");
    let again = read(Some(&path));
    assert_eq!(again.transfers.parallel, 6);
    assert_eq!(again.lock_after, Some(LockAfter::Minutes15));
    assert_eq!(again.default_terminal, Some(TerminalKind::Powershell));
    assert!(text.contains("other = \"kept\""), "{text}");
    assert!(text.contains("[later]"), "{text}");
    assert!(text.contains("lock_after = \"15m\""), "{text}");
    assert!(text.contains("default = \"powershell\""), "{text}");

    // "Until PenSSH closes" is stored as `never`; no default terminal takes the key out.
    save(&path, LockAfter::Never, None).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("lock_after = \"never\""), "{text}");
    assert_eq!(read(Some(&path)).default_terminal, None);

    // A missing file is made, folder and all.
    let fresh = folder.0.join("new").join("settings.toml");
    save(
        &fresh,
        LockAfter::Hours4,
        Some(TerminalKind::WindowsTerminal),
    )
    .unwrap();
    let read_fresh = read(Some(&fresh));
    assert_eq!(read_fresh.lock_after, Some(LockAfter::Hours4));
    assert_eq!(
        read_fresh.default_terminal,
        Some(TerminalKind::WindowsTerminal)
    );
    assert_eq!(read_fresh.transfers.parallel, DEFAULT_PARALLEL);
}

#[test]
fn a_broken_file_is_never_overwritten() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    std::fs::write(&path, "[keys\nlock_after = ").unwrap();
    let error = save(&path, LockAfter::Hour1, None).unwrap_err();
    assert!(error.contains("does not overwrite it"), "{error}");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "[keys\nlock_after = "
    );
}

#[test]
fn the_lock_time_is_taken_from_keys_toml_once() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    let keys = folder.0.join("keys.toml");
    let keys_text = "lock_after = \"4h\"\n\n[[key]]\npath = \"~/.ssh/a\"\n";
    std::fs::write(&keys, keys_text).unwrap();
    std::fs::write(&path, "[transfers]\nparallel = 3\n").unwrap();

    let first = read_at_start(Some(&path), Some(&keys));
    assert_eq!(first.lock_after, Some(LockAfter::Hours4));
    assert_eq!(first.transfers.parallel, 3);
    let written = read(Some(&path));
    assert_eq!(written.lock_after, Some(LockAfter::Hours4));
    assert_eq!(written.transfers.parallel, 3);
    // keys.toml is left as it is.
    assert_eq!(std::fs::read_to_string(&keys).unwrap(), keys_text);

    // Once settings.toml has a value, keys.toml no longer counts.
    save(&path, LockAfter::Minutes15, None).unwrap();
    let later = read_at_start(Some(&path), Some(&keys));
    assert_eq!(later.lock_after, Some(LockAfter::Minutes15));
    assert_eq!(read(Some(&path)).lock_after, Some(LockAfter::Minutes15));
}

#[test]
fn nothing_is_copied_without_a_lock_time_in_keys_toml() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    let keys = folder.0.join("keys.toml");

    // No keys.toml: no settings.toml is made.
    let none = read_at_start(Some(&path), Some(&keys));
    assert_eq!(none.lock_after, None);
    assert!(!path.exists());

    // keys.toml without lock_after: nothing to copy.
    std::fs::write(&keys, "[[key]]\npath = \"~/.ssh/a\"\n").unwrap();
    assert_eq!(read_at_start(Some(&path), Some(&keys)).lock_after, None);
    assert!(!path.exists());

    // A broken settings.toml is not overwritten by the copy.
    std::fs::write(&keys, "lock_after = \"15m\"\n").unwrap();
    std::fs::write(&path, "[keys").unwrap();
    let broken = read_at_start(Some(&path), Some(&keys));
    assert_eq!(broken.lock_after, None);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[keys");
}

#[test]
fn the_writer_saves_changes_in_order_off_the_calling_thread() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    std::fs::write(&path, "[terminal]\ndefault = \"pwsh\"\n").unwrap();
    let (done, saves) = std::sync::mpsc::channel();
    let notify = std::sync::Arc::new(move || {
        let _ = done.send(());
    });
    let writer = SettingsWriter::start(path.clone(), notify);
    writer.save(SettingsChange {
        lock_after: Some(LockAfter::Minutes15),
        default_terminal: None,
    });
    writer.save(SettingsChange {
        lock_after: Some(LockAfter::Hours4),
        default_terminal: None,
    });
    for _ in 0..2 {
        saves
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    }
    assert_eq!(writer.take_error(), None);
    let saved = read(Some(&path));
    assert_eq!(saved.lock_after, Some(LockAfter::Hours4));
    // A change without a terminal keeps the saved one.
    assert_eq!(saved.default_terminal, Some(TerminalKind::Pwsh));

    // A failed save is reported once.
    std::fs::write(&path, "[keys").unwrap();
    writer.save(SettingsChange {
        lock_after: Some(LockAfter::Hour1),
        default_terminal: Some(None),
    });
    saves
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let error = writer.take_error().unwrap();
    assert!(error.contains("does not overwrite it"), "{error}");
    assert_eq!(writer.take_error(), None);
}

#[test]
fn dropping_the_writer_saves_the_changes_already_sent() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    // Each save takes a while, as on a slow disk.
    let notify = std::sync::Arc::new(|| {
        std::thread::sleep(std::time::Duration::from_millis(200));
    });
    let writer = SettingsWriter::start(path.clone(), notify);
    writer.save(SettingsChange {
        lock_after: Some(LockAfter::Minutes15),
        default_terminal: None,
    });
    writer.save(SettingsChange {
        lock_after: Some(LockAfter::Hours4),
        default_terminal: None,
    });
    // PenSSH quits right away.
    drop(writer);
    assert_eq!(read(Some(&path)).lock_after, Some(LockAfter::Hours4));
}

#[test]
fn lock_times_have_labels_and_durations() {
    assert_eq!(LockAfter::Hour1.label(), "1 hour");
    assert_eq!(LockAfter::Never.label(), "Until PenSSH closes");
    assert_eq!(LockAfter::default(), LockAfter::Hour1);
    assert_eq!(LockAfter::Never.duration(), None);
    assert_eq!(
        LockAfter::Minutes15.duration(),
        Some(std::time::Duration::from_secs(900))
    );
}

#[test]
fn the_daily_update_check_is_on_until_the_user_turns_it_off() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    assert!(super::read_daily_check(&path));
    std::fs::write(&path, "[updates]\ndaily_check = \"no\"\n").unwrap();
    assert!(super::read_daily_check(&path));

    std::fs::write(&path, "[transfers]\nparallel = 6\n").unwrap();
    super::save_daily_check(&path, false).unwrap();
    assert!(!super::read_daily_check(&path));
    save(&path, LockAfter::Hours4, None).unwrap();
    assert!(!super::read_daily_check(&path));
    assert_eq!(read(Some(&path)).transfers.parallel, 6);
    super::save_daily_check(&path, true).unwrap();
    assert!(super::read_daily_check(&path));
}

#[test]
fn a_file_that_cannot_be_read_never_starts_the_daily_update_check() {
    let folder = Folder::new();
    let path = folder.0.join("settings.toml");
    std::fs::write(&path, "[updates]\ndaily_check = false\n[keys").unwrap();
    assert!(!super::read_daily_check(&path));
    std::fs::write(&path, b"\xff\xfe").unwrap();
    assert!(!super::read_daily_check(&path));
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(!super::read_daily_check(&path));
}
