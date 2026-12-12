//! Closing an SFTP window with work left through its native-window shell (`sftp_viewport`):
//! the close is cancelled, the 2.10 dialog asks, and Close window lets the next close through.

use super::*;
use crate::sftp_viewport::{EventSender, SftpEvent, SftpViewport};
use crate::window_layout::{PlacedWindow, WindowPlaces};
use eframe::egui;
use std::sync::mpsc::{Receiver, channel};

/// The SFTP windows the main window keeps open, and where they send what they hand back.
struct Windows {
    open: Vec<SftpViewport>,
    sender: EventSender,
}

/// A window with a transfer running, shown the way the app shows it. The test context draws
/// the viewport inside the harness's window.
///
/// @return the harness and what the window hands back.
fn busy_window() -> (
    Harness<'static, Windows>,
    Receiver<(egui::ViewportId, SftpEvent)>,
) {
    let (sender, receiver) = channel();
    let mut window = SftpWindow::with_fixtures("web-01");
    window.change_snapshot(|snapshot| snapshot.busy.running = 1);
    let builder = egui::ViewportBuilder::default().with_inner_size([1100.0, 640.0]);
    let place = PlacedWindow::new(WindowPlaces::fixed().place_sftp(None));
    let id = egui::ViewportId::from_hash_of("sftp-close-test");
    let windows = Windows {
        open: vec![SftpViewport::new(id, window, builder, place)],
        sender,
    };
    let harness = Harness::builder()
        .with_size([1300.0, 900.0])
        .with_accessibility_check(false)
        .with_context_setup(crate::ui::fonts::install)
        .build_ui_state(
            |ui, windows: &mut Windows| {
                for open in &windows.open {
                    open.show(ui.ctx(), &windows.sender);
                }
            },
            windows,
        );
    (harness, receiver)
}

/// Asks the window to close, as its title bar x does.
///
/// @param harness the harness.
fn request_close(harness: &mut Harness<'static, Windows>) {
    harness
        .input_mut()
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
}

/// Tells whether the window told the app it closed.
///
/// @param receiver what the window handed back.
/// @return true after a close.
fn closed(receiver: &Receiver<(egui::ViewportId, SftpEvent)>) -> bool {
    receiver
        .try_iter()
        .any(|(_, event)| matches!(event, SftpEvent::Closed))
}

#[test]
fn closing_a_window_with_work_left_asks_and_close_window_lets_it_close() {
    let (mut harness, receiver) = busy_window();
    harness.run_steps(STEPS);

    request_close(&mut harness);
    harness.step();
    let cancelled = harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .is_some_and(|viewport| {
            viewport
                .commands
                .contains(&egui::ViewportCommand::CancelClose)
        });
    assert!(cancelled, "the close is cancelled");
    harness.run_steps(STEPS);
    assert!(!closed(&receiver), "the window stays open");
    assert!(
        harness.query_by_label("Close window").is_some(),
        "2.10 asks"
    );

    harness.get_by_label("Close window").click();
    harness.run_steps(STEPS);
    let confirmed = harness
        .state()
        .open
        .first()
        .and_then(|open| open.with_window(|window| window.close_confirmed()));
    assert_eq!(confirmed, Some(true));
    assert!(
        !closed(&receiver),
        "it closes on the close request that follows"
    );

    // The window's own Close command comes back as a close request.
    request_close(&mut harness);
    harness.step();
    assert!(closed(&receiver), "the app hears of the close");
}
