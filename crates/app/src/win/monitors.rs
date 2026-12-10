//! The monitors, as Windows reports them: each one's work area (without the taskbar), its scale
//! and whether it is the primary one. Read each time a window opens, because a screen may be
//! unplugged while PenSSH runs. See "Window positions" in `docs/spec.md`.

use penssh_core::window_layout::{Monitor, Rect};
use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows_sys::core::BOOL;

/// The DPI of a monitor at scale 1.
const BASE_DPI: f32 = 96.0;

/// Makes the process per-monitor DPI aware, so Windows reports the monitors in real pixels.
/// Called in `main()` before any window exists; winit makes the same call later, which then fails
/// harmlessly.
pub fn make_dpi_aware() {
    // SAFETY: SetProcessDpiAwarenessContext takes a predefined context value and only changes
    // this process's DPI mode; a failure (already set) changes nothing.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Lists the monitors.
///
/// @return one entry per monitor; empty when Windows could not be asked.
pub fn monitors() -> Vec<Monitor> {
    let mut found: Vec<Monitor> = Vec::new();
    let data = (&raw mut found) as LPARAM;
    // SAFETY: the callback only runs during this call and only writes to `found` through the
    // pointer in `data`, which lives for the whole call. A null DC and clip rectangle ask for
    // every monitor of the virtual screen.
    let ok = unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(add_monitor),
            data,
        )
    };
    if ok == 0 {
        return Vec::new();
    }
    found
}

/// The `EnumDisplayMonitors` callback: adds one monitor to the list.
///
/// @param monitor the monitor's handle.
/// @param _dc unused (no DC was given).
/// @param _rect unused (the monitor's rectangle; the work area is read instead).
/// @param data a pointer to the `Vec<Monitor>` being filled.
/// @return TRUE, so the enumeration goes on even when one monitor cannot be read.
unsafe extern "system" fn add_monitor(
    monitor: HMONITOR,
    _dc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    let Some(entry) = read_monitor(monitor) else {
        return 1;
    };
    let found = data as *mut Vec<Monitor>;
    // SAFETY: `data` is the pointer `monitors()` passed to EnumDisplayMonitors; the Vec lives
    // for the whole enumeration and nothing else touches it meanwhile.
    let found = unsafe { &mut *found };
    found.push(entry);
    1
}

/// Reads one monitor's work area, primary flag and scale.
///
/// @param monitor the monitor's handle.
/// @return the monitor, or None when Windows does not say.
fn read_monitor(monitor: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFO {
        cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).ok()?,
        rcMonitor: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        rcWork: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        dwFlags: 0,
    };
    // SAFETY: GetMonitorInfoW only writes to the MONITORINFO we pass, whose cbSize is set and
    // which lives for the whole call.
    let ok = unsafe { GetMonitorInfoW(monitor, &raw mut info) };
    if ok == 0 {
        return None;
    }
    let mut dpi_x: u32 = 0;
    let mut dpi_y: u32 = 0;
    // SAFETY: GetDpiForMonitor only writes the two numbers we pass, which live for the whole
    // call.
    let result =
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y) };
    Some(Monitor {
        work_area: rect_from_win32(&info.rcWork),
        scale: scale_from_dpi(result >= 0, dpi_x),
        primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
    })
}

/// Turns a Win32 rectangle (edges) into core's rectangle (corner and size).
///
/// @param rect the Win32 rectangle.
/// @return the rectangle; a reversed one gets a size of 0.
fn rect_from_win32(rect: &RECT) -> Rect {
    Rect {
        x: rect.left,
        y: rect.top,
        width: rect.right.saturating_sub(rect.left).max(0),
        height: rect.bottom.saturating_sub(rect.top).max(0),
    }
}

/// Turns a monitor's DPI into its scale.
///
/// @param read whether Windows gave the DPI.
/// @param dpi the DPI.
/// @return DPI / 96, or 1 when the DPI is unknown.
fn scale_from_dpi(read: bool, dpi: u32) -> f32 {
    if !read || dpi == 0 {
        return 1.0;
    }
    dpi as f32 / BASE_DPI
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_win32_rectangle_becomes_a_corner_and_a_size() {
        let rect = RECT {
            left: -1920,
            top: 40,
            right: 0,
            bottom: 1080,
        };
        assert_eq!(
            rect_from_win32(&rect),
            Rect {
                x: -1920,
                y: 40,
                width: 1920,
                height: 1040,
            }
        );
    }

    #[test]
    fn the_scale_is_the_dpi_over_96() {
        assert!((scale_from_dpi(true, 144) - 1.5).abs() < f32::EPSILON);
        assert!((scale_from_dpi(true, 96) - 1.0).abs() < f32::EPSILON);
        assert!((scale_from_dpi(false, 144) - 1.0).abs() < f32::EPSILON);
        assert!((scale_from_dpi(true, 0) - 1.0).abs() < f32::EPSILON);
    }
}
