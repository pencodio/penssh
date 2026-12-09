//! The few Win32 calls the UI needs that egui and winit do not offer.

use windows_sys::Win32::Foundation::{POINT, SYSTEMTIME};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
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

/// Gives the local time of day for the Log tab: "12:41:07".
///
/// @return the time.
pub fn local_time_of_day() -> String {
    let mut time = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY: GetLocalTime only writes to the SYSTEMTIME we pass, which lives for the whole call.
    unsafe { GetLocalTime(&raw mut time) };
    format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond)
}
