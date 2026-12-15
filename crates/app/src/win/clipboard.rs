// Design screens: none of its own (what it reads shows in the status bar of 2.21 and 2.21b).

//! The Windows clipboard of Cut, Copy and Paste (docs/spec.md, Milestone 13, "Windows
//! clipboard"). Cut and Copy in the local pane put the paths there as Explorer does (`CF_HDROP`
//! with "Preferred DropEffect" copy or move), through OLE with PenSSH's data object, flushed so
//! the data stays after PenSSH closes; in the remote pane they put the server paths as text.
//! Paste reads the files another program copied, and after pasting another program's cut it
//! tells that program PenSSH moves the files itself ("Performed DropEffect" none, "Paste
//! Succeeded" move) and empties the clipboard. Paths only, never file contents.

use std::ffi::c_void;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CLIPBRD_E_CANT_OPEN, GlobalFree, HANDLE};
use windows_sys::Win32::System::Com::{STGMEDIUM, STGMEDIUM_0};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::{
    CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, OleFlushClipboard,
    OleGetClipboard, OleInitialize, OleSetClipboard, OleUninitialize,
};
use windows_sys::Win32::UI::Shell::DragQueryFileW;
use windows_sys::core::HRESULT;

use super::data_object::{
    DataObject, DataObjectTable, MEDIUM_GLOBAL, Offered, data_release, drop_files, global_copy,
    global_format,
};
use crate::sftp::clipboard::system::{ClipboardFiles, SystemClipboard};

/// The registered format that says whether files were copied or cut.
const PREFERRED_EFFECT: &str = "Preferred DropEffect";
/// The registered format a paste target uses to say what it did with the files.
const PERFORMED_EFFECT: &str = "Performed DropEffect";
/// The registered format a paste target uses to say the paste ended.
const PASTE_SUCCEEDED: &str = "Paste Succeeded";
/// How many times the clipboard is tried when another program holds it for a moment.
const OPEN_TRIES: u32 = 5;
/// How long to wait between those tries, in milliseconds.
const OPEN_WAIT_MS: u64 = 10;

/// The real Windows clipboard.
#[derive(Default)]
pub struct WindowsClipboard;

impl SystemClipboard for WindowsClipboard {
    fn sequence(&self) -> u32 {
        // SAFETY: GetClipboardSequenceNumber takes no arguments and only reads a counter.
        unsafe { GetClipboardSequenceNumber() }
    }

    fn put_files(&mut self, files: &ClipboardFiles) -> Result<(), String> {
        let effect = if files.cut {
            DROPEFFECT_MOVE
        } else {
            DROPEFFECT_COPY
        };
        let preferred = registered(PREFERRED_EFFECT)?;
        put(vec![
            Offered {
                format: CF_HDROP,
                bytes: drop_files(&files.paths),
            },
            Offered {
                format: preferred,
                bytes: effect.to_le_bytes().to_vec(),
            },
        ])
    }

    fn put_text(&mut self, text: &str) -> Result<(), String> {
        put(vec![Offered {
            format: CF_UNICODETEXT,
            bytes: unicode_text(text),
        }])
    }

    fn files(&mut self, patient: bool) -> Result<Option<ClipboardFiles>, String> {
        // SAFETY: only asks whether a format is there; the clipboard need not be open.
        if unsafe { IsClipboardFormatAvailable(u32::from(CF_HDROP)) } == 0 {
            return Ok(None);
        }
        let preferred = registered(PREFERRED_EFFECT)?;
        let tries = if patient { OPEN_TRIES } else { 1 };
        let _open = OpenedClipboard::open(tries)?;
        // SAFETY: the clipboard is open; the handle belongs to the clipboard and is only read.
        let list = unsafe { GetClipboardData(u32::from(CF_HDROP)) };
        if list.is_null() {
            return Ok(None);
        }
        let paths = dropped_paths(list);
        if paths.is_empty() {
            return Ok(None);
        }
        // SAFETY: as above.
        let effect = unsafe { GetClipboardData(u32::from(preferred)) };
        let effect = global_bytes(effect)
            .and_then(|bytes| Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?)))
            .unwrap_or(DROPEFFECT_COPY);
        Ok(Some(ClipboardFiles {
            paths,
            cut: is_cut(effect),
        }))
    }

    fn text(&mut self) -> Option<String> {
        // SAFETY: only asks whether a format is there.
        if unsafe { IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT)) } == 0 {
            return None;
        }
        let _open = OpenedClipboard::open(OPEN_TRIES).ok()?;
        // SAFETY: the clipboard is open; the handle belongs to the clipboard and is only read.
        let text = unsafe { GetClipboardData(u32::from(CF_UNICODETEXT)) };
        let bytes = global_bytes(text)?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|unit| *unit != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    fn empty(&mut self, moved: bool) -> Result<(), String> {
        if moved {
            // The program that cut them only hears of it; emptying goes on if it does not.
            let _ = report_moved();
        }
        let _open = OpenedClipboard::open(OPEN_TRIES)?;
        // SAFETY: the clipboard is open (with no owner window, which emptying allows).
        if unsafe { EmptyClipboard() } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }
}

/// The clipboard, open until this is dropped.
struct OpenedClipboard;

impl OpenedClipboard {
    /// Opens the clipboard, trying again for a moment while another program holds it.
    ///
    /// @param tries how many times to try: `OPEN_TRIES` for what the user did, 1 for the read
    ///   of every frame, which must not wait on the UI thread.
    /// @return the open clipboard, or Err with the reason.
    fn open(tries: u32) -> Result<OpenedClipboard, String> {
        let mut tried = 0;
        loop {
            // SAFETY: no owner window: the clipboard is opened for this thread.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                return Ok(OpenedClipboard);
            }
            tried += 1;
            if tried >= tries {
                return Err(std::io::Error::last_os_error().to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(OPEN_WAIT_MS));
        }
    }
}

impl Drop for OpenedClipboard {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard.
        unsafe { CloseClipboard() };
    }
}

/// Puts a data object with these formats on the clipboard and flushes it, so the clipboard
/// keeps a copy of the data and needs nothing more from PenSSH.
///
/// @param offered the formats and their bytes.
/// @return Err with the reason when the clipboard could not be used.
fn put(offered: Vec<Offered>) -> Result<(), String> {
    let _ole = Ole::start()?;
    let data = DataObject::into_com(offered);
    let mut tried = 0;
    let set = loop {
        // SAFETY: `data` is a live data object; the clipboard takes its own reference.
        let set = unsafe { OleSetClipboard(data) };
        tried += 1;
        // A clipboard manager may hold the clipboard for a moment: try again, as for opening.
        if set != CLIPBRD_E_CANT_OPEN || tried >= OPEN_TRIES {
            break set;
        }
        std::thread::sleep(std::time::Duration::from_millis(OPEN_WAIT_MS));
    };
    // SAFETY: gives back the reference `into_com` made.
    unsafe { data_release(data) };
    check(set)?;
    // SAFETY: takes no arguments; renders the data object's formats onto the clipboard.
    check(unsafe { OleFlushClipboard() })
}

/// Tells the program whose cut is on the clipboard that the paste happened and that PenSSH
/// moves the files itself, so it does not remove them.
///
/// @return Err with the reason when it could not be told.
fn report_moved() -> Result<(), String> {
    let performed = registered(PERFORMED_EFFECT)?;
    let succeeded = registered(PASTE_SUCCEEDED)?;
    let _ole = Ole::start()?;
    let mut object: *mut c_void = std::ptr::null_mut();
    // SAFETY: `object` receives the clipboard's data object with one reference.
    check(unsafe { OleGetClipboard(&raw mut object) })?;
    if object.is_null() {
        return Err("The clipboard has no data.".to_owned());
    }
    // SAFETY: a COM object starts with a pointer to its function table, here IDataObject's.
    let table = unsafe { *object.cast::<*const DataObjectTable>() };
    // SAFETY: the table lives as long as the object, which is released below.
    let table = unsafe { &*table };
    let first = set_effect(object, table, performed, DROPEFFECT_NONE);
    let second = set_effect(object, table, succeeded, DROPEFFECT_MOVE);
    // SAFETY: gives back the reference OleGetClipboard handed out.
    unsafe { (table.release)(object) };
    first.and(second)
}

/// Sets a drop effect format on another program's data object.
///
/// @param object the data object.
/// @param table its function table.
/// @param format the registered format.
/// @param effect the DROPEFFECT value.
/// @return Err with the reason when the object did not take it.
fn set_effect(
    object: *mut c_void,
    table: &DataObjectTable,
    format: u16,
    effect: u32,
) -> Result<(), String> {
    let Some(global) = global_copy(&effect.to_le_bytes()) else {
        return Err("Out of memory.".to_owned());
    };
    let format = global_format(format);
    let mut medium = STGMEDIUM {
        tymed: MEDIUM_GLOBAL,
        u: STGMEDIUM_0 { hGlobal: global },
        pUnkForRelease: std::ptr::null_mut(),
    };
    // SAFETY: a live data object; with "release" true it frees the memory when it takes it.
    let result = unsafe { (table.set_data)(object, &raw const format, &raw mut medium, 1) };
    if result < 0 {
        // SAFETY: the object did not take the memory, so it is still ours.
        unsafe { GlobalFree(global) };
    }
    check(result)
}

/// OLE started on this thread until this is dropped. winit started it already, so this only
/// counts up and down.
struct Ole;

impl Ole {
    /// Starts OLE on this thread.
    ///
    /// @return the guard, or Err with the reason.
    fn start() -> Result<Ole, String> {
        // SAFETY: the reserved argument is null.
        check(unsafe { OleInitialize(std::ptr::null()) })?;
        Ok(Ole)
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        // SAFETY: matches the OleInitialize of `start`, on the same thread.
        unsafe { OleUninitialize() };
    }
}

/// Turns a failed HRESULT into its message.
///
/// @param result the HRESULT.
/// @return Ok for success, else Err with Windows' message.
fn check(result: HRESULT) -> Result<(), String> {
    if result < 0 {
        Err(std::io::Error::from_raw_os_error(result).to_string())
    } else {
        Ok(())
    }
}

/// Registers (or finds) a named clipboard format.
///
/// @param name the format's name.
/// @return its number, or Err with the reason.
fn registered(name: &str) -> Result<u16, String> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a NUL-terminated string that lives for the whole call.
    let format = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
    u16::try_from(format)
        .ok()
        .filter(|format| *format != 0)
        .ok_or_else(|| std::io::Error::last_os_error().to_string())
}

/// Tells whether a "Preferred DropEffect" means a cut: move without copy. Explorer gives move
/// for a cut and copy and link for a copy; a program that allows both is taken as a copy, which
/// removes nothing.
///
/// @param effect the DROPEFFECT bits.
/// @return true for a cut.
fn is_cut(effect: u32) -> bool {
    effect & DROPEFFECT_MOVE != 0 && effect & DROPEFFECT_COPY == 0
}

/// The text as `CF_UNICODETEXT` wants it: UTF-16 with a NUL at the end.
///
/// @param text the text.
/// @return the bytes.
fn unicode_text(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Copies the bytes out of global memory.
///
/// @param global the memory, or null.
/// @return the bytes, or None for null memory or memory that cannot be locked.
fn global_bytes(global: HANDLE) -> Option<Vec<u8>> {
    if global.is_null() {
        return None;
    }
    // SAFETY: `global` is global memory; locking it gives its address or null.
    let start = unsafe { GlobalLock(global) };
    if start.is_null() {
        return None;
    }
    // SAFETY: as above; the size of locked memory.
    let size = unsafe { GlobalSize(global) };
    // SAFETY: `start` points to `size` bytes until it is unlocked below.
    let bytes = unsafe { std::slice::from_raw_parts(start.cast::<u8>(), size) }.to_vec();
    // SAFETY: the memory was locked above.
    unsafe { GlobalUnlock(global) };
    Some(bytes)
}

/// Reads the paths of a `CF_HDROP` block, wide or not, with the shell.
///
/// @param list the block in global memory.
/// @return the paths; empty when there are none.
fn dropped_paths(list: HANDLE) -> Vec<PathBuf> {
    use std::os::windows::ffi::OsStringExt;

    // SAFETY: `list` is a `CF_HDROP` block; index 0xFFFFFFFF asks for the count.
    let count = unsafe { DragQueryFileW(list, u32::MAX, std::ptr::null_mut(), 0) };
    let mut paths = Vec::new();
    for index in 0..count {
        // SAFETY: as above; a null buffer asks for the length without the NUL.
        let length = unsafe { DragQueryFileW(list, index, std::ptr::null_mut(), 0) };
        let mut buffer = vec![0_u16; usize::try_from(length).unwrap_or(0) + 1];
        let capacity = u32::try_from(buffer.len()).unwrap_or(0);
        // SAFETY: `buffer` holds `capacity` units and lives for the whole call.
        let copied = unsafe { DragQueryFileW(list, index, buffer.as_mut_ptr(), capacity) };
        let copied = usize::try_from(copied).unwrap_or(0);
        if let Some(units) = buffer.get(..copied)
            && !units.is_empty()
        {
            paths.push(PathBuf::from(std::ffi::OsString::from_wide(units)));
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a file list in global memory and reads it back as the clipboard read does.
    fn round_trip(paths: &[PathBuf]) -> Vec<PathBuf> {
        let global = global_copy(&drop_files(paths)).unwrap();
        let read = dropped_paths(global);
        // SAFETY: the memory was allocated above and is not used again.
        unsafe { GlobalFree(global) };
        read
    }

    #[test]
    fn a_file_list_of_one_and_of_three_paths_reads_back() {
        let one = vec![PathBuf::from(r"C:\T\ab")];
        assert_eq!(round_trip(&one), one);
        let long = format!(r"D:\{}\photo é.jpg", "folder".repeat(50));
        let three = vec![
            PathBuf::from(r"D:\Photos\a.jpg"),
            PathBuf::from(r"D:\Photos\2024"),
            PathBuf::from(long),
        ];
        assert_eq!(round_trip(&three), three);
    }

    #[test]
    fn only_a_move_without_copy_is_a_cut() {
        assert!(is_cut(DROPEFFECT_MOVE));
        // Explorer's copy: copy and link.
        assert!(!is_cut(DROPEFFECT_COPY | 4));
        assert!(!is_cut(DROPEFFECT_COPY | DROPEFFECT_MOVE));
        assert!(!is_cut(DROPEFFECT_NONE));
    }

    #[test]
    fn text_ends_with_one_nul() {
        assert_eq!(unicode_text("a/é"), vec![b'a', 0, b'/', 0, 0xe9, 0, 0, 0]);
    }
}
