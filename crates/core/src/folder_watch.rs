//! Watching the one local folder a pane shows, with Windows' change notifications
//! (`FindFirstChangeNotificationW`), so the pane can list it again when something in it changes.
//! One thread per watch, blocked while nothing changes; nothing polls. It knows nothing of SFTP:
//! it only says "changed", "gone" or "not followed" (docs/spec.md, Milestone 15, "The watcher").
//!
//! `followable` tells beforehand whether a drive may be watched at all: removable, CD and USB
//! drives are not, so Windows can still remove them safely.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    BusTypeMmc, BusTypeSd, BusTypeUsb, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_NOTIFY_CHANGE,
    FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FindCloseChangeNotification, FindFirstChangeNotificationW,
    FindNextChangeNotification, GetDriveTypeW, OPEN_EXISTING, STORAGE_BUS_TYPE,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

use crate::errors;
use crate::local::{DRIVE_CDROM, DRIVE_REMOVABLE, wide_path};

/// `GetDriveTypeW`: a hard disk or SSD (a USB hard disk too, hence the bus check).
const DRIVE_FIXED: u32 = 3;

/// How long after a change the watch reports it, so a burst of changes gives one report.
const FIRST_REPORT_AFTER: Duration = Duration::from_millis(200);

/// How long after a report the watch waits before it looks at changes again: with
/// [`FIRST_REPORT_AFTER`], at most one report every 500 ms while changes go on.
const QUIET_AFTER_REPORT: Duration = Duration::from_millis(300);

/// The watch thread's stack: it only waits on handles.
const STACK_SIZE: usize = 64 * 1024;

/// What a watch says about its folder. Reports come from the watch's own thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchReport {
    /// Something in the folder changed: list it again.
    Changed,
    /// The folder no longer opens (deleted, renamed, moved) while its drive root still does.
    /// The watch has closed its handles and ended.
    Gone,
    /// The watch could not start, or stopped, while the folder still opens (access denied, a
    /// network server that refuses change notices), or neither the folder nor its drive root
    /// opens (a network drive that went away). The reason is a sentence with its final period.
    /// The watch has closed its handles and ended.
    NotFollowed(String),
}

/// Why a drive is not watched ([`followable`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfollowed {
    /// A removable, CD or USB/SD/MMC drive: an open folder handle would make Windows' "Safely
    /// remove" say the drive is in use.
    Removable,
}

/// A running watch of one folder (not its subfolders). Dropping it ends the watch: its thread
/// closes the handles and ends within a few milliseconds, and no report comes after the drop.
/// The drop does not wait for the thread.
pub struct FolderWatch {
    /// The stop event shared with the thread; None when the watch never started.
    stop: Option<Arc<Stop>>,
}

impl FolderWatch {
    /// Starts watching a folder. Returns at once: the handles are opened on the watch's own
    /// thread, since opening a network folder can take seconds. A watch that cannot start
    /// reports [`WatchReport::NotFollowed`] (from the caller's thread only when Windows refuses
    /// the event or the thread).
    ///
    /// @param folder the folder the pane shows.
    /// @param report called for every report, from the watch thread.
    /// @return the watch; drop it to end it.
    pub fn start(folder: PathBuf, report: impl Fn(WatchReport) + Send + 'static) -> FolderWatch {
        let stop = match Stop::new() {
            Ok(stop) => Arc::new(stop),
            Err(reason) => {
                report(WatchReport::NotFollowed(reason));
                return FolderWatch { stop: None };
            }
        };
        // The report goes through a slot so it can still be called when the thread does not
        // start.
        let slot = Arc::new(Mutex::new(Some(report)));
        let thread_slot = Arc::clone(&slot);
        let thread_stop = Arc::clone(&stop);
        let spawned = std::thread::Builder::new()
            .name("penssh-folder-watch".to_owned())
            .stack_size(STACK_SIZE)
            .spawn(move || {
                let taken = thread_slot
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                drop(thread_slot);
                if let Some(report) = taken {
                    watch(&folder, &thread_stop, &report);
                }
            });
        if let Err(error) = spawned {
            let taken = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(report) = taken {
                report(WatchReport::NotFollowed(errors::io_text(&error)));
            }
            return FolderWatch { stop: None };
        }
        FolderWatch { stop: Some(stop) }
    }
}

impl Drop for FolderWatch {
    fn drop(&mut self) {
        if let Some(stop) = &self.stop {
            stop.set();
        }
    }
}

/// The stop event and the flag that keeps reports from coming after the drop.
struct Stop {
    /// A manual-reset event, set when the watch is dropped.
    event: OwnedHandle,
    /// True once the watch is dropped. Held while a report is delivered, so a drop waits for a
    /// report under way and no report starts after it.
    stopped: Mutex<bool>,
}

impl Stop {
    /// Makes the stop event.
    ///
    /// @return the stop, or the reason as a sentence.
    fn new() -> Result<Stop, String> {
        // A manual-reset event, not set, without a name.
        // SAFETY: no security attributes and no name: plain pointers that may be null.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(errors::io_text(&std::io::Error::last_os_error()));
        }
        // SAFETY: `event` is a valid event handle that nothing else owns.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        Ok(Stop {
            event,
            stopped: Mutex::new(false),
        })
    }

    /// Stops the watch: no report from now on, and the thread wakes up and ends.
    fn set(&self) {
        *self.stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        // SAFETY: the event handle is open for as long as `self` lives.
        unsafe { SetEvent(self.event.as_raw_handle()) };
    }

    /// Delivers a report unless the watch was dropped.
    ///
    /// @param report the caller's report function.
    /// @param what the report.
    fn deliver(&self, report: &impl Fn(WatchReport), what: WatchReport) {
        let stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        if !*stopped {
            report(what);
        }
    }

    /// Waits for a time, or less when the watch is dropped meanwhile.
    ///
    /// @param time how long.
    /// @return true when the watch was dropped.
    fn pause(&self, time: Duration) -> bool {
        let milliseconds = u32::try_from(time.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: the event handle is open for as long as `self` lives.
        let woken = unsafe { WaitForSingleObject(self.event.as_raw_handle(), milliseconds) };
        woken != WAIT_TIMEOUT
    }
}

/// A change notification handle, closed with `FindCloseChangeNotification` when dropped.
struct ChangeHandle(HANDLE);

impl ChangeHandle {
    /// Starts change notifications for one folder, not its subfolders.
    ///
    /// @param folder the folder.
    /// @param filter which changes signal the handle.
    /// @return the handle, or the error.
    fn open(folder: &Path, filter: FILE_NOTIFY_CHANGE) -> std::io::Result<ChangeHandle> {
        let wide = wide_path(folder);
        // SAFETY: `wide` is a NUL-terminated wide string that lives for the whole call.
        let handle = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 0, filter) };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(ChangeHandle(handle))
    }

    /// Asks for the next change after the handle was signalled.
    ///
    /// @return Ok, or the error.
    fn rearm(&self) -> std::io::Result<()> {
        // SAFETY: the handle is open for as long as `self` lives.
        let done = unsafe { FindNextChangeNotification(self.0) };
        if done == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for ChangeHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from FindFirstChangeNotificationW and is closed only here.
        unsafe { FindCloseChangeNotification(self.0) };
    }
}

/// The handles one watch waits on besides the stop event.
struct Handles {
    /// Every change of the folder itself that changes what a listing shows.
    folder: ChangeHandle,
    /// Folder names in the parent, to notice the folder being deleted, renamed or moved. None
    /// for a drive root, and when the parent cannot be watched.
    parent: Option<ChangeHandle>,
}

/// What woke the watch thread.
enum Woken {
    Stop,
    Folder,
    Parent,
    Failed(std::io::Error),
}

/// The watch thread: opens the handles, waits for changes and reports them at the pace above
/// until the watch is dropped, the folder is gone or a wait fails.
///
/// @param folder the folder.
/// @param stop the stop event.
/// @param report the caller's report function.
fn watch(folder: &Path, stop: &Stop, report: &impl Fn(WatchReport)) {
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;
    let folder_handle = match ChangeHandle::open(folder, filter) {
        Ok(handle) => handle,
        Err(error) => {
            stop.deliver(report, WatchReport::NotFollowed(errors::io_text(&error)));
            return;
        }
    };
    // A parent that cannot be watched still leaves the folder's own changes followed.
    let parent = folder
        .parent()
        .and_then(|parent| ChangeHandle::open(parent, FILE_NOTIFY_CHANGE_DIR_NAME).ok());
    let handles = Handles {
        folder: folder_handle,
        parent,
    };
    loop {
        let woken = wait(stop, &handles);
        let folder_changed = matches!(woken, Woken::Folder);
        let rearmed = match woken {
            Woken::Stop => return,
            Woken::Failed(error) => Err(error),
            Woken::Folder => handles.folder.rearm(),
            Woken::Parent => match &handles.parent {
                Some(parent) => parent.rearm(),
                None => Ok(()),
            },
        };
        if let Err(error) = rearmed {
            // Handles first: a folder deleted for good stays "delete pending" until the last
            // handle on it closes.
            drop(handles);
            let what = if opens(folder) {
                WatchReport::NotFollowed(errors::io_text(&error))
            } else {
                gone_report(open_folder(&drive_root(folder)))
            };
            stop.deliver(report, what);
            return;
        }
        if !opens(folder) {
            drop(handles);
            stop.deliver(report, gone_report(open_folder(&drive_root(folder))));
            return;
        }
        // A change of the parent's folder names that leaves the folder there says nothing.
        if !folder_changed {
            continue;
        }
        if stop.pause(FIRST_REPORT_AFTER) {
            return;
        }
        stop.deliver(report, WatchReport::Changed);
        if stop.pause(QUIET_AFTER_REPORT) {
            return;
        }
    }
}

/// Waits until the watch is dropped or one of its folders changes. The stop event comes first,
/// so it wins when several are signalled.
///
/// @param stop the stop event.
/// @param handles the change handles.
/// @return what woke the thread.
fn wait(stop: &Stop, handles: &Handles) -> Woken {
    let mut list: Vec<HANDLE> = vec![stop.event.as_raw_handle(), handles.folder.0];
    if let Some(parent) = &handles.parent {
        list.push(parent.0);
    }
    let count = u32::try_from(list.len()).unwrap_or(0);
    // SAFETY: every handle in the list stays open for the call (`stop` and `handles` outlive it).
    let woken = unsafe { WaitForMultipleObjects(count, list.as_ptr(), 0, INFINITE) };
    if woken == WAIT_FAILED {
        return Woken::Failed(std::io::Error::last_os_error());
    }
    match woken.wrapping_sub(WAIT_OBJECT_0) {
        0 => Woken::Stop,
        1 => Woken::Folder,
        2 => Woken::Parent,
        _ => Woken::Failed(std::io::Error::other(
            "The wait for changes ended unexpectedly.",
        )),
    }
}

/// Whether the folder still opens as a folder. A folder deleted while handles are open on it
/// ("delete pending") does not.
///
/// The folder itself is opened: `std::fs::metadata` falls back to the parent's listing when the
/// open is refused, and that still shows a delete pending folder.
///
/// @param folder the folder.
/// @return true when it opens.
fn opens(folder: &Path) -> bool {
    open_folder(folder).is_ok()
}

/// Opens a folder as [`opens`] does.
///
/// @param folder the folder.
/// @return Ok when it opens as a folder, else the error.
fn open_folder(folder: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let metadata = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .and_then(|opened| opened.metadata())?;
    if metadata.is_dir() {
        Ok(())
    } else {
        Err(std::io::Error::from(std::io::ErrorKind::NotADirectory))
    }
}

/// The drive root of a folder: `C:\`, `\\server\share\`.
///
/// @param folder an absolute local folder.
/// @return the root (the folder itself for a path without one).
fn drive_root(folder: &Path) -> PathBuf {
    folder.ancestors().last().unwrap_or(folder).to_path_buf()
}

/// What a watch reports when its folder no longer opens: [`WatchReport::Gone`], or
/// [`WatchReport::NotFollowed`] when the drive root does not open either (a network drive that
/// went away keeps the pane where it is instead of opening a folder above).
///
/// @param root whether the folder's drive root opens.
/// @return the report.
fn gone_report(root: std::io::Result<()>) -> WatchReport {
    match root {
        Ok(()) => WatchReport::Gone,
        Err(error) => WatchReport::NotFollowed(errors::io_text(&error)),
    }
}

/// Whether a local folder is gone: it does not open while its drive root does (the same rule
/// as [`WatchReport::Gone`]). It opens the folder and its root, so run it on a blocking thread.
///
/// @param folder the folder.
/// @return true when it is gone.
pub fn is_gone(folder: &Path) -> bool {
    !opens(folder) && opens(&drive_root(folder))
}

/// The drive part of a local folder, as [`followable`] takes it and the Log names it: `C:` for a
/// drive letter, `\\server\share` for a network share.
///
/// @param folder an absolute local folder.
/// @return the drive, or None for a path without one.
pub fn drive_of(folder: &Path) -> Option<String> {
    let Some(Component::Prefix(prefix)) = folder.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            Some(format!("{}:", char::from(letter).to_ascii_uppercase()))
        }
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => Some(format!(
            r"\\{}\{}",
            server.to_string_lossy(),
            share.to_string_lossy()
        )),
        Prefix::Verbatim(_) | Prefix::DeviceNS(_) => None,
    }
}

/// Whether a drive may be watched. Asked before a watch starts; it may open the volume, so run
/// it on a blocking thread.
///
/// @param drive `C:`, or a network share (`\\server\share`) as [`drive_of`] gives it.
/// @return Ok, or why the drive is not watched.
pub fn followable(drive: &str) -> Result<(), Unfollowed> {
    let root = crate::secrets::wide(&format!(r"{}\", drive.trim_end_matches('\\')));
    // SAFETY: the root is a NUL-terminated wide string that lives for the whole call.
    let drive_type = unsafe { GetDriveTypeW(root.as_ptr()) };
    let bus = if drive_type == DRIVE_FIXED {
        bus_type(drive)
    } else {
        None
    };
    decide(drive_type, bus)
}

/// The rule of [`followable`], apart from asking Windows.
///
/// @param drive_type what `GetDriveTypeW` says.
/// @param bus the volume's bus type, when known.
/// @return Ok, or why the drive is not watched.
fn decide(drive_type: u32, bus: Option<STORAGE_BUS_TYPE>) -> Result<(), Unfollowed> {
    if drive_type == DRIVE_REMOVABLE || drive_type == DRIVE_CDROM {
        return Err(Unfollowed::Removable);
    }
    match bus {
        Some(bus) if [BusTypeUsb, BusTypeSd, BusTypeMmc].contains(&bus) => {
            Err(Unfollowed::Removable)
        }
        _ => Ok(()),
    }
}

/// Asks the volume of a drive letter which bus its disk is on. The volume is opened with no
/// access rights, so no administrator is needed.
///
/// @param drive `C:`.
/// @return the bus type, or None when the drive is not a letter or the query fails.
fn bus_type(drive: &str) -> Option<STORAGE_BUS_TYPE> {
    let letter = drive.strip_suffix(':').filter(|letter| {
        letter.len() == 1
            && letter
                .chars()
                .all(|character| character.is_ascii_alphabetic())
    })?;
    let volume = crate::secrets::wide(&format!(r"\\.\{letter}:"));
    // SAFETY: the name is a NUL-terminated wide string; the other pointers may be null.
    let raw = unsafe {
        CreateFileW(
            volume.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE || raw.is_null() {
        return None;
    }
    // SAFETY: `raw` is a valid handle that nothing else owns.
    let volume = unsafe { OwnedHandle::from_raw_handle(raw) };
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    // The descriptor is followed by the device's names; 1 KiB holds them, and only its start
    // is read.
    let mut answer = [0_u8; 1024];
    let answer_size = u32::try_from(std::mem::size_of_val(&answer)).unwrap_or(0);
    let query_size = u32::try_from(std::mem::size_of::<STORAGE_PROPERTY_QUERY>()).unwrap_or(0);
    let mut returned = 0_u32;
    // SAFETY: the query and answer buffers live for the call and their sizes are given; no
    // overlapped I/O.
    let done = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            std::ptr::from_ref(&query).cast(),
            query_size,
            answer.as_mut_ptr().cast(),
            answer_size,
            &raw mut returned,
            std::ptr::null_mut(),
        )
    };
    if done == 0 {
        return None;
    }
    let start = std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType);
    let end = start + std::mem::size_of::<STORAGE_BUS_TYPE>();
    if usize::try_from(returned).unwrap_or(0) < end {
        return None;
    }
    let bytes: [u8; 4] = answer.get(start..end)?.try_into().ok()?;
    Some(STORAGE_BUS_TYPE::from_ne_bytes(bytes))
}

#[cfg(test)]
mod tests;
