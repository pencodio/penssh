//! The local pane's disk: the drives, folder listings, New folder, Rename and Delete to the
//! Recycle Bin. Every function blocks; the SFTP window runs them through `spawn_blocking`.
//!
//! Symlinks and junctions (mount points too, see docs/brief.md) list and open as folders when they
//! point to a folder. Deleting one removes the link, never what it points to.

use std::ffi::c_void;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_WRITE_ATTRIBUTES, GetDriveTypeW, GetFileAttributesW, GetLogicalDrives,
    GetVolumeInformationW, INVALID_FILE_ATTRIBUTES, MoveFileExW, SetFileAttributesW,
};
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows_sys::Win32::UI::Shell::{
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, FOFX_EARLYFAILURE,
    FOFX_RECYCLEONDELETE, FileOperation, SHCreateItemFromParsingName,
};
use windows_sys::core::{GUID, HRESULT};

use crate::entry::{Entry, EntryKind};
use crate::errors;

/// `GetDriveTypeW`: a removable drive.
pub(crate) const DRIVE_REMOVABLE: u32 = 2;
/// `GetDriveTypeW`: a network drive.
const DRIVE_REMOTE: u32 = 4;
/// `GetDriveTypeW`: a CD or DVD drive.
pub(crate) const DRIVE_CDROM: u32 = 5;

/// One drive of the drive list (screen 2.6c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// `C:`.
    pub letter: String,
    /// The volume label, or what kind of drive it is when it has none.
    pub label: String,
}

/// Lists the drives Windows has, with their labels.
///
/// @return the drives from A: to Z:.
pub fn drives() -> Vec<Drive> {
    // SAFETY: GetLogicalDrives takes no arguments and only returns a bit mask.
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for (index, letter) in ('A'..='Z').enumerate() {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = format!("{letter}:");
        let label = drive_label(&letter);
        drives.push(Drive { letter, label });
    }
    drives
}

/// Reads a drive's volume label, or names the kind of drive when it has none.
///
/// @param letter the drive: `C:`.
/// @return the label.
fn drive_label(letter: &str) -> String {
    let root = crate::secrets::wide(&format!("{letter}\\"));
    let mut name = [0_u16; 261];
    let size = u32::try_from(name.len()).unwrap_or(0);
    // SAFETY: the root is a NUL-terminated wide string and `name` holds `size` characters; the
    // other out-parameters are optional and passed as null.
    let found = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            name.as_mut_ptr(),
            size,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    if found != 0 {
        let length = name.iter().position(|unit| *unit == 0).unwrap_or(0);
        let label = String::from_utf16_lossy(name.get(..length).unwrap_or(&[]));
        if !label.trim().is_empty() {
            return label;
        }
    }
    // SAFETY: the root is a NUL-terminated wide string that lives for the whole call.
    let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
    match kind {
        DRIVE_REMOVABLE => "Removable drive",
        DRIVE_REMOTE => "Network drive",
        DRIVE_CDROM => "CD drive",
        _ => "Local disk",
    }
    .to_owned()
}

/// Lists a folder: name, size, modified time and kind of every entry.
///
/// @param folder the folder.
/// @return the entries in no order, or the reason as a sentence.
pub fn list(folder: &Path) -> Result<Vec<Entry>, String> {
    let reader = std::fs::read_dir(folder).map_err(|error| errors::io_text(&error))?;
    let mut entries = Vec::new();
    for item in reader {
        let Ok(item) = item else {
            continue;
        };
        let name = item.file_name().to_string_lossy().into_owned();
        // On Windows this comes from the folder listing itself and does not follow links.
        let Ok(metadata) = item.metadata() else {
            continue;
        };
        let attributes = metadata.file_attributes();
        let is_link = metadata.file_type().is_symlink();
        let is_folder = attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
        let (kind, size) = if is_folder {
            (EntryKind::Folder, 0)
        } else if is_link {
            // A link to a file: the size of the file it points to.
            let size = std::fs::metadata(item.path()).map_or(0, |target| target.len());
            (EntryKind::File, size)
        } else {
            (EntryKind::File, metadata.len())
        };
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|age| i64::try_from(age.as_secs()).ok());
        entries.push(Entry {
            hidden_attribute: attributes & FILE_ATTRIBUTE_HIDDEN != 0,
            ..Entry::new(&name, kind, size, modified)
        });
    }
    Ok(entries)
}

/// Counts the folders among local paths, such as files dragged in from Explorer, so the window
/// can say "3 files", "1 folder" or "4 items". A link or junction to a folder counts as a folder,
/// as it uploads as one.
///
/// @param paths the paths.
/// @return how many of them are folders.
pub fn count_folders(paths: &[PathBuf]) -> usize {
    paths.iter().filter(|path| path.is_dir()).count()
}

/// Creates a folder.
///
/// @param path the new folder.
/// @return the reason as a sentence when it failed.
pub fn create_folder(path: &Path) -> Result<(), String> {
    std::fs::create_dir(path).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => already_exists(path),
        _ => errors::io_text(&error),
    })
}

/// Renames a file or folder. It never replaces an existing one.
///
/// @param from the current path.
/// @param to the new path, in the same folder.
/// @return the reason as a sentence when it failed.
pub fn rename(from: &Path, to: &Path) -> Result<(), String> {
    move_entry(from, to).map_err(|error| move_error_text(&error, to))
}

/// Moves a file or folder to another path on the same drive (`MoveFileExW` without
/// replace or copy), never over an existing one.
///
/// @param from the current path.
/// @param to the new path.
/// @return the OS error when it failed: `ERROR_NOT_SAME_DEVICE` when `to` is on another drive.
pub fn move_entry(from: &Path, to: &Path) -> io::Result<()> {
    let from_wide = wide_path(from);
    let to_wide = wide_path(to);
    // SAFETY: both paths are NUL-terminated wide strings that live for the whole call. Flags 0:
    // no MOVEFILE_REPLACE_EXISTING, so an existing target makes the call fail.
    let moved = unsafe { MoveFileExW(from_wide.as_ptr(), to_wide.as_ptr(), 0) };
    if moved != 0 {
        return Ok(());
    }
    Err(io::Error::last_os_error())
}

/// The sentence of a rename or move that failed.
///
/// @param error the OS error of [`move_entry`].
/// @param to the new path.
/// @return the sentence.
pub fn move_error_text(error: &io::Error, to: &Path) -> String {
    match error.kind() {
        io::ErrorKind::AlreadyExists => already_exists(to),
        _ => errors::io_text(error),
    }
}

/// Replaces a file with another one in the same folder (an agreed overwrite), or renames it when
/// the target does not exist.
///
/// @param from the finished part file.
/// @param to the real name.
/// @return the reason as a sentence when it failed.
pub fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|error| errors::io_text(&error))
}

/// Sets or clears the Hidden attribute of a file.
///
/// @param path the file.
/// @param hidden true to hide it.
/// @return the reason as a sentence when it failed.
pub fn set_hidden(path: &Path, hidden: bool) -> Result<(), String> {
    let wide = wide_path(path);
    // SAFETY: `wide` is a NUL-terminated wide string that lives for the whole call.
    let attributes = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        return Err(errors::io_text(&io::Error::last_os_error()));
    }
    let changed = if hidden {
        attributes | FILE_ATTRIBUTE_HIDDEN
    } else {
        attributes & !FILE_ATTRIBUTE_HIDDEN
    };
    if changed == attributes {
        return Ok(());
    }
    // SAFETY: `wide` is a NUL-terminated wide string that lives for the whole call.
    let set = unsafe { SetFileAttributesW(wide.as_ptr(), changed) };
    if set == 0 {
        return Err(errors::io_text(&io::Error::last_os_error()));
    }
    Ok(())
}

/// Sets the modified (and access) time of a folder; Windows opens folders only with
/// `FILE_FLAG_BACKUP_SEMANTICS`.
///
/// @param path the folder.
/// @param time the time.
/// @return the reason as a sentence when it failed.
pub fn set_folder_time(path: &Path, time: std::time::SystemTime) -> Result<(), String> {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = std::fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(|error| errors::io_text(&error))?;
    folder
        .set_times(
            std::fs::FileTimes::new()
                .set_modified(time)
                .set_accessed(time),
        )
        .map_err(|error| errors::io_text(&error))
}

/// The sentence for a name that is taken.
///
/// @param path the path with that name.
/// @return the sentence.
fn already_exists(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("There is already a file or folder named {name} here.")
}

/// Paths at least this long get the `\\?\` prefix, so Win32 calls take them past 260 characters.
const LONG_PATH: usize = 240;

/// Turns a path into a NUL-terminated UTF-16 string for Win32. A long absolute path gets the
/// `\\?\` (or `\\?\UNC\`) prefix, as Rust's own file functions do.
///
/// @param path the path.
/// @return the wide string.
pub(crate) fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let text = path.as_os_str();
    let plain: Vec<u16> = text.encode_wide().collect();
    let as_text = path.to_string_lossy();
    let prefix: &str = if plain.len() < LONG_PATH || as_text.starts_with(r"\\?\") {
        ""
    } else if as_text.starts_with(r"\\") {
        r"\\?\UNC"
    } else if as_text.get(1..3) == Some(r":\") {
        r"\\?\"
    } else {
        ""
    };
    let body: &[u16] = if prefix == r"\\?\UNC" {
        // `\\server\share` becomes `\\?\UNC\server\share`: one leading backslash is kept.
        plain.get(1..).unwrap_or(&plain)
    } else {
        &plain
    };
    prefix
        .encode_utf16()
        .chain(body.iter().copied())
        .chain(std::iter::once(0))
        .collect()
}

/// `IID_IFileOperation`: {947AAB5F-0A5C-4C13-B4D6-4BF7836FC9F8}.
static IID_FILE_OPERATION: GUID = GUID::from_u128(0x947aab5f_0a5c_4c13_b4d6_4bf7836fc9f8);
/// `IID_IShellItem`: {43826D1E-E718-42EE-BC55-A1E261C37BFE}.
static IID_SHELL_ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);
/// `CLSID_FileOperation`, as a static so its address can be passed.
static CLASS_FILE_OPERATION: GUID = FileOperation;

/// The start of a COM object: a pointer to its function table.
#[repr(C)]
struct ComObject {
    table: *const c_void,
}

/// The `IUnknown` part of every COM function table.
#[repr(C)]
struct UnknownTable {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// The function table of `IFileOperation` (ShObjIdl_core.h), up to the calls PenSSH makes.
#[repr(C)]
struct FileOperationTable {
    unknown: UnknownTable,
    advise: usize,
    unadvise: usize,
    set_operation_flags: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    set_progress_message: usize,
    set_progress_dialog: usize,
    set_properties: usize,
    set_owner_window: usize,
    apply_properties_to_item: usize,
    apply_properties_to_items: usize,
    rename_item: usize,
    rename_items: usize,
    move_item: usize,
    move_items: usize,
    copy_item: usize,
    copy_items: usize,
    delete_item: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT,
    delete_items: usize,
    new_item: usize,
    perform_operations: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    get_any_operations_aborted: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
}

/// A COM object that is released when dropped.
struct ComPointer(*mut c_void);

impl ComPointer {
    /// The object's function table, read as `T`.
    ///
    /// @return the table.
    fn table<T>(&self) -> &T {
        // SAFETY: the pointer came from a successful COM call for an interface whose table
        // starts with the layout of `T`; COM keeps the table alive while the object lives.
        let table = unsafe { (*self.0.cast::<ComObject>()).table };
        // SAFETY: as above, the table pointer is valid and has the layout of `T`.
        unsafe { &*table.cast::<T>() }
    }
}

impl Drop for ComPointer {
    fn drop(&mut self) {
        let release = self.table::<UnknownTable>().release;
        // SAFETY: the object is alive and this is the one reference PenSSH holds.
        unsafe { release(self.0) };
    }
}

/// Keeps COM started on this thread until dropped.
pub(crate) struct ComApartment;

impl ComApartment {
    /// Starts COM on the calling thread.
    ///
    /// @return the apartment, or the error code.
    pub(crate) fn start() -> Result<ComApartment, HRESULT> {
        // SAFETY: the reserved argument is null; the matching CoUninitialize runs on drop, on the
        // same thread (the value is not Send).
        let result = unsafe {
            CoInitializeEx(
                std::ptr::null(),
                u32::try_from(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).unwrap_or(2),
            )
        };
        if result < 0 {
            return Err(result);
        }
        Ok(ComApartment)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: CoInitializeEx succeeded on this thread.
        unsafe { CoUninitialize() };
    }
}

/// Moves files and folders to the Recycle Bin with the shell's `IFileOperation`. A link
/// (symlink, junction, mount point) goes there as a link; what it points to is not touched.
/// When a file cannot be recycled, Windows asks before deleting it for good.
///
/// @param paths the files and folders.
/// @return the reason as a sentence when it failed.
pub fn recycle(paths: &[PathBuf]) -> Result<(), String> {
    let _apartment = ComApartment::start().map_err(hresult_text)?;
    let mut object: *mut c_void = std::ptr::null_mut();
    // SAFETY: the class and interface ids are valid GUIDs that live for the whole call, and
    // `object` receives the interface pointer.
    let created = unsafe {
        CoCreateInstance(
            &raw const CLASS_FILE_OPERATION,
            std::ptr::null_mut(),
            CLSCTX_ALL,
            &raw const IID_FILE_OPERATION,
            &raw mut object,
        )
    };
    if created < 0 || object.is_null() {
        return Err(hresult_text(created));
    }
    let operation = ComPointer(object);
    let table = operation.table::<FileOperationTable>();
    let flags = FOFX_RECYCLEONDELETE
        | FOF_NOCONFIRMATION
        | FOF_WANTNUKEWARNING
        | FOF_NOERRORUI
        | FOF_SILENT;
    // SAFETY: the object is a live IFileOperation.
    check(unsafe { (table.set_operation_flags)(operation.0, flags | FOFX_EARLYFAILURE) })?;
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let wide = wide_path(path);
        let mut item: *mut c_void = std::ptr::null_mut();
        // SAFETY: the path is a NUL-terminated wide string, the bind context is optional, and
        // `item` receives an IShellItem.
        let made = unsafe {
            SHCreateItemFromParsingName(
                wide.as_ptr(),
                std::ptr::null_mut(),
                &raw const IID_SHELL_ITEM,
                &raw mut item,
            )
        };
        if made < 0 || item.is_null() {
            return Err(hresult_text(made));
        }
        let item = ComPointer(item);
        // SAFETY: both objects are alive; the progress sink is optional.
        check(unsafe { (table.delete_item)(operation.0, item.0, std::ptr::null_mut()) })?;
        items.push(item);
    }
    // SAFETY: the object is a live IFileOperation with its items queued.
    check(unsafe { (table.perform_operations)(operation.0) })?;
    let mut aborted = 0_i32;
    // SAFETY: the object is alive and `aborted` receives a BOOL.
    check(unsafe { (table.get_any_operations_aborted)(operation.0, &raw mut aborted) })?;
    drop(items);
    if aborted != 0 {
        return Err("The delete was cancelled.".to_owned());
    }
    Ok(())
}

/// `ShowWindow`: show the app's window normally (`SW_SHOWNORMAL`).
const SHOW_NORMAL: i32 = 1;
/// The Win32 error of a file type without an app.
const ERROR_NO_ASSOCIATION: i32 = 1155;
/// The Win32 error of a dialog the user cancelled.
const ERROR_CANCELLED: u32 = 1223;

/// Opens a file with its Windows app (`ShellExecuteExW`, verb "open"). When no app is set for
/// the file's type, the Windows "Open with" dialog asks for one. Blocks until the app was
/// started (or the dialog closed): run it in `spawn_blocking`.
///
/// @param path the file.
/// @return the reason as a sentence when it could not be opened; a cancelled "Open with"
///   dialog is no error.
pub fn open_with_app(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{
        OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OAIF_REGISTER_EXT, OPENASINFO, SEE_MASK_FLAG_NO_UI,
        SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenWithDialog, ShellExecuteExW,
    };

    let _apartment = ComApartment::start().map_err(hresult_text)?;
    let file = wide_path(path);
    let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        nShow: SHOW_NORMAL,
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: `info` is a SHELLEXECUTEINFOW with its size set; the verb and the file are
    // NUL-terminated wide strings that live for the whole call.
    let opened = unsafe { ShellExecuteExW(&raw mut info) };
    if opened != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_ASSOCIATION) {
        return Err(errors::io_text(&error));
    }
    let ask = OPENASINFO {
        pcszFile: file.as_ptr(),
        pcszClass: std::ptr::null(),
        oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_REGISTER_EXT | OAIF_EXEC,
    };
    // SAFETY: no owner window; `ask` and the file name it points to live for the whole call.
    let result = unsafe { SHOpenWithDialog(std::ptr::null_mut(), &raw const ask) };
    let code = u32::from_ne_bytes(result.to_ne_bytes());
    if result >= 0 || code == 0x8007_0000 | ERROR_CANCELLED {
        return Ok(());
    }
    Err(hresult_text(result))
}

/// Opens a web address in the default browser (`ShellExecuteExW`, verb "open", no Windows error
/// dialogs, SEE_MASK_NOASYNC so a browser registered through DelegateExecute is started before
/// the call returns). Only `https://` addresses are accepted, so nothing else a link could name (a file, a
/// program, a `javascript:` or `ms-` address) is started. Blocks until the browser was started:
/// run it off the UI thread.
///
/// @param url the address, starting with `https://`.
/// @return the reason as a sentence when it could not be opened.
pub fn open_url(url: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };

    check_https_url(url)?;
    let _apartment = ComApartment::start().map_err(hresult_text)?;
    let address: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb.as_ptr(),
        lpFile: address.as_ptr(),
        nShow: SHOW_NORMAL,
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: `info` is a SHELLEXECUTEINFOW with its size set; the verb and the address are
    // NUL-terminated wide strings that live for the whole call.
    let opened = unsafe { ShellExecuteExW(&raw mut info) };
    if opened != 0 {
        return Ok(());
    }
    Err(errors::io_text(&io::Error::last_os_error()))
}

/// Checks that an address is a plain `https://` URL that is safe to hand to Windows.
///
/// @param url the address.
/// @return an error sentence when it is not.
fn check_https_url(url: &str) -> Result<(), String> {
    let has_host = url
        .strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'));
    if !has_host || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Only https:// addresses can be opened.".to_owned());
    }
    Ok(())
}

/// Turns a failed COM result into an error.
///
/// @param result the HRESULT.
/// @return Ok for success codes.
fn check(result: HRESULT) -> Result<(), String> {
    if result < 0 {
        return Err(hresult_text(result));
    }
    Ok(())
}

/// The sentence for a failed COM call.
///
/// @param result the HRESULT.
/// @return the sentence.
fn hresult_text(result: HRESULT) -> String {
    // HRESULT_FROM_WIN32 keeps the Win32 code in the low 16 bits under facility 7.
    let code = u32::from_ne_bytes(result.to_ne_bytes());
    if code & 0xFFFF_0000 == 0x8007_0000 {
        let win32 = i32::try_from(code & 0xFFFF).unwrap_or(0);
        return errors::io_text(&io::Error::from_raw_os_error(win32));
    }
    errors::io_text(&io::Error::from_raw_os_error(result))
}

#[cfg(test)]
mod tests {
    use super::{
        check_https_url, count_folders, create_folder, drives, list, open_url, open_with_app,
        recycle, rename,
    };
    use crate::entry::EntryKind;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::PathBuf;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!(
                "penssh-test-local-{}",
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

    /// Makes a junction with `mklink /J`, which needs no admin rights.
    fn junction(link: &std::path::Path, target: &std::path::Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|output| output.status.success())
    }

    #[test]
    fn there_is_a_system_drive() {
        let all = drives();
        assert!(all.iter().any(|drive| drive.letter == "C:"));
        assert!(all.iter().all(|drive| !drive.label.is_empty()));
    }

    #[test]
    fn lists_hidden_files_and_junctions_as_folders() {
        let folder = Folder::new();
        std::fs::write(folder.0.join("plain.txt"), b"hello").unwrap();
        std::fs::write(folder.0.join(".dotfile"), b"").unwrap();
        // FILE_ATTRIBUTE_HIDDEN.
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .attributes(2)
            .open(folder.0.join("secret.txt"))
            .unwrap();
        std::fs::create_dir(folder.0.join("target")).unwrap();
        std::fs::write(folder.0.join("target").join("inside.txt"), b"x").unwrap();
        let made_junction = junction(&folder.0.join("link"), &folder.0.join("target"));

        let entries = list(&folder.0).unwrap();
        let find = |name: &str| entries.iter().find(|entry| entry.name == name).unwrap();
        assert_eq!(find("plain.txt").size, 5);
        assert_eq!(find("plain.txt").kind, EntryKind::File);
        assert!(!find("plain.txt").is_hidden());
        assert!(find(".dotfile").is_hidden());
        assert!(find("secret.txt").is_hidden());
        assert!(find("secret.txt").hidden_attribute);
        assert_eq!(find("target").kind, EntryKind::Folder);
        assert!(find("plain.txt").modified.is_some());
        if made_junction {
            assert_eq!(find("link").kind, EntryKind::Folder);
            assert!(find("link").opens_as_folder());
            let inside = list(&folder.0.join("link")).unwrap();
            assert_eq!(inside.len(), 1);
        }
        assert!(list(&folder.0.join("missing")).is_err());
    }

    #[test]
    fn new_folder_and_rename_never_replace() {
        let folder = Folder::new();
        create_folder(&folder.0.join("a")).unwrap();
        assert_eq!(
            create_folder(&folder.0.join("a")).unwrap_err(),
            "There is already a file or folder named a here."
        );
        std::fs::write(folder.0.join("one.txt"), b"1").unwrap();
        std::fs::write(folder.0.join("two.txt"), b"2").unwrap();
        assert!(rename(&folder.0.join("one.txt"), &folder.0.join("two.txt")).is_err());
        assert_eq!(std::fs::read(folder.0.join("two.txt")).unwrap(), b"2");
        rename(&folder.0.join("one.txt"), &folder.0.join("three.txt")).unwrap();
        assert!(folder.0.join("three.txt").is_file());
        // Only the letter case changes.
        rename(&folder.0.join("three.txt"), &folder.0.join("Three.txt")).unwrap();
        let names: Vec<String> = list(&folder.0)
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert!(names.contains(&"Three.txt".to_owned()));
    }

    #[test]
    fn only_plain_https_addresses_can_be_opened() {
        for bad in [
            "http://example.com",
            "file:///C:/Windows/notepad.exe",
            "C:\\Windows\\notepad.exe",
            "javascript:alert(1)",
            "ms-settings:",
            "https://",
            "https:///x",
            "https://example.com/a b",
            "https://example.com/\n",
            "",
        ] {
            let reason = open_url(bad).unwrap_err();
            assert_eq!(reason, "Only https:// addresses can be opened.", "{bad}");
        }
        assert!(check_https_url("https://github.com/trananhmanh89/penssh").is_ok());
    }

    #[test]
    fn opening_a_missing_file_says_why_without_a_window() {
        let folder = Folder::new();
        let missing = folder.0.join("missing.txt");
        let reason = open_with_app(&missing).unwrap_err();
        assert!(!reason.is_empty());
        assert!(reason.ends_with('.'), "a sentence: {reason}");
    }

    #[test]
    #[ignore = "puts a junction in the Recycle Bin of the user running the tests"]
    fn recycling_a_junction_keeps_its_target() {
        let folder = Folder::new();
        std::fs::create_dir(folder.0.join("target")).unwrap();
        std::fs::write(folder.0.join("target").join("keep.txt"), b"keep").unwrap();
        if !junction(&folder.0.join("link"), &folder.0.join("target")) {
            return;
        }
        recycle(&[folder.0.join("link")]).unwrap();
        assert!(!folder.0.join("link").exists());
        assert!(folder.0.join("target").join("keep.txt").is_file());
    }

    #[test]
    fn counts_the_folders_among_dropped_paths() {
        let folder = Folder::new();
        std::fs::create_dir(folder.0.join("Holiday")).unwrap();
        std::fs::write(folder.0.join("a.txt"), b"a").unwrap();
        std::fs::write(folder.0.join("b.txt"), b"b").unwrap();
        let files = [folder.0.join("a.txt"), folder.0.join("b.txt")];
        assert_eq!(count_folders(&files), 0);
        let mixed = [
            folder.0.join("a.txt"),
            folder.0.join("Holiday"),
            folder.0.join("gone.txt"),
        ];
        assert_eq!(count_folders(&mixed), 1, "a missing path is not a folder");
    }
}
