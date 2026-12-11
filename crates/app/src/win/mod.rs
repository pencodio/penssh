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

/// Flashes the main window's taskbar button until the window comes to the front (docs/spec.md,
/// Milestone 11, "The prompt": when Windows keeps the access dialog behind another window, or
/// PenSSH is minimized).
///
/// @param title the main window's title: "PenSSH".
pub fn flash_taskbar(title: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx,
    };

    let Some(window) = own_window(title) else {
        return;
    };
    let info = FLASHWINFO {
        cbSize: u32::try_from(std::mem::size_of::<FLASHWINFO>()).unwrap_or(0),
        hwnd: window,
        dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
        uCount: 0,
        dwTimeout: 0,
    };
    // SAFETY: the structure is filled in and lives for the call; the handle is a window of
    // this process.
    unsafe {
        FlashWindowEx(&raw const info);
    }
}

/// Finds a top-level window of this process by its title.
///
/// @param title the title.
/// @return the window, or None.
fn own_window(title: &str) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId,
    };

    struct Search {
        pid: u32,
        title: Vec<u16>,
        found: HWND,
    }

    /// Looks at one window.
    ///
    /// @param window the window.
    /// @param search the search, as a pointer.
    /// @return 0 to stop when found, 1 to go on.
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `search` is the pointer to the Search below, alive during EnumWindows.
        let search = unsafe { &mut *(search as *mut Search) };
        let mut pid: u32 = 0;
        // SAFETY: a window handle from EnumWindows; `pid` lives for the call.
        unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
        if pid != search.pid {
            return 1;
        }
        let mut text = [0_u16; 64];
        // SAFETY: the buffer and its length match.
        let length = unsafe { GetWindowTextW(window, text.as_mut_ptr(), 64) };
        let length = usize::try_from(length).unwrap_or(0);
        if text.get(..length) == Some(search.title.as_slice()) {
            search.found = window;
            return 0;
        }
        1
    }

    let mut search = Search {
        pid: std::process::id(),
        title: title.encode_utf16().collect(),
        found: std::ptr::null_mut(),
    };
    // SAFETY: the callback only reads and writes `search`, which outlives the call.
    unsafe { EnumWindows(Some(look), &raw mut search as LPARAM) };
    (!search.found.is_null()).then_some(search.found)
}
