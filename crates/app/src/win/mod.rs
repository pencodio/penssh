//! The few Win32 calls the UI needs that egui and winit do not offer. The drag of remote rows
//! out to Explorer is in `drag_out`, the monitor list for window positions in `monitors`.

pub mod drag_out;
pub mod monitors;

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// Reads where the mouse pointer is, in physical screen pixels. Used while files are dragged in
/// from Explorer, because winit's drop events carry no position.
///
/// @return x and y, or None when Windows does not say.
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos only writes to the POINT we pass, which lives for the whole call.
    let ok = unsafe { GetCursorPos(&raw mut point) };
    (ok != 0).then_some((point.x, point.y))
}

/// The handle of the foreground window: the main window while
/// someone clicks a button in it. Used as the owner of the UAC prompt, so it opens in front of the app.
///
/// @return the window handle as a number, or 0 when there is none.
pub fn active_window() -> usize {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    // SAFETY: GetForegroundWindow takes no arguments and only reads the window manager state.
    let window = unsafe { GetForegroundWindow() };
    window as usize
}
