//! The few Win32 calls the UI needs that egui and winit do not offer. The drag of remote rows
//! out to Explorer is in `drag_out` (its data object in `data_object`), the Windows clipboard of
//! Cut, Copy and Paste in `clipboard`, the monitor list for window positions in `monitors`.

pub mod clipboard;
mod data_object;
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
    use windows_sys::Win32::UI::WindowsAndMessaging::{FLASHW_ALL, FLASHW_TIMERNOFG};

    if let Some(window) = own_windows(title).first() {
        flash(*window, FLASHW_ALL | FLASHW_TIMERNOFG);
    }
}

/// Flashes the taskbar button of an SFTP window until it comes to the front (docs/spec.md,
/// "SFTP windows": a busy window restored after a close from the taskbar, which Windows may keep
/// behind the window in front). Windows of the same title all flash: the title is all that
/// tells the windows apart from here.
///
/// @param title the window's title.
pub fn flash_sftp_taskbar(title: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FLASHW_TIMERNOFG, FLASHW_TRAY};

    for window in own_windows(title) {
        flash(window, FLASHW_TRAY | FLASHW_TIMERNOFG);
    }
}

/// Flashes one window.
///
/// @param window a window of this process.
/// @param flags what flashes and until when (`FLASHW_*`).
fn flash(window: windows_sys::Win32::Foundation::HWND, flags: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FLASHWINFO, FlashWindowEx};

    let info = FLASHWINFO {
        cbSize: u32::try_from(std::mem::size_of::<FLASHWINFO>()).unwrap_or(0),
        hwnd: window,
        dwFlags: flags,
        uCount: 0,
        dwTimeout: 0,
    };
    // SAFETY: the structure is filled in and lives for the call; the handle is a window of
    // this process.
    unsafe {
        FlashWindowEx(&raw const info);
    }
}

/// Finds the top-level windows of this process with a title.
///
/// @param title the title.
/// @return the windows, in the order Windows lists them.
fn own_windows(title: &str) -> Vec<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId,
    };

    struct Search {
        pid: u32,
        title: Vec<u16>,
        found: Vec<HWND>,
    }

    /// Looks at one window.
    ///
    /// @param window the window.
    /// @param search the search, as a pointer.
    /// @return 1 to go on.
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `search` is the pointer to the Search below, alive during EnumWindows.
        let search = unsafe { &mut *(search as *mut Search) };
        let mut pid: u32 = 0;
        // SAFETY: a window handle from EnumWindows; `pid` lives for the call.
        unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
        if pid != search.pid {
            return 1;
        }
        let mut text = [0_u16; 256];
        // SAFETY: the buffer and its length match.
        let length = unsafe { GetWindowTextW(window, text.as_mut_ptr(), 256) };
        let length = usize::try_from(length).unwrap_or(0);
        if text.get(..length) == Some(search.title.as_slice()) {
            search.found.push(window);
        }
        1
    }

    let mut search = Search {
        pid: std::process::id(),
        title: title.encode_utf16().collect(),
        found: Vec::new(),
    };
    // SAFETY: the callback only reads and writes `search`, which outlives the call.
    unsafe { EnumWindows(Some(look), &raw mut search as LPARAM) };
    search.found
}

/// Shows a Windows message box and waits for OK: for the time when PenSSH has no window.
pub fn show_warning(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MessageBoxW,
    };

    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both texts end with a zero and live for the whole call; no window owns the box.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND,
        );
    }
}
