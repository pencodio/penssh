// Design screens: none of its own (see `crate::sftp::explorer_drag`): during the drag Windows
// draws its own drag cursor.

//! The Win32 side of dragging remote rows out to Explorer (docs/spec.md, Milestone 7,
//! "Dragging to Explorer"): an OLE drag (`DoDragDrop`) of one marker file, and a watch on the
//! shell's change notifications (`SHChangeNotifyRegister`) that tells where Explorer copied it.
//!
//! winit cannot start an outgoing drag (docs/brief.md, "Known egui limits"), so PenSSH makes
//! the two COM objects `DoDragDrop` needs itself: a data object that offers the marker as
//! `CF_HDROP` and nothing else, and a drop source that lets the drop through only over an
//! Explorer folder window or the desktop. `DoDragDrop` runs a modal loop on the UI thread, like a
//! file dialog: winit keeps the window's events until it returns, and the window's pointer is
//! released afterwards with a posted `WM_LBUTTONUP`, because the button came up inside the loop.

use std::cell::{Cell, RefCell};
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
    DV_E_FORMATETC, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_OUTOFMEMORY,
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, GlobalFree, HANDLE, HWND, LPARAM, LRESULT,
    OLE_E_ADVISENOTSUPPORTED, POINT, S_OK, WPARAM,
};
use windows_sys::Win32::System::Com::{FORMATETC, STGMEDIUM, STGMEDIUM_0};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_NONE, DoDragDrop, OleInitialize, OleUninitialize,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetCapture};
use windows_sys::Win32::UI::Shell::Common::{ITEMIDLIST, SHITEMID};
use windows_sys::Win32::UI::Shell::{
    GPFIDL_DEFAULT, SHCNE_CREATE, SHCNE_MKDIR, SHCNE_RENAMEITEM, SHCNE_UPDATEDIR, SHCNE_UPDATEITEM,
    SHCNRF_InterruptLevel, SHCNRF_NewDelivery, SHCNRF_ShellLevel, SHChangeNotification_Lock,
    SHChangeNotification_Unlock, SHChangeNotifyDeregister, SHChangeNotifyEntry,
    SHChangeNotifyRegister, SHCreateStdEnumFmtEtc, SHGetPathFromIDListEx,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GA_ROOT, GetAncestor, GetClassNameW,
    GetWindowThreadProcessId, HWND_MESSAGE, IDC_NO, LoadCursorW, PostMessageW, RegisterClassW,
    SetCursor, WM_APP, WM_LBUTTONUP, WNDCLASSW, WindowFromPoint,
};
use windows_sys::core::{BOOL, GUID, HRESULT};

use crate::sftp::explorer_drag::{DragOutcome, DropPlace, Shell, place_of};

/// The message the shell posts to the watch window for each change.
const WATCH_MESSAGE: u32 = WM_APP + 0x51;
/// The window class of the watch window.
const WATCH_CLASS: &str = "PenSSHShellWatch";
/// `TYMED_HGLOBAL` as the `u32` that `FORMATETC` and `STGMEDIUM` carry.
const MEDIUM_GLOBAL: u32 = 1;
/// `DVASPECT_CONTENT`.
const ASPECT_CONTENT: u32 = 1;
/// `DATADIR_GET`: the formats the data object gives.
const DIRECTION_GET: u32 = 1;
/// `MK_LBUTTON` in the key state of `QueryContinueDrag`.
const LEFT_BUTTON: u32 = 1;
/// The size of `DROPFILES` (four 32-bit fields and a POINT), where the file list starts.
const DROP_FILES_SIZE: u32 = 20;
/// The longest path the shell reports, in UTF-16 units.
const LONGEST_PATH: usize = 32_768;

/// `IID_IUnknown`: {00000000-0000-0000-C000-000000000046}.
const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
/// `IID_IDataObject`: {0000010E-0000-0000-C000-000000000046}.
const IID_DATA_OBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);
/// `IID_IDropSource`: {00000121-0000-0000-C000-000000000046}.
const IID_DROP_SOURCE: GUID = GUID::from_u128(0x00000121_0000_0000_c000_000000000046);

// ------------------------------------------------------------------ the shell, for the window

/// The real Windows shell: OLE drags and the shell's change notifications.
#[derive(Default)]
pub struct WindowsShell {
    watch: Option<Watch>,
}

impl Shell for WindowsShell {
    /// Starts listening to the shell's reports of new and changed files.
    ///
    /// @return false when Windows does not report them.
    fn watch(&mut self) -> bool {
        if self.watch.is_none() {
            self.watch = Watch::start();
        }
        self.watch.is_some()
    }

    /// Runs the OLE drag of a file.
    ///
    /// @param file the marker file.
    /// @return how the drag ended.
    fn drag(&mut self, file: &Path) -> DragOutcome {
        drag_file(file)
    }

    /// Takes the paths reported since the last call.
    ///
    /// @return the paths.
    fn changed(&mut self) -> Vec<PathBuf> {
        match &self.watch {
            Some(watch) => watch.take(),
            None => Vec::new(),
        }
    }

    /// Stops listening.
    fn stop_watching(&mut self) {
        self.watch = None;
    }
}

// ------------------------------------------------------------------ the drag

/// Drags one file with OLE until the user drops it or cancels. Returns when the drag ended;
/// Explorer may still be copying the file then.
///
/// @param file the file.
/// @return how the drag ended.
fn drag_file(file: &Path) -> DragOutcome {
    // The window that holds the pointer since the button went down (the SFTP window).
    // SAFETY: GetCapture and GetActiveWindow take no arguments and only read this thread's state.
    let captured = unsafe { GetCapture() };
    let owner = if captured.is_null() {
        // SAFETY: as above.
        unsafe { GetActiveWindow() }
    } else {
        captured
    };
    // SAFETY: the reserved argument is null. winit started OLE on this thread already, so this
    // only counts up; OleUninitialize below counts down again.
    let started = unsafe { OleInitialize(std::ptr::null()) };
    if started < 0 {
        release_pointer(owner);
        return DragOutcome::Failed;
    }
    let data = DataObject::into_com(drop_files(file));
    let source = DropSource::into_com();
    let mut effect = DROPEFFECT_NONE;
    // SAFETY: both objects are live COM objects with the IDataObject and IDropSource tables,
    // and `effect` receives the drop effect. The call returns when the drag ended.
    let result = unsafe { DoDragDrop(data, source, DROPEFFECT_COPY, &raw mut effect) };
    // SAFETY: `source` is the DropSource made above; this function still holds its reference.
    let (place, escaped) = unsafe {
        let source = &*source.cast::<DropSource>();
        (source.place.get(), source.escaped.get())
    };
    // SAFETY: the references made by `into_com` are given back; Explorer keeps its own while it
    // still reads the data object.
    unsafe { data_release(data) };
    // SAFETY: as above.
    unsafe { source_release(source) };
    // SAFETY: matches the OleInitialize above, on the same thread.
    unsafe { OleUninitialize() };
    release_pointer(owner);
    outcome(result, effect, place, escaped)
}

/// Tells how a drag ended from what `DoDragDrop` returned and what the drop source saw.
///
/// @param result the result of `DoDragDrop`.
/// @param effect the drop effect the target chose.
/// @param place where the mouse button came up, or None when it did not (Escape).
/// @param escaped true when Escape cancelled the drag.
/// @return the outcome.
fn outcome(result: HRESULT, effect: u32, place: Option<DropPlace>, escaped: bool) -> DragOutcome {
    if result == DRAGDROP_S_DROP {
        if place == Some(DropPlace::Shell) && effect & DROPEFFECT_COPY != 0 {
            return DragOutcome::Copied;
        }
        return DragOutcome::Refused;
    }
    if result != DRAGDROP_S_CANCEL {
        return DragOutcome::Failed;
    }
    if escaped {
        return DragOutcome::Escaped;
    }
    match place {
        // Released over Explorer, which did not want the file (This PC): OLE cancels then.
        Some(DropPlace::Shell) => DragOutcome::Refused,
        Some(DropPlace::Penssh) => DragOutcome::OnPenssh,
        Some(DropPlace::Elsewhere) => DragOutcome::Elsewhere,
        None => DragOutcome::Escaped,
    }
}

/// Tells the window that held the pointer that the mouse button is up, because the button came
/// up during the drag, where the window could not see it. Without it egui would still think
/// the button is down.
///
/// @param window the window, or null.
fn release_pointer(window: HWND) {
    if window.is_null() {
        return;
    }
    // SAFETY: posting a message to a window of this thread; winit reads only the message number
    // of WM_LBUTTONUP.
    unsafe { PostMessageW(window, WM_LBUTTONUP, 0, 0) };
}

/// Builds a `CF_HDROP` block (`DROPFILES` followed by the file list) for one file.
///
/// @param file the file.
/// @return the bytes.
fn drop_files(file: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    // pFiles: where the list starts.
    bytes.extend_from_slice(&DROP_FILES_SIZE.to_le_bytes());
    // pt.x, pt.y and fNC: no drop point.
    bytes.extend_from_slice(&[0; 12]);
    // fWide: the names are UTF-16.
    bytes.extend_from_slice(&1_u32.to_le_bytes());
    for unit in file.as_os_str().encode_wide() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    // The name's end, then the list's end.
    bytes.extend_from_slice(&[0; 4]);
    bytes
}

/// Finds what kind of window is under the pointer.
///
/// @return the place.
fn place_under_pointer() -> DropPlace {
    let Some((x, y)) = super::cursor_position() else {
        return DropPlace::Elsewhere;
    };
    // SAFETY: WindowFromPoint only reads the window manager's state.
    let window = unsafe { WindowFromPoint(POINT { x, y }) };
    if window.is_null() {
        return DropPlace::Elsewhere;
    }
    // SAFETY: `window` is a window handle; a stale one only makes the call return null.
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    let root = if root.is_null() { window } else { root };
    let mut process = 0_u32;
    // SAFETY: `process` receives the id and lives for the whole call.
    unsafe { GetWindowThreadProcessId(root, &raw mut process) };
    // SAFETY: GetCurrentProcessId takes no arguments.
    let own = process == unsafe { GetCurrentProcessId() };
    place_of(&class_name(root), own)
}

/// Reads a window's class name.
///
/// @param window the window.
/// @return the class name, or an empty string.
fn class_name(window: HWND) -> String {
    let mut buffer = [0_u16; 256];
    let capacity = i32::try_from(buffer.len()).unwrap_or(0);
    // SAFETY: the buffer holds `capacity` UTF-16 units and lives for the whole call.
    let length = unsafe { GetClassNameW(window, buffer.as_mut_ptr(), capacity) };
    let length = usize::try_from(length).unwrap_or(0).min(buffer.len());
    String::from_utf16_lossy(buffer.get(..length).unwrap_or(&[]))
}

/// Tells whether two interface ids are the same.
///
/// @param one an id.
/// @param other another id.
/// @return true when they are equal.
fn same_guid(one: &GUID, other: &GUID) -> bool {
    one.data1 == other.data1
        && one.data2 == other.data2
        && one.data3 == other.data3
        && one.data4 == other.data4
}

// ------------------------------------------------------------------ the data object

/// The function table of `IDataObject` (ObjIdl.h).
#[repr(C)]
struct DataObjectTable {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    get_data_here:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    query_get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC) -> HRESULT,
    get_canonical_format_etc:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut FORMATETC) -> HRESULT,
    set_data:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM, BOOL) -> HRESULT,
    enum_format_etc: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    d_advise: unsafe extern "system" fn(
        *mut c_void,
        *const FORMATETC,
        u32,
        *mut c_void,
        *mut u32,
    ) -> HRESULT,
    d_unadvise: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    enum_d_advise: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

/// The data object's functions.
static DATA_OBJECT_TABLE: DataObjectTable = DataObjectTable {
    query_interface: data_query_interface,
    add_ref: data_add_ref,
    release: data_release,
    get_data: data_get_data,
    get_data_here: data_get_data_here,
    query_get_data: data_query_get_data,
    get_canonical_format_etc: data_get_canonical_format_etc,
    set_data: data_set_data,
    enum_format_etc: data_enum_format_etc,
    d_advise: data_d_advise,
    d_unadvise: data_d_unadvise,
    enum_d_advise: data_enum_d_advise,
};

/// The one format the data object offers: a file list in global memory.
const FILE_LIST: FORMATETC = FORMATETC {
    cfFormat: CF_HDROP,
    ptd: std::ptr::null_mut(),
    dwAspect: ASPECT_CONTENT,
    lindex: -1,
    tymed: MEDIUM_GLOBAL,
};

/// A COM data object that offers one file as `CF_HDROP`. It frees itself when the last
/// reference is released, which can be after the drag (Explorer copies in the background).
#[repr(C)]
struct DataObject {
    table: &'static DataObjectTable,
    references: AtomicU32,
    /// The `CF_HDROP` block.
    drop_files: Vec<u8>,
}

impl DataObject {
    /// Makes a data object with one reference.
    ///
    /// @param drop_files the `CF_HDROP` block.
    /// @return the object as a COM pointer.
    fn into_com(drop_files: Vec<u8>) -> *mut c_void {
        let object = Box::new(DataObject {
            table: &DATA_OBJECT_TABLE,
            references: AtomicU32::new(1),
            drop_files,
        });
        Box::into_raw(object).cast::<c_void>()
    }
}

/// Tells whether a requested format is the file list the data object offers.
///
/// @param format the requested format.
/// @return true when it is.
fn offers(format: &FORMATETC) -> bool {
    format.cfFormat == CF_HDROP
        && format.dwAspect == ASPECT_CONTENT
        && format.tymed & MEDIUM_GLOBAL != 0
}

/// Copies bytes into new movable global memory, as `CF_HDROP` needs.
///
/// @param bytes the bytes.
/// @return the memory, or None when it could not be had.
fn global_copy(bytes: &[u8]) -> Option<HANDLE> {
    // SAFETY: GlobalAlloc takes a size and flags and returns new memory or null.
    let global = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
    if global.is_null() {
        return None;
    }
    // SAFETY: `global` is the memory just allocated.
    let target = unsafe { GlobalLock(global) };
    if target.is_null() {
        // SAFETY: the memory is ours and not locked.
        unsafe { GlobalFree(global) };
        return None;
    }
    // SAFETY: `target` points to at least `bytes.len()` bytes that do not overlap `bytes`.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len()) };
    // SAFETY: the memory was locked above.
    unsafe { GlobalUnlock(global) };
    Some(global)
}

/// `IUnknown::QueryInterface` of the data object.
///
/// @param this the object.
/// @param id the interface asked for.
/// @param out receives the interface.
/// @return S_OK or E_NOINTERFACE.
unsafe extern "system" fn data_query_interface(
    this: *mut c_void,
    id: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if id.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: COM passes a valid interface id.
    let id = unsafe { &*id };
    if same_guid(id, &IID_UNKNOWN) || same_guid(id, &IID_DATA_OBJECT) {
        // SAFETY: `this` is a live DataObject.
        unsafe { data_add_ref(this) };
        // SAFETY: COM passes a place for the pointer.
        unsafe { out.write(this) };
        return S_OK;
    }
    // SAFETY: as above.
    unsafe { out.write(std::ptr::null_mut()) };
    E_NOINTERFACE
}

/// `IUnknown::AddRef` of the data object.
///
/// @param this the object.
/// @return the new count.
unsafe extern "system" fn data_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live DataObject.
    let object = unsafe { &*this.cast::<DataObject>() };
    object.references.fetch_add(1, Ordering::AcqRel) + 1
}

/// `IUnknown::Release` of the data object; frees it at zero.
///
/// @param this the object.
/// @return the new count.
unsafe extern "system" fn data_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live DataObject.
    let object = unsafe { &*this.cast::<DataObject>() };
    let left = object
        .references
        .fetch_sub(1, Ordering::AcqRel)
        .saturating_sub(1);
    if left == 0 {
        // SAFETY: the object came from Box::into_raw in `DataObject::into_com` and this was the last
        // reference.
        drop(unsafe { Box::from_raw(this.cast::<DataObject>()) });
    }
    left
}

/// `IDataObject::GetData`: hands out a new copy of the file list.
///
/// @param this the object.
/// @param format the format asked for.
/// @param medium receives the data.
/// @return S_OK, DV_E_FORMATETC for another format, or E_OUTOFMEMORY.
unsafe extern "system" fn data_get_data(
    this: *mut c_void,
    format: *const FORMATETC,
    medium: *mut STGMEDIUM,
) -> HRESULT {
    if format.is_null() || medium.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: COM passes a valid FORMATETC.
    if !offers(unsafe { &*format }) {
        return DV_E_FORMATETC;
    }
    // SAFETY: `this` is a live DataObject.
    let object = unsafe { &*this.cast::<DataObject>() };
    let Some(global) = global_copy(&object.drop_files) else {
        return E_OUTOFMEMORY;
    };
    let filled = STGMEDIUM {
        tymed: MEDIUM_GLOBAL,
        u: STGMEDIUM_0 { hGlobal: global },
        pUnkForRelease: std::ptr::null_mut(),
    };
    // SAFETY: COM passes a place for the STGMEDIUM; the receiver frees the memory.
    unsafe { medium.write(filled) };
    S_OK
}

/// `IDataObject::GetDataHere`: not offered.
///
/// @return E_NOTIMPL.
unsafe extern "system" fn data_get_data_here(
    _this: *mut c_void,
    _format: *const FORMATETC,
    _medium: *mut STGMEDIUM,
) -> HRESULT {
    E_NOTIMPL
}

/// `IDataObject::QueryGetData`: tells whether a format is offered.
///
/// @param format the format.
/// @return S_OK for the file list, DV_E_FORMATETC otherwise.
unsafe extern "system" fn data_query_get_data(
    _this: *mut c_void,
    format: *const FORMATETC,
) -> HRESULT {
    if format.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: COM passes a valid FORMATETC.
    if offers(unsafe { &*format }) {
        S_OK
    } else {
        DV_E_FORMATETC
    }
}

/// `IDataObject::GetCanonicalFormatEtc`: the data does not depend on a device.
///
/// @param format the format asked about.
/// @param out receives the same format without a device.
/// @return DATA_S_SAMEFORMATETC.
unsafe extern "system" fn data_get_canonical_format_etc(
    _this: *mut c_void,
    format: *const FORMATETC,
    out: *mut FORMATETC,
) -> HRESULT {
    if format.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: COM passes a valid FORMATETC.
    let mut same = unsafe { *format };
    same.ptd = std::ptr::null_mut();
    // SAFETY: COM passes a place for the FORMATETC.
    unsafe { out.write(same) };
    DATA_S_SAMEFORMATETC
}

/// `IDataObject::SetData`: the drop target's notes (drop effect, target class) are not kept.
///
/// @return E_NOTIMPL, so the caller keeps ownership of the medium.
unsafe extern "system" fn data_set_data(
    _this: *mut c_void,
    _format: *const FORMATETC,
    _medium: *mut STGMEDIUM,
    _release: BOOL,
) -> HRESULT {
    E_NOTIMPL
}

/// `IDataObject::EnumFormatEtc`: lists the file list format.
///
/// @param direction DATADIR_GET or DATADIR_SET.
/// @param out receives the enumerator.
/// @return S_OK, or E_NOTIMPL for DATADIR_SET.
unsafe extern "system" fn data_enum_format_etc(
    _this: *mut c_void,
    direction: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    if direction != DIRECTION_GET {
        return E_NOTIMPL;
    }
    let format = FILE_LIST;
    // SAFETY: one FORMATETC that lives for the whole call; the shell copies it.
    unsafe { SHCreateStdEnumFmtEtc(1, &raw const format, out) }
}

/// `IDataObject::DAdvise`: not offered.
///
/// @return OLE_E_ADVISENOTSUPPORTED.
unsafe extern "system" fn data_d_advise(
    _this: *mut c_void,
    _format: *const FORMATETC,
    _flags: u32,
    _sink: *mut c_void,
    _connection: *mut u32,
) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

/// `IDataObject::DUnadvise`: not offered.
///
/// @return OLE_E_ADVISENOTSUPPORTED.
unsafe extern "system" fn data_d_unadvise(_this: *mut c_void, _connection: u32) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

/// `IDataObject::EnumDAdvise`: not offered.
///
/// @return OLE_E_ADVISENOTSUPPORTED.
unsafe extern "system" fn data_enum_d_advise(
    _this: *mut c_void,
    _out: *mut *mut c_void,
) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

// ------------------------------------------------------------------ the drop source

/// The function table of `IDropSource` (OleIdl.h).
#[repr(C)]
struct DropSourceTable {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    query_continue_drag: unsafe extern "system" fn(*mut c_void, BOOL, u32) -> HRESULT,
    give_feedback: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
}

/// The drop source's functions.
static DROP_SOURCE_TABLE: DropSourceTable = DropSourceTable {
    query_interface: source_query_interface,
    add_ref: source_add_ref,
    release: source_release,
    query_continue_drag: source_query_continue_drag,
    give_feedback: source_give_feedback,
};

/// A COM drop source that lets the drop through only over Explorer or the desktop, and
/// remembers where the button came up.
#[repr(C)]
struct DropSource {
    table: &'static DropSourceTable,
    references: AtomicU32,
    /// Where the mouse button came up.
    place: Cell<Option<DropPlace>>,
    /// Escape cancelled the drag.
    escaped: Cell<bool>,
}

impl DropSource {
    /// Makes a drop source with one reference.
    ///
    /// @return the object as a COM pointer.
    fn into_com() -> *mut c_void {
        let source = Box::new(DropSource {
            table: &DROP_SOURCE_TABLE,
            references: AtomicU32::new(1),
            place: Cell::new(None),
            escaped: Cell::new(false),
        });
        Box::into_raw(source).cast::<c_void>()
    }
}

/// `IUnknown::QueryInterface` of the drop source.
///
/// @param this the object.
/// @param id the interface asked for.
/// @param out receives the interface.
/// @return S_OK or E_NOINTERFACE.
unsafe extern "system" fn source_query_interface(
    this: *mut c_void,
    id: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if id.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: COM passes a valid interface id.
    let id = unsafe { &*id };
    if same_guid(id, &IID_UNKNOWN) || same_guid(id, &IID_DROP_SOURCE) {
        // SAFETY: `this` is a live DropSource.
        unsafe { source_add_ref(this) };
        // SAFETY: COM passes a place for the pointer.
        unsafe { out.write(this) };
        return S_OK;
    }
    // SAFETY: as above.
    unsafe { out.write(std::ptr::null_mut()) };
    E_NOINTERFACE
}

/// `IUnknown::AddRef` of the drop source.
///
/// @param this the object.
/// @return the new count.
unsafe extern "system" fn source_add_ref(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live DropSource.
    let source = unsafe { &*this.cast::<DropSource>() };
    source.references.fetch_add(1, Ordering::AcqRel) + 1
}

/// `IUnknown::Release` of the drop source; frees it at zero.
///
/// @param this the object.
/// @return the new count.
unsafe extern "system" fn source_release(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live DropSource.
    let source = unsafe { &*this.cast::<DropSource>() };
    let left = source
        .references
        .fetch_sub(1, Ordering::AcqRel)
        .saturating_sub(1);
    if left == 0 {
        // SAFETY: the object came from Box::into_raw in `DropSource::into_com` and this was the last
        // reference.
        drop(unsafe { Box::from_raw(this.cast::<DropSource>()) });
    }
    left
}

/// `IDropSource::QueryContinueDrag`: Escape cancels; when the button comes up, the drop goes
/// through only over Explorer or the desktop, so no other app ever gets the marker.
///
/// @param this the object.
/// @param escape_pressed true when Escape was pressed.
/// @param key_state the mouse buttons and keys held (MK_*).
/// @return S_OK to go on, DRAGDROP_S_DROP or DRAGDROP_S_CANCEL.
unsafe extern "system" fn source_query_continue_drag(
    this: *mut c_void,
    escape_pressed: BOOL,
    key_state: u32,
) -> HRESULT {
    // SAFETY: `this` is a live DropSource.
    let source = unsafe { &*this.cast::<DropSource>() };
    if escape_pressed != 0 {
        source.escaped.set(true);
        return DRAGDROP_S_CANCEL;
    }
    if key_state & LEFT_BUTTON != 0 {
        return S_OK;
    }
    let place = place_under_pointer();
    source.place.set(Some(place));
    if place == DropPlace::Shell {
        DRAGDROP_S_DROP
    } else {
        DRAGDROP_S_CANCEL
    }
}

/// `IDropSource::GiveFeedback`: the "no" cursor over PenSSH's own windows, where a drop does
/// nothing; Windows' own drag cursors elsewhere.
///
/// @return S_OK when the cursor was set, DRAGDROP_S_USEDEFAULTCURSORS otherwise.
unsafe extern "system" fn source_give_feedback(_this: *mut c_void, _effect: u32) -> HRESULT {
    if place_under_pointer() != DropPlace::Penssh {
        return DRAGDROP_S_USEDEFAULTCURSORS;
    }
    // SAFETY: loads a system cursor; no module handle is needed for it.
    let cursor = unsafe { LoadCursorW(std::ptr::null_mut(), IDC_NO) };
    if cursor.is_null() {
        return DRAGDROP_S_USEDEFAULTCURSORS;
    }
    // SAFETY: `cursor` is a system cursor, which is never freed.
    unsafe { SetCursor(cursor) };
    S_OK
}

// ------------------------------------------------------------------ the shell watch

thread_local! {
    /// Paths the shell reported, with the watch window they came to. The watch window lives on
    /// the UI thread, so its window procedure runs there too.
    static CHANGES: RefCell<Vec<(usize, PathBuf)>> = const { RefCell::new(Vec::new()) };
}

/// A hidden message-only window registered for the shell's change notifications of every
/// folder. Dropping it ends the registration and destroys the window.
struct Watch {
    window: HWND,
    registration: u32,
}

impl Watch {
    /// Makes the window and registers it with the shell.
    ///
    /// @return the watch, or None when Windows refused.
    fn start() -> Option<Watch> {
        let class = wide(WATCH_CLASS);
        // SAFETY: a null name gives this exe's module handle.
        let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
        let description = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(watch_procedure),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        // SAFETY: the description and its class name live for the whole call.
        let atom = unsafe { RegisterClassW(&raw const description) };
        // SAFETY: GetLastError takes no arguments.
        if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return None;
        }
        // SAFETY: the class is registered; HWND_MESSAGE makes a window that is never shown.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return None;
        }
        // The empty item list is the desktop, the root of the shell's namespace: with
        // `fRecursive` every folder below it is watched.
        let root = ITEMIDLIST {
            mkid: SHITEMID { cb: 0, abID: [0] },
        };
        let entry = SHChangeNotifyEntry {
            pidl: (&raw const root).cast_mut(),
            fRecursive: 1,
        };
        let events =
            SHCNE_CREATE | SHCNE_MKDIR | SHCNE_UPDATEDIR | SHCNE_UPDATEITEM | SHCNE_RENAMEITEM;
        let events = i32::try_from(events).unwrap_or(0);
        let mut registration = 0;
        for sources in [
            SHCNRF_ShellLevel | SHCNRF_InterruptLevel | SHCNRF_NewDelivery,
            SHCNRF_ShellLevel | SHCNRF_NewDelivery,
        ] {
            // SAFETY: the window is ours and the entry lives for the whole call (the shell
            // copies it).
            registration = unsafe {
                SHChangeNotifyRegister(window, sources, events, WATCH_MESSAGE, 1, &raw const entry)
            };
            if registration != 0 {
                break;
            }
        }
        if registration == 0 {
            // SAFETY: the window was made above on this thread.
            unsafe { DestroyWindow(window) };
            return None;
        }
        Some(Watch {
            window,
            registration,
        })
    }

    /// Takes the paths reported to this watch since the last call.
    ///
    /// @return the paths.
    fn take(&self) -> Vec<PathBuf> {
        let own = self.window as usize;
        CHANGES.with(|changes| {
            let Ok(mut changes) = changes.try_borrow_mut() else {
                return Vec::new();
            };
            let (mine, others): (Vec<_>, Vec<_>) =
                changes.drain(..).partition(|(window, _)| *window == own);
            *changes = others;
            mine.into_iter().map(|(_, path)| path).collect()
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: the registration was made in `start` and is ended once.
        unsafe { SHChangeNotifyDeregister(self.registration) };
        // SAFETY: the window was made in `start` on this thread and is destroyed once.
        unsafe { DestroyWindow(self.window) };
        // Reports that were posted but not taken are of no use any more.
        let _ = self.take();
    }
}

/// The window procedure of the watch window: keeps the paths of each change notification.
///
/// @param window the watch window.
/// @param message the message.
/// @param wparam the notification's lock handle (SHCNRF_NewDelivery).
/// @param lparam the id of the process that sent it.
/// @return 0 for a notification, the default answer otherwise.
unsafe extern "system" fn watch_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message != WATCH_MESSAGE {
        // SAFETY: the default procedure with the message's own arguments.
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    }
    let paths = notification_paths(wparam, lparam);
    let own = window as usize;
    CHANGES.with(|changes| {
        if let Ok(mut changes) = changes.try_borrow_mut() {
            changes.extend(paths.into_iter().map(|path| (own, path)));
        }
    });
    0
}

/// Reads the one or two items of a change notification as paths.
///
/// @param wparam the notification's lock handle.
/// @param lparam the id of the process that sent it.
/// @return the paths of the items that are on a disk.
fn notification_paths(wparam: WPARAM, lparam: LPARAM) -> Vec<PathBuf> {
    let mut items: *mut *mut ITEMIDLIST = std::ptr::null_mut();
    let mut event = 0_i32;
    let process = u32::try_from(lparam).unwrap_or(0);
    // SAFETY: the handle and process id came with the message; `items` and `event` receive the
    // notification's two item lists and its event.
    let lock = unsafe {
        SHChangeNotification_Lock(wparam as HANDLE, process, &raw mut items, &raw mut event)
    };
    if lock.is_null() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    if !items.is_null() {
        // SAFETY: a locked notification has an array of two item list pointers.
        let pair = unsafe { std::slice::from_raw_parts(items, 2) };
        paths.extend(pair.iter().filter_map(|item| path_of(*item)));
    }
    // SAFETY: the lock was taken above and is given back once.
    unsafe { SHChangeNotification_Unlock(lock) };
    paths
}

/// Turns a shell item list into a path on a disk.
///
/// @param item the item list, or null.
/// @return the path, or None for a virtual item.
fn path_of(item: *mut ITEMIDLIST) -> Option<PathBuf> {
    if item.is_null() {
        return None;
    }
    let mut buffer = vec![0_u16; LONGEST_PATH];
    let capacity = u32::try_from(buffer.len()).unwrap_or(0);
    // SAFETY: the item list is valid while the notification is locked; the buffer holds
    // `capacity` UTF-16 units.
    let found =
        unsafe { SHGetPathFromIDListEx(item, buffer.as_mut_ptr(), capacity, GPFIDL_DEFAULT) };
    if found == 0 {
        return None;
    }
    let length = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
    if length == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(buffer.get(..length)?)))
}

/// Turns text into a NUL-terminated UTF-16 string.
///
/// @param text the text.
/// @return the wide string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::{DROP_FILES_SIZE, drop_files, outcome};
    use crate::sftp::explorer_drag::{DragOutcome, DropPlace};
    use std::path::Path;
    use windows_sys::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, E_UNEXPECTED};
    use windows_sys::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_NONE};

    #[test]
    fn a_copy_over_explorer_is_the_only_drop_that_counts() {
        let shell = Some(DropPlace::Shell);
        assert_eq!(
            outcome(DRAGDROP_S_DROP, DROPEFFECT_COPY, shell, false),
            DragOutcome::Copied
        );
        // Explorer took the drop without copying.
        assert_eq!(
            outcome(DRAGDROP_S_DROP, DROPEFFECT_NONE, shell, false),
            DragOutcome::Refused
        );
        // Released over Explorer, which showed "no" (This PC): OLE cancels.
        assert_eq!(
            outcome(DRAGDROP_S_CANCEL, DROPEFFECT_NONE, shell, false),
            DragOutcome::Refused
        );
    }

    #[test]
    fn cancelled_drags_tell_where_the_button_came_up() {
        assert_eq!(
            outcome(DRAGDROP_S_CANCEL, 0, Some(DropPlace::Penssh), false),
            DragOutcome::OnPenssh
        );
        assert_eq!(
            outcome(DRAGDROP_S_CANCEL, 0, Some(DropPlace::Elsewhere), false),
            DragOutcome::Elsewhere
        );
        assert_eq!(
            outcome(DRAGDROP_S_CANCEL, 0, None, true),
            DragOutcome::Escaped
        );
        assert_eq!(outcome(E_UNEXPECTED, 0, None, false), DragOutcome::Failed);
    }

    #[test]
    fn the_file_list_is_one_wide_name_with_two_ends() {
        let bytes = drop_files(Path::new(r"C:\T\ab"));
        let header = usize::try_from(DROP_FILES_SIZE).unwrap();
        // pFiles points past the header, fWide is set.
        assert_eq!(&bytes[0..4], &DROP_FILES_SIZE.to_le_bytes());
        assert_eq!(&bytes[16..20], &1_u32.to_le_bytes());
        let units: Vec<u16> = bytes[header..]
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let mut expected: Vec<u16> = r"C:\T\ab".encode_utf16().collect();
        expected.extend([0, 0]);
        assert_eq!(units, expected);
    }
}
