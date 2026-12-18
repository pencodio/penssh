//! Unit tests of this module.

use super::*;

const MINIMUMS: WindowMinimums = WindowMinimums {
    main: Size {
        width: 900.0,
        height: 600.0,
    },
    sftp: Size {
        width: 1100.0,
        height: 640.0,
    },
};

fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn monitor(work_area: Rect, scale: f32, primary: bool) -> Monitor {
    Monitor {
        work_area,
        scale,
        primary,
    }
}

/// The primary monitor: 1920x1080 with a taskbar of 40 px at the bottom.
fn primary() -> Monitor {
    monitor(rect(0, 0, 1920, 1040), 1.0, true)
}

/// A window with a 30x40 px frame at scale 1: outer 1000x700, inner 970x660.
fn saved_at(x: i32, y: i32) -> SavedWindow {
    SavedWindow {
        x,
        y,
        outer_width: 1000,
        outer_height: 700,
        width: 970.0,
        height: 660.0,
        scale: 1.0,
        maximized: false,
    }
}

/// A saved window that is above both minimums, so reading it back changes nothing.
fn roomy(x: i32, y: i32) -> SavedWindow {
    SavedWindow {
        outer_width: 1130,
        width: 1100.0,
        ..saved_at(x, y)
    }
}

const SMALL: Size = Size {
    width: 900.0,
    height: 600.0,
};

fn placed(saved: Option<&SavedWindow>, monitors: &[Monitor]) -> Placement {
    place(saved, monitors, SMALL, SMALL)
}

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(name: &str) -> TempFolder {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "penssh-layout-{name}-{}-{unique}",
            std::process::id()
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

#[test]
fn the_file_is_written_and_read_back() {
    let layout = WindowLayout {
        main: Some(SavedWindow {
            x: -312,
            y: 140,
            outer_width: 1414,
            outer_height: 925,
            width: 1100.5,
            height: 700.0,
            scale: 1.25,
            maximized: true,
        }),
        sftp: Some(roomy(10, 20)),
        hosts: HostColumns {
            name_width: 210.5,
            login_width: 96.0,
        },
        sftp_panel: SftpPanel {
            bottom_height: 233.5,
        },
    };
    let text = layout.to_toml();
    assert!(text.starts_with(
        "# Window positions of PenSSH. Written by PenSSH; delete the file to reset them.\n"
    ));
    assert!(text.contains("[main]") && text.contains("[sftp]") && text.contains("[hosts]"));
    assert!(text.contains("[sftp_panel]"));
    assert_eq!(WindowLayout::from_toml(&text, &MINIMUMS), Ok(layout));
}

#[test]
fn a_missing_file_is_defaults_without_a_warning() {
    let folder = TempFolder::new("missing");
    let result = read_layout(Some(&folder.0.join("windows.toml")), &MINIMUMS);
    assert_eq!(result.layout, WindowLayout::default());
    assert_eq!(result.error, None);
    assert_eq!(read_layout(None, &MINIMUMS).error, None);
}

#[test]
fn a_broken_file_is_defaults_and_a_warning_with_the_path() {
    let folder = TempFolder::new("broken");
    let path = folder.0.join("windows.toml");
    std::fs::write(&path, "[main\nx = = 1").unwrap();
    let result = read_layout(Some(&path), &MINIMUMS);
    assert_eq!(result.layout, WindowLayout::default());
    let error = result.error.unwrap();
    assert!(
        error.starts_with(&format!("{}: ", path.display())),
        "{error}"
    );
    assert!(error.ends_with('.'), "{error}");
    // Bytes that are not text.
    std::fs::write(&path, [0xff, 0xfe, 0x00, 0x80]).unwrap();
    let result = read_layout(Some(&path), &MINIMUMS);
    assert_eq!(result.layout, WindowLayout::default());
    assert!(result.error.is_some());
}

#[test]
fn a_wrong_value_in_sftp_keeps_main() {
    let good = saved_at(1, 2);
    let mut text = WindowLayout {
        main: Some(good),
        sftp: Some(good),
        hosts: HostColumns::default(),
        sftp_panel: SftpPanel::default(),
    }
    .to_toml();
    text = text.replace("[sftp]\nx = 1", "[sftp]\nx = \"left\"");
    let layout = WindowLayout::from_toml(&text, &MINIMUMS).unwrap();
    assert_eq!(layout.main, Some(good));
    assert_eq!(layout.sftp, None);
}

#[test]
fn bad_numbers_and_missing_keys_drop_only_that_entry() {
    let cases = [
        "scale = 0.0",
        "scale = -1.0",
        "width = 0.0",
        "width = nan",
        "outer_height = 0",
        "maximized = 1",
    ];
    for bad_line in cases {
        let key = bad_line.split(' ').next().unwrap();
        let mut text = String::new();
        let good = WindowLayout {
            main: Some(saved_at(0, 0)),
            sftp: None,
            hosts: HostColumns::default(),
            sftp_panel: SftpPanel::default(),
        }
        .to_toml();
        for line in good.lines() {
            if line.starts_with(&format!("{key} =")) {
                text.push_str(bad_line);
            } else {
                text.push_str(line);
            }
            text.push('\n');
        }
        text.push_str("[sftp]\nx = 5\n");
        let layout = WindowLayout::from_toml(&text, &MINIMUMS).unwrap();
        assert_eq!(layout.main, None, "{bad_line}");
        assert_eq!(layout.sftp, None, "missing keys: {bad_line}");
    }
}

#[test]
fn sizes_below_the_minimum_are_raised() {
    let mut small = saved_at(0, 0);
    small.width = 500.0;
    small.height = 300.0;
    small.outer_width = 530;
    small.outer_height = 340;
    let layout = WindowLayout {
        main: Some(small),
        sftp: Some(small),
        hosts: HostColumns::default(),
        sftp_panel: SftpPanel::default(),
    };
    let read = WindowLayout::from_toml(&layout.to_toml(), &MINIMUMS).unwrap();
    let main = read.main.unwrap();
    assert_eq!((main.width, main.height), (900.0, 600.0));
    assert_eq!((main.outer_width, main.outer_height), (930, 640));
    let sftp = read.sftp.unwrap();
    assert_eq!((sftp.width, sftp.height), (1100.0, 640.0));
}

#[test]
fn unknown_tables_and_keys_are_ignored() {
    let mut text = WindowLayout {
        main: Some(saved_at(3, 4)),
        sftp: None,
        hosts: HostColumns::default(),
        sftp_panel: SftpPanel::default(),
    }
    .to_toml();
    text.push_str("future = true\n[terminal]\nx = 1\n");
    let layout = WindowLayout::from_toml(&text, &MINIMUMS).unwrap();
    assert_eq!(layout.main, Some(saved_at(3, 4)));
}

/// Reads a file that holds only the given `[hosts]` lines.
fn hosts_from(lines: &str) -> HostColumns {
    let text = format!("[hosts]\n{lines}\n");
    WindowLayout::from_toml(&text, &MINIMUMS).unwrap().hosts
}

#[test]
fn host_columns_without_the_table_are_the_defaults() {
    let layout = WindowLayout::from_toml("", &MINIMUMS).unwrap();
    assert_eq!(layout.hosts, HostColumns::default());
    assert_eq!(
        HostColumns::default(),
        HostColumns {
            name_width: 136.0,
            login_width: 124.0,
        }
    );
}

#[test]
fn a_wrong_host_column_width_gives_only_that_default() {
    let cases = [
        "",
        "name_width = \"wide\"",
        "name_width = nan",
        "name_width = inf",
        "name_width = 79.9",
        "name_width = -200",
    ];
    for name_line in cases {
        let hosts = hosts_from(&format!("{name_line}\nlogin_width = 150"));
        assert_eq!(hosts.name_width, 136.0, "{name_line}");
        assert_eq!(hosts.login_width, 150.0, "{name_line}");
    }
    let hosts = hosts_from("name_width = 80\nlogin_width = true");
    assert_eq!(hosts.name_width, HOST_COLUMN_MIN_WIDTH);
    assert_eq!(hosts.login_width, 124.0);
}

#[test]
fn a_too_large_host_column_width_is_held_at_the_maximum() {
    let hosts = hosts_from("name_width = 2000.5\nlogin_width = 1e30");
    assert_eq!(hosts.name_width, HOST_COLUMN_MAX_WIDTH);
    assert_eq!(hosts.login_width, HOST_COLUMN_MAX_WIDTH);
    assert_eq!(hosts_from("name_width = 2000").name_width, 2000.0);
}

#[test]
fn a_broken_hosts_table_keeps_main_and_sftp() {
    let good = saved_at(5, 6);
    let text = WindowLayout {
        main: Some(good),
        sftp: Some(roomy(7, 8)),
        hosts: HostColumns::default(),
        sftp_panel: SftpPanel::default(),
    }
    .to_toml();
    let start = text.find("\n[hosts]").unwrap();
    for broken in ["\nhosts = 5\n", "\n[hosts]\nname_width = [1, 2]\n"] {
        let text = format!("{}{broken}", &text[..start]);
        let layout = WindowLayout::from_toml(&text, &MINIMUMS).unwrap();
        assert_eq!(layout.main, Some(good), "{broken}");
        assert_eq!(layout.sftp, Some(roomy(7, 8)), "{broken}");
        assert_eq!(layout.hosts, HostColumns::default(), "{broken}");
    }
}

#[test]
fn no_entry_is_centred_on_the_primary_work_area() {
    let second = monitor(rect(1920, 0, 1920, 1080), 1.0, false);
    let result = placed(None, &[second, primary()]);
    let (width, height) = result.outer_size;
    assert_eq!(
        result.position,
        Some(((1920 - width) / 2, (1040 - height) / 2))
    );
    assert!(!result.maximized);
    assert_eq!(result.inner_size, SMALL);
}

#[test]
fn a_window_on_a_monitor_that_is_gone_moves_to_the_primary() {
    let result = placed(Some(&saved_at(2500, 100)), &[primary()]);
    assert_eq!(result.position, Some((920, 100)));
}

#[test]
fn half_off_the_right_edge_is_kept_and_three_quarters_is_moved() {
    let kept = placed(Some(&saved_at(1400, 100)), &[primary()]);
    assert_eq!(kept.position, Some((1400, 100)));
    let moved = placed(Some(&saved_at(1670, 100)), &[primary()]);
    assert_eq!(moved.position, Some((920, 100)));
}

#[test]
fn a_title_bar_above_the_top_edge_is_moved() {
    let result = placed(Some(&saved_at(100, -300)), &[primary()]);
    assert_eq!(result.position, Some((100, 0)));
}

#[test]
fn a_window_across_two_monitors_is_kept() {
    let second = monitor(rect(1920, 0, 1920, 1040), 1.0, false);
    let result = placed(Some(&saved_at(1500, 100)), &[primary(), second]);
    assert_eq!(result.position, Some((1500, 100)));
}

#[test]
fn a_window_bigger_than_the_work_area_is_shrunk() {
    let mut huge = saved_at(-50, -50);
    huge.outer_width = 3000;
    huge.outer_height = 2000;
    huge.width = 2970.0;
    huge.height = 1960.0;
    let result = placed(Some(&huge), &[primary()]);
    assert_eq!(result.position, Some((0, 0)));
    assert_eq!(result.outer_size, (1920, 1040));
    assert_eq!(
        result.inner_size,
        Size {
            width: 1890.0,
            height: 1000.0
        }
    );
}

#[test]
fn a_minimum_bigger_than_the_work_area_sits_at_the_top_left() {
    let mut huge = saved_at(500, 500);
    huge.outer_width = 3000;
    huge.outer_height = 2000;
    huge.width = 2970.0;
    huge.height = 1960.0;
    let minimum = Size {
        width: 2000.0,
        height: 1200.0,
    };
    let result = place(Some(&huge), &[primary()], minimum, minimum);
    assert_eq!(result.position, Some((0, 0)));
    assert_eq!(result.inner_size, minimum);
}

#[test]
fn the_pixel_size_follows_the_new_monitor_scale() {
    let big = monitor(rect(0, 0, 3840, 2080), 1.5, true);
    let result = placed(Some(&saved_at(100, 100)), &[big]);
    assert_eq!(result.position, Some((100, 100)));
    assert_eq!(result.outer_size, (1500, 1050));
    assert_eq!(
        result.inner_size,
        Size {
            width: 970.0,
            height: 660.0
        }
    );
    assert_eq!(result.scale, 1.5);
}

#[test]
fn a_taskbar_on_the_left_moves_the_work_area() {
    let left_taskbar = monitor(rect(48, 0, 1872, 1080), 1.0, true);
    let centred = placed(None, &[left_taskbar]);
    let (width, height) = centred.outer_size;
    assert_eq!(
        centred.position,
        Some((48 + (1872 - width) / 2, (1080 - height) / 2))
    );
    let moved = placed(Some(&saved_at(-600, 100)), &[left_taskbar]);
    assert_eq!(moved.position, Some((48, 100)));
}

#[test]
fn monitors_left_of_and_above_the_primary_have_negative_coordinates() {
    let left = monitor(rect(-1920, 0, 1920, 1080), 1.0, false);
    let above = monitor(rect(0, -1080, 1920, 1080), 1.0, false);
    let all = [primary(), left, above];
    assert_eq!(
        placed(Some(&saved_at(-1500, 100)), &all).position,
        Some((-1500, 100))
    );
    assert_eq!(
        placed(Some(&saved_at(300, -900)), &all).position,
        Some((300, -900))
    );
    // The left monitor is unplugged: the window comes back inside the primary.
    assert_eq!(
        placed(Some(&saved_at(-1500, 100)), &[primary()]).position,
        Some((0, 100))
    );
}

#[test]
fn the_invisible_border_at_an_edge_is_kept() {
    let at_left = placed(Some(&saved_at(-7, 100)), &[primary()]);
    assert_eq!(at_left.position, Some((-7, 100)));
    let at_bottom_right = placed(Some(&saved_at(1927 - 1000, 1047 - 700)), &[primary()]);
    assert_eq!(at_bottom_right.position, Some((927, 347)));
}

#[test]
fn maximized_stays_maximized_with_a_moved_normal_rectangle() {
    let mut saved = saved_at(2500, 100);
    saved.maximized = true;
    let result = placed(Some(&saved), &[primary()]);
    assert!(result.maximized);
    assert_eq!(result.position, Some((920, 100)));
}

#[test]
fn without_monitors_the_saved_position_is_used_as_it_is() {
    let result = placed(Some(&saved_at(2500, -40)), &[]);
    assert_eq!(result.position, Some((2500, -40)));
    assert_eq!(result.outer_size, (1000, 700));
    assert_eq!(placed(None, &[]).position, None);
}

fn placement_at(x: i32, y: i32, scale: f32) -> Placement {
    Placement {
        position: Some((x, y)),
        outer_size: (1000, 700),
        inner_size: SMALL,
        scale,
        maximized: false,
    }
}

#[test]
fn the_cascade_moves_24_points_right_and_down() {
    let newest = rect(100, 100, 1000, 700);
    let one = cascade(&placement_at(0, 0, 1.0), &newest, 1.0, &[primary()]);
    assert_eq!(one.position, Some((124, 124)));
    let big = monitor(rect(0, 0, 3840, 2080), 1.5, true);
    let one_and_a_half = cascade(&placement_at(0, 0, 1.5), &newest, 1.5, &[big]);
    assert_eq!(one_and_a_half.position, Some((136, 136)));
}

#[test]
fn the_cascade_wraps_at_the_right_and_bottom_edge() {
    let at_right = rect(900, 100, 1000, 700);
    let wrapped = cascade(&placement_at(0, 0, 1.0), &at_right, 1.0, &[primary()]);
    assert_eq!(wrapped.position, Some((0, 0)));
    let at_bottom = rect(100, 320, 1000, 700);
    let wrapped = cascade(&placement_at(0, 0, 1.0), &at_bottom, 1.0, &[primary()]);
    assert_eq!(wrapped.position, Some((0, 0)));
    // Exactly touching the edge still fits.
    let touching = rect(896, 316, 1000, 700);
    let fits = cascade(&placement_at(0, 0, 1.0), &touching, 1.0, &[primary()]);
    assert_eq!(fits.position, Some((920, 340)));
}

#[test]
fn a_maximized_placement_is_not_cascaded() {
    let mut maximized = placement_at(5, 6, 1.0);
    maximized.maximized = true;
    let result = cascade(&maximized, &rect(100, 100, 1000, 700), 1.0, &[primary()]);
    assert_eq!(result, maximized);
}

fn sample(at: Instant, x: i32, maximized: bool) -> WindowSample {
    WindowSample {
        outer: Some(rect(x, 100, 1000, 700)),
        inner: Size {
            width: 970.0,
            height: 660.0,
        },
        scale: 1.0,
        maximized,
        at,
    }
}

fn ms(base: Instant, millis: u64) -> Instant {
    base + Duration::from_millis(millis)
}

#[test]
fn a_drag_saves_once_one_second_after_the_last_move() {
    let base = Instant::now();
    let mut tracker = WindowTracker::settled(saved_at(100, 100));
    let mut saved_during_drag = 0;
    for step in 1..=50 {
        let at = ms(base, step * 16);
        tracker.observe(&sample(
            at,
            100 + i32::try_from(step).unwrap_or(0) * 4,
            false,
        ));
        if tracker.take_due(at).is_some() {
            saved_during_drag += 1;
        }
    }
    assert_eq!(saved_during_drag, 0);
    let last = 50 * 16;
    assert_eq!(tracker.take_due(ms(base, last + 999)), None);
    assert_eq!(
        tracker.time_until_due(ms(base, last + 400)),
        Some(Duration::from_millis(600))
    );
    let saved = tracker.take_due(ms(base, last + 1000)).unwrap();
    assert_eq!(saved.x, 300);
    assert_eq!(tracker.take_due(ms(base, last + 5000)), None);
    assert_eq!(tracker.time_until_due(ms(base, last + 5000)), None);
}

#[test]
fn steady_frames_do_not_delay_the_save() {
    let base = Instant::now();
    let mut tracker = WindowTracker::settled(saved_at(100, 100));
    tracker.observe(&sample(base, 200, false));
    tracker.observe(&sample(ms(base, 500), 200, false));
    tracker.observe(&sample(ms(base, 900), 200, false));
    assert!(tracker.take_due(ms(base, 1000)).is_some());
}

#[test]
fn maximize_keeps_the_normal_rectangle() {
    let base = Instant::now();
    let mut tracker = WindowTracker::settled(saved_at(100, 100));
    tracker.observe(&sample(base, 250, false));
    let mut full = sample(ms(base, 100), 0, true);
    full.outer = Some(rect(0, 0, 1920, 1040));
    full.inner = Size {
        width: 1920.0,
        height: 1000.0,
    };
    tracker.observe(&full);
    let saved = tracker.take_due(ms(base, 1100)).unwrap();
    assert!(saved.maximized);
    assert_eq!((saved.x, saved.outer_width), (250, 1000));
    assert_eq!(saved.width, 970.0);
}

#[test]
fn minimize_is_not_a_change() {
    let base = Instant::now();
    let mut tracker = WindowTracker::settled(saved_at(100, 100));
    let mut minimized = sample(base, 0, false);
    minimized.outer = None;
    tracker.observe(&minimized);
    assert_eq!(tracker.take_due(ms(base, 5000)), None);
    assert_eq!(tracker.take_on_close(), None);
}

#[test]
fn close_saves_at_once_and_only_once() {
    let base = Instant::now();
    let mut tracker = WindowTracker::settled(saved_at(100, 100));
    tracker.observe(&sample(base, 400, false));
    assert_eq!(tracker.take_on_close().map(|saved| saved.x), Some(400));
    assert_eq!(tracker.take_on_close(), None);
}

#[test]
fn an_untouched_cascaded_window_saves_nothing_on_close() {
    let base = Instant::now();
    // The cascade asked for 124; on a monitor of another scale the first frames are
    // elsewhere until the position correction lands.
    let mut tracker = WindowTracker::new(saved_at(124, 124));
    tracker.observe(&sample(base, 300, false));
    tracker.observe(&sample(ms(base, 16), 300, false));
    assert_eq!(tracker.take_due(ms(base, 1500)), None);
    tracker.observe(&sample(ms(base, 32), 125, false));
    tracker.observe(&sample(ms(base, 48), 125, false));
    assert_eq!(tracker.take_due(ms(base, 5000)), None);
    assert_eq!(tracker.take_on_close(), None);
}

#[test]
fn a_window_that_never_reaches_its_place_settles_after_ten_frames() {
    let base = Instant::now();
    let mut tracker = WindowTracker::new(saved_at(124, 124));
    for frame in 0..10 {
        tracker.observe(&sample(ms(base, frame * 16), 300, false));
    }
    // The tenth frame counted as the opened layout, so this is no change.
    assert_eq!(tracker.take_on_close(), None);
    tracker.observe(&sample(ms(base, 200), 400, false));
    assert_eq!(tracker.take_on_close().map(|saved| saved.x), Some(400));
}

#[test]
fn a_window_opened_maximized_settles_when_it_is_maximized() {
    let base = Instant::now();
    let mut opened = saved_at(124, 124);
    opened.maximized = true;
    let mut tracker = WindowTracker::new(opened);
    // The first frame is at the normal place but not yet maximized: not settled.
    tracker.observe(&sample(base, 124, false));
    tracker.observe(&sample(ms(base, 16), 0, true));
    assert_eq!(tracker.take_due(ms(base, 5000)), None);
    assert_eq!(tracker.take_on_close(), None);
}

#[test]
fn extreme_values_from_the_file_do_not_overflow() {
    let low = saved_at(i32::MIN, i32::MIN);
    let high = saved_at(i32::MAX, i32::MAX);
    assert!(differs(&low, &high));
    assert!(!differs(&low, &low));
    let mut tracker = WindowTracker::settled(low);
    tracker.observe(&sample(Instant::now(), i32::MAX, false));
    assert!(tracker.take_on_close().is_some());
}

#[test]
fn moving_back_to_where_it_opened_is_not_a_change() {
    let base = Instant::now();
    let mut tracker = WindowTracker::settled(saved_at(100, 100));
    tracker.observe(&sample(base, 300, false));
    tracker.observe(&sample(ms(base, 50), 100, false));
    assert_eq!(tracker.take_due(ms(base, 5000)), None);
    assert_eq!(tracker.take_on_close(), None);
}

#[test]
fn the_saver_writes_the_newest_layout() {
    let folder = TempFolder::new("newest");
    let path = folder.0.join("windows.toml");
    let saver = LayoutSaver::new(path.clone());
    for step in 0..50 {
        saver.save(WindowLayout {
            main: Some(saved_at(step, 0)),
            sftp: None,
            hosts: HostColumns::default(),
            sftp_panel: SftpPanel::default(),
        });
    }
    drop(saver);
    let read = read_layout(Some(&path), &MINIMUMS);
    assert_eq!(read.error, None);
    assert_eq!(read.layout.main.map(|saved| saved.x), Some(49));
}

#[test]
fn dropping_the_saver_writes_what_is_pending() {
    let folder = TempFolder::new("drop");
    let path = folder.0.join("sub").join("windows.toml");
    let saver = LayoutSaver::new(path.clone());
    saver.save(WindowLayout {
        main: None,
        sftp: Some(roomy(7, 8)),
        hosts: HostColumns::default(),
        sftp_panel: SftpPanel::default(),
    });
    drop(saver);
    let read = read_layout(Some(&path), &MINIMUMS);
    assert_eq!(read.layout.sftp, Some(roomy(7, 8)));
    assert!(!path.with_extension("toml.tmp").exists());
}

#[test]
fn a_failed_write_is_reported_once() {
    let folder = TempFolder::new("failed");
    // The "folder" of the file is a file, so every write fails.
    let blocker = folder.0.join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let path = blocker.join("windows.toml");
    let saver = LayoutSaver::new(path.clone());
    let layout = WindowLayout {
        main: Some(saved_at(1, 1)),
        sftp: None,
        hosts: HostColumns::default(),
        sftp_panel: SftpPanel::default(),
    };
    saver.save(layout);
    let first = wait_for_error(&saver).unwrap();
    assert!(
        first.starts_with(&format!("{}: ", path.display())),
        "{first}"
    );
    saver.save(layout);
    saver.save(layout);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(saver.take_error(), None);
}

fn wait_for_error(saver: &LayoutSaver) -> Option<String> {
    for _ in 0..200 {
        if let Some(error) = saver.take_error() {
            return Some(error);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// Reads a file that holds only the given `[sftp_panel]` lines.
fn panel_from(lines: &str) -> SftpPanel {
    let text = format!("[sftp_panel]\n{lines}\n");
    WindowLayout::from_toml(&text, &MINIMUMS)
        .unwrap()
        .sftp_panel
}

#[test]
fn an_old_file_without_the_sftp_panel_table_gets_the_default_height() {
    let layout = WindowLayout::from_toml("[hosts]\nname_width = 150\n", &MINIMUMS).unwrap();
    assert_eq!(layout.sftp_panel.bottom_height, 172.0);
}

#[test]
fn a_wrong_bottom_height_is_the_default() {
    for line in [
        "",
        "bottom_height = \"tall\"",
        "bottom_height = nan",
        "bottom_height = inf",
        "bottom_height = 59",
        "bottom_height = 4001",
        "bottom_height = -5",
    ] {
        assert_eq!(panel_from(line).bottom_height, 172.0, "{line}");
    }
    assert_eq!(panel_from("bottom_height = 240").bottom_height, 240.0);
}
