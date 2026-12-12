// Design screens: none of its own (see `crate::sftp::explorer_drag`): during the drag Windows
// draws its own drag cursor.

//! The Win32 side of dragging remote rows out to Explorer (docs/spec.md, Milestone 7,
//! "Dragging to Explorer"): an OLE drag (`DoDragDrop`) of one marker file, and finding the
//! folder under the pointer when the mouse button comes up.
//!
//! winit cannot start an outgoing drag (docs/brief.md, "Known egui limits"), so PenSSH makes
//! the two COM objects `DoDragDrop` needs itself: a data object that offers the marker as
//! `CF_HDROP` and nothing else (so Explorer shows its drag cursor), and a drop source that
//! always cancels the drop when the button comes up, after it looked at what is under the
//! pointer:
//! - the top-level window: Explorer, the desktop, PenSSH or another app;
//! - the folder an Explorer window shows, through `IShellWindows` (the window whose active
//!   folder view holds the pointer, so tabs and the folder tree are told apart), or the user's
//!   and the public desktop folders;
//! - the item under the pointer, through UI Automation: the view's background (a List) or an
//!   item (a ListItem, by its shown name).
//!
//! Explorer never gets the drop, so it copies nothing and starts nothing. `DoDragDrop` runs a
//! modal loop on the UI thread, like a file dialog: winit keeps the window's events until it
//! returns, and the window's pointer is released afterwards with a posted `WM_LBUTTONUP`,
//! because the button came up inside the loop.

use std::cell::RefCell;
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC,
    E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_OUTOFMEMORY, GlobalFree, HANDLE, HWND,
    OLE_E_ADVISENOTSUPPORTED, POINT, RECT, S_OK, SysFreeString, SysStringLen,
};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, FORMATETC, STGMEDIUM,
    STGMEDIUM_0,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_NONE, DoDragDrop, OleInitialize, OleUninitialize,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetCapture, SetCapture};
use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, GPFIDL_DEFAULT, SHCreateStdEnumFmtEtc,
    SHGetKnownFolderPath, SHGetPathFromIDListEx, SID_STopLevelBrowser, ShellWindows,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClassNameW, GetClientRect, GetWindowThreadProcessId, IDC_NO, IsChild,
    LoadCursorW, PostMessageW, SetCursor, WM_LBUTTONUP, WM_MOUSEMOVE, WindowFromPoint,
};
use windows_sys::core::{BOOL, GUID, HRESULT};

use crate::sftp::explorer_drag::{
    DragOutcome, DropPlace, HitItem, Shell, ShellHit, decide, place_of,
};

mod find_folder;

#[cfg(test)]
use find_folder::Variant;
use find_folder::{decide_under_pointer, same_guid, window_under_pointer};

/// `TYMED_HGLOBAL` as the `u32` that `FORMATETC` and `STGMEDIUM` carry.
const MEDIUM_GLOBAL: u32 = 1;
/// `DVASPECT_CONTENT`.
const ASPECT_CONTENT: u32 = 1;
/// `DATADIR_GET`: the formats the data object gives.
const DIRECTION_GET: u32 = 1;
/// How far inside the window's client area the pointer must come before the drag goes back to
/// the window, in pixels, so the edge does not start and end OLE drags over and over.
const BACK_MARGIN: i32 = 8;
/// `MK_LBUTTON` in the key state of `QueryContinueDrag`.
const LEFT_BUTTON: u32 = 1;
/// `MK_LBUTTON` in the `wParam` of a mouse message.
const MOUSE_LEFT_DOWN: usize = 1;
/// The size of `DROPFILES` (four 32-bit fields and a POINT), where the file list starts.
const DROP_FILES_SIZE: u32 = 20;
/// The longest path the shell gives, in UTF-16 units.
const LONGEST_PATH: usize = 32_768;
/// `VT_I4`: a VARIANT that holds a 32-bit number.
const VARIANT_I4: u16 = 3;
/// UI Automation's control type of a list (a folder view's background).
const CONTROL_LIST: i32 = 50_008;
/// UI Automation's control type of a list item (a file or folder in a view).
const CONTROL_LIST_ITEM: i32 = 50_007;
/// UI Automation's control type of the folder tree.
const CONTROL_TREE: i32 = 50_023;
/// UI Automation's control type of a folder tree item.
const CONTROL_TREE_ITEM: i32 = 50_024;
/// How many parents are looked at above the element under the pointer (a details view cell
/// sits a level or two below its item).
const PARENTS_LOOKED_AT: usize = 6;
/// The most shell windows looked at for the one under the pointer.
const SHELL_WINDOWS_LOOKED_AT: i32 = 64;
/// How long UI Automation waits for a window that does not answer, in milliseconds.
const AUTOMATION_TIMEOUT_MS: u32 = 1_000;

/// `IID_IUnknown`: {00000000-0000-0000-C000-000000000046}.
const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
/// `IID_IDataObject`: {0000010E-0000-0000-C000-000000000046}.
const IID_DATA_OBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);
/// `IID_IDropSource`: {00000121-0000-0000-C000-000000000046}.
const IID_DROP_SOURCE: GUID = GUID::from_u128(0x00000121_0000_0000_c000_000000000046);
/// `IID_IShellWindows`.
const IID_SHELL_WINDOWS: GUID = GUID::from_u128(0x85cb6900_4d95_11cf_960c_0080c7f4ee85);
/// `IID_IServiceProvider`.
const IID_SERVICE_PROVIDER: GUID = GUID::from_u128(0x6d5140c1_7436_11ce_8034_00aa006009fa);
/// `IID_IShellBrowser`.
const IID_SHELL_BROWSER: GUID = GUID::from_u128(0x000214e2_0000_0000_c000_000000000046);
/// `IID_IFolderView`.
const IID_FOLDER_VIEW: GUID = GUID::from_u128(0xcde725b0_ccc9_4519_917e_325d72fab4ce);
/// `IID_IPersistFolder2`.
const IID_PERSIST_FOLDER2: GUID = GUID::from_u128(0x1ac3d9f0_175c_11d1_95be_00609797ea4f);
/// `IID_IUIAutomation`.
const IID_AUTOMATION: GUID = GUID::from_u128(0x30cbe57d_d9d0_452a_ab13_7ac5ac4825ee);
/// `IID_IUIAutomation2`.
const IID_AUTOMATION2: GUID = GUID::from_u128(0x34723aff_0c9d_49d0_9896_7ab52df8cd8a);
/// `CLSID_CUIAutomation`.
const CLASS_AUTOMATION: GUID = GUID::from_u128(0xff48dba4_60ef_4201_aa87_54103eef594e);

// ------------------------------------------------------------------ the shell, for the window

/// The real Windows shell: OLE drags onto Explorer and the desktop.
#[derive(Default)]
pub struct WindowsShell;

impl Shell for WindowsShell {
    /// Runs the OLE drag of a file and finds where it was dropped.
    ///
    /// @param file the marker file.
    /// @return how the drag ended.
    fn drag(&mut self, file: &Path) -> DragOutcome {
        drag_file(file)
    }
}

// ------------------------------------------------------------------ the drag

/// Drags one file with OLE until the user drops it or cancels, and finds where it was dropped.
///
/// @param file the file.
/// @return how the drag ended.
fn drag_file(file: &Path) -> DragOutcome {
    // The window that holds the pointer since the button went down (the SFTP window).
    // SAFETY: GetCapture takes no arguments and only reads this thread's state.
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
    let source = DropSource::into_com(owner);
    let mut effect = DROPEFFECT_NONE;
    // SAFETY: both objects are live COM objects with the IDataObject and IDropSource tables,
    // and `effect` receives the drop effect. The call returns when the drag ended.
    let result = unsafe { DoDragDrop(data, source, DROPEFFECT_COPY, &raw mut effect) };
    // SAFETY: `source` is the DropSource made above; this function still holds its reference.
    let decided = unsafe { (*source.cast::<DropSource>()).decided.borrow_mut().take() };
    // SAFETY: the references made by `into_com` are given back; a drop target that still
    // holds one frees the object later.
    unsafe { data_release(data) };
    // SAFETY: as above.
    unsafe { source_release(source) };
    // SAFETY: matches the OleInitialize above, on the same thread.
    unsafe { OleUninitialize() };
    let ended = outcome(result, decided);
    if ended == DragOutcome::Back {
        take_pointer_back(owner);
    } else {
        release_pointer(owner);
    }
    ended
}

/// Gives the pointer back to the window the drag started in while the button is still down:
/// the window holds the pointer again (as winit does from the button-down on) and learns where
/// it is, so the in-window drag goes on.
///
/// @param window the window, or null.
fn take_pointer_back(window: HWND) {
    if window.is_null() {
        return;
    }
    // SAFETY: `window` is a window of this thread; the button is still down.
    unsafe { SetCapture(window) };
    post_pointer_position(window, MOUSE_LEFT_DOWN);
}

/// Posts the pointer's place to a window as a mouse move, so winit (and egui) know where it is
/// after a drag in which the window saw no mouse messages.
///
/// @param window the window.
/// @param buttons the MK_* buttons held.
fn post_pointer_position(window: HWND, buttons: usize) {
    let Some((x, y)) = super::cursor_position() else {
        return;
    };
    let mut point = POINT { x, y };
    // SAFETY: `point` lives for the whole call; a stale window only makes the call fail.
    if unsafe { ScreenToClient(window, &raw mut point) } == 0 {
        return;
    }
    // The client position, as WM_MOUSEMOVE packs it: x in the low word, y in the high word.
    let packed = (point.x & 0xFFFF) | ((point.y & 0xFFFF) << 16);
    let packed = isize::try_from(packed).unwrap_or_default();
    // SAFETY: posting a message to a window of this thread.
    unsafe { PostMessageW(window, WM_MOUSEMOVE, buttons, packed) };
}

/// Tells whether the pointer is back over the window the drag started in, well inside its
/// client area.
///
/// @param owner the window the drag started in (top-level), or null.
/// @return true when the drag should go back to the window.
fn back_over(owner: HWND) -> bool {
    if owner.is_null() {
        return false;
    }
    let Some(under) = window_under_pointer() else {
        return false;
    };
    if under.root != owner {
        return false;
    }
    let mut point = under.point;
    // SAFETY: `point` lives for the whole call.
    if unsafe { ScreenToClient(owner, &raw mut point) } == 0 {
        return false;
    }
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `client` receives the rectangle and lives for the whole call.
    if unsafe { GetClientRect(owner, &raw mut client) } == 0 {
        return false;
    }
    well_inside(point, client, BACK_MARGIN)
}

/// Tells whether a point lies inside a rectangle, at least a margin away from its edges.
///
/// @param point the point.
/// @param rect the rectangle.
/// @param margin the margin, in the same units.
/// @return true when it does.
fn well_inside(point: POINT, rect: RECT, margin: i32) -> bool {
    point.x >= rect.left + margin
        && point.x < rect.right - margin
        && point.y >= rect.top + margin
        && point.y < rect.bottom - margin
}

/// Tells how a drag ended from what `DoDragDrop` returned and what the drop source decided.
///
/// @param result the result of `DoDragDrop`.
/// @param decided what the drop source decided when the button came up, or None after Escape.
/// @return the outcome.
fn outcome(result: HRESULT, decided: Option<DragOutcome>) -> DragOutcome {
    if result != DRAGDROP_S_CANCEL {
        // The drop source never lets a drop through; anything else is an error.
        return DragOutcome::Failed;
    }
    decided.unwrap_or(DragOutcome::Nothing)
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
    // egui-winit drops a button-up while it does not know where the pointer is (the window may
    // have seen it leave during the drag), so it learns the place first.
    post_pointer_position(window, 0);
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

/// A COM drop source that never lets the drop through: when the button comes up it decides
/// where the rows go and cancels the drop.
#[repr(C)]
struct DropSource {
    table: &'static DropSourceTable,
    references: AtomicU32,
    /// What the drop leads to, once the button came up or the pointer came back.
    decided: RefCell<Option<DragOutcome>>,
    /// The top-level window the drag started in, or null.
    owner: HWND,
}

impl DropSource {
    /// Makes a drop source with one reference.
    ///
    /// @param owner the window the drag started in, or null.
    /// @return the object as a COM pointer.
    fn into_com(owner: HWND) -> *mut c_void {
        let owner = if owner.is_null() {
            owner
        } else {
            // SAFETY: `owner` is a window handle; a stale one only makes the call return null.
            unsafe { GetAncestor(owner, GA_ROOT) }
        };
        let source = Box::new(DropSource {
            table: &DROP_SOURCE_TABLE,
            references: AtomicU32::new(1),
            decided: RefCell::new(None),
            owner,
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
        // SAFETY: the object came from Box::into_raw in `DropSource::into_com` and this was
        // the last reference.
        drop(unsafe { Box::from_raw(this.cast::<DropSource>()) });
    }
    left
}

/// `IDropSource::QueryContinueDrag`: Escape cancels; coming back well inside the window the
/// drag started in, with the button still down, ends the drag so the window carries it on;
/// when the button comes up, PenSSH decides where the rows go from what is under the pointer,
/// and cancels the drop, so Explorer never gets the marker.
///
/// @param this the object.
/// @param escape_pressed true when Escape was pressed.
/// @param key_state the mouse buttons and keys held (MK_*).
/// @return S_OK to go on, or DRAGDROP_S_CANCEL.
unsafe extern "system" fn source_query_continue_drag(
    this: *mut c_void,
    escape_pressed: BOOL,
    key_state: u32,
) -> HRESULT {
    if escape_pressed != 0 {
        return DRAGDROP_S_CANCEL;
    }
    // SAFETY: `this` is a live DropSource.
    let source = unsafe { &*this.cast::<DropSource>() };
    let decided = if key_state & LEFT_BUTTON != 0 {
        if !back_over(source.owner) {
            return S_OK;
        }
        DragOutcome::Back
    } else {
        decide_under_pointer()
    };
    if let Ok(mut slot) = source.decided.try_borrow_mut() {
        *slot = Some(decided);
    }
    DRAGDROP_S_CANCEL
}

/// `IDropSource::GiveFeedback`: the "no" cursor over PenSSH's own windows, where a drop does
/// nothing; Windows' own drag cursors elsewhere.
///
/// @return S_OK when the cursor was set, DRAGDROP_S_USEDEFAULTCURSORS otherwise.
unsafe extern "system" fn source_give_feedback(_this: *mut c_void, _effect: u32) -> HRESULT {
    let over_penssh = window_under_pointer().is_some_and(|under| under.place == DropPlace::Penssh);
    if !over_penssh {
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

#[cfg(test)]
mod tests {
    use super::{DROP_FILES_SIZE, Variant, drop_files, outcome, well_inside};
    use crate::sftp::explorer_drag::DragOutcome;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, E_UNEXPECTED};
    use windows_sys::Win32::Foundation::{POINT, RECT};

    #[test]
    fn the_decision_made_at_the_button_up_is_the_outcome() {
        let folder = DragOutcome::Find {
            view_folders: vec![PathBuf::from(r"D:\Photos")],
            item: None,
        };
        assert_eq!(outcome(DRAGDROP_S_CANCEL, Some(folder.clone())), folder);
        assert_eq!(
            outcome(DRAGDROP_S_CANCEL, Some(DragOutcome::Picker)),
            DragOutcome::Picker
        );
        // Escape: nothing was decided.
        assert_eq!(outcome(DRAGDROP_S_CANCEL, None), DragOutcome::Nothing);
    }

    /// Tells whether a client point counts as back inside a 1100 x 640 window.
    fn back_inside(x: i32, y: i32) -> bool {
        let client = RECT {
            left: 0,
            top: 0,
            right: 1100,
            bottom: 640,
        };
        well_inside(POINT { x, y }, client, 8)
    }

    #[test]
    fn coming_back_counts_only_well_inside_the_window() {
        assert!(back_inside(550, 320));
        assert!(back_inside(8, 8));
        assert!(back_inside(1091, 631));
        // On the edge or just past it: still outside, so the drag does not flip back and forth.
        assert!(!back_inside(7, 320));
        assert!(!back_inside(1092, 320));
        assert!(!back_inside(550, 632));
        assert!(!back_inside(-30, 320));
    }

    #[test]
    fn coming_back_is_handed_on_as_it_is() {
        assert_eq!(
            outcome(DRAGDROP_S_CANCEL, Some(DragOutcome::Back)),
            DragOutcome::Back
        );
    }

    #[test]
    fn a_drop_that_went_through_or_an_error_is_a_failure() {
        let folder = DragOutcome::Find {
            view_folders: vec![PathBuf::from(r"D:\Photos")],
            item: None,
        };
        assert_eq!(outcome(DRAGDROP_S_DROP, Some(folder)), DragOutcome::Failed);
        assert_eq!(outcome(E_UNEXPECTED, None), DragOutcome::Failed);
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

    #[test]
    fn a_variant_is_24_bytes_with_the_number_first() {
        assert_eq!(std::mem::size_of::<Variant>(), 24);
        let variant = Variant::number(7);
        assert_eq!(variant.kind, 3);
        assert_eq!(variant.value, 7);
    }
}
