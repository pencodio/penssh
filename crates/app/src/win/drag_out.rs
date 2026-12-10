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

/// Notes what the user dropped on, without touching the disk: core looks the folder up later,
/// off the UI thread.
///
/// @return what the window does.
fn decide_under_pointer() -> DragOutcome {
    decide(&shell_hit_under_pointer())
}

/// The window under the pointer.
struct UnderPointer {
    point: POINT,
    /// The window right under the pointer.
    window: HWND,
    /// Its top-level window.
    root: HWND,
    /// The top-level window's class name.
    class: String,
    place: DropPlace,
}

/// Finds the window under the pointer.
///
/// @return the window, or None when Windows does not say.
fn window_under_pointer() -> Option<UnderPointer> {
    let (x, y) = super::cursor_position()?;
    let point = POINT { x, y };
    // SAFETY: WindowFromPoint only reads the window manager's state.
    let window = unsafe { WindowFromPoint(point) };
    if window.is_null() {
        return None;
    }
    // SAFETY: `window` is a window handle; a stale one only makes the call return null.
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    let root = if root.is_null() { window } else { root };
    let mut process = 0_u32;
    // SAFETY: `process` receives the id and lives for the whole call.
    unsafe { GetWindowThreadProcessId(root, &raw mut process) };
    // SAFETY: GetCurrentProcessId takes no arguments.
    let own = process == unsafe { GetCurrentProcessId() };
    let class = class_name(root);
    let place = place_of(&class, own);
    Some(UnderPointer {
        point,
        window,
        root,
        class,
        place,
    })
}

/// Finds everything about the place under the pointer that the drop decision needs.
///
/// @return the place, the folders its view shows and the item under the pointer.
fn shell_hit_under_pointer() -> ShellHit {
    let Some(under) = window_under_pointer() else {
        return ShellHit {
            place: DropPlace::Elsewhere,
            view_folders: Vec::new(),
            item: HitItem::Other,
        };
    };
    if under.place != DropPlace::Shell {
        return ShellHit {
            place: under.place,
            view_folders: Vec::new(),
            item: HitItem::Other,
        };
    }
    let view_folders: Vec<PathBuf> = if under.class == "Progman" || under.class == "WorkerW" {
        [FOLDERID_Desktop, FOLDERID_PublicDesktop]
            .iter()
            .filter_map(known_folder)
            .collect()
    } else {
        explorer_view_folder(under.root, under.window)
            .into_iter()
            .collect()
    };
    let item = if view_folders.is_empty() {
        HitItem::Other
    } else {
        item_at(under.point)
    };
    ShellHit {
        place: under.place,
        view_folders,
        item,
    }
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

/// Reads the path of a known folder (the desktop).
///
/// @param id the known folder's id.
/// @return its path, or None.
fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: `id` lives for the whole call and `text` receives a string the shell allocated.
    let result = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &raw mut text) };
    if text.is_null() {
        return None;
    }
    let path = (result >= 0).then(|| PathBuf::from(OsString::from_wide(&wide_until_nul(text))));
    // SAFETY: the string was allocated by the shell with CoTaskMemAlloc and is freed once.
    unsafe { CoTaskMemFree(text.cast::<c_void>().cast_const()) };
    path
}

/// Copies a NUL-terminated UTF-16 string.
///
/// @param text the string, not null.
/// @return its units without the NUL.
fn wide_until_nul(text: *const u16) -> Vec<u16> {
    let mut units = Vec::new();
    while units.len() < LONGEST_PATH {
        // SAFETY: the string is NUL-terminated and reading stops at the NUL, so the place is
        // inside it.
        let place = unsafe { text.add(units.len()) };
        // SAFETY: as above.
        let unit = unsafe { *place };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    units
}

/// Turns a shell item list into a path on a disk.
///
/// @param item the item list, or null.
/// @return the path, or None for a virtual item (This PC, a phone, a library, inside a zip).
fn path_of(item: *const ITEMIDLIST) -> Option<PathBuf> {
    if item.is_null() {
        return None;
    }
    let mut buffer = vec![0_u16; LONGEST_PATH];
    let capacity = u32::try_from(buffer.len()).unwrap_or(0);
    // SAFETY: the item list is valid; the buffer holds `capacity` UTF-16 units.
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

// ------------------------------------------------------------------ COM objects of others

/// The start of a COM object: a pointer to its function table.
#[repr(C)]
struct ComObject {
    table: *const c_void,
}

/// The `IUnknown` part of every COM function table.
#[repr(C)]
struct UnknownTable {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// The `IOleWindow` part of `IShellBrowser` and `IShellView`.
#[repr(C)]
struct OleWindowTable {
    unknown: UnknownTable,
    get_window: unsafe extern "system" fn(*mut c_void, *mut HWND) -> HRESULT,
}

/// `IShellWindows` (ExDisp.h), up to `Item`; the four calls after `IUnknown` are `IDispatch`'s.
#[repr(C)]
struct ShellWindowsTable {
    unknown: UnknownTable,
    dispatch: [usize; 4],
    count: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    item: unsafe extern "system" fn(*mut c_void, Variant, *mut *mut c_void) -> HRESULT,
}

/// `IServiceProvider` (ServProv.h).
#[repr(C)]
struct ServiceProviderTable {
    unknown: UnknownTable,
    query_service: unsafe extern "system" fn(
        *mut c_void,
        *const GUID,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
}

/// `IShellBrowser` (ShObjIdl_core.h), up to `QueryActiveShellView`.
#[repr(C)]
struct ShellBrowserTable {
    window: OleWindowTable,
    context_sensitive_help: usize,
    /// InsertMenusSB to SendControlMsg.
    others: [usize; 10],
    query_active_shell_view: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

/// `IFolderView` (ShObjIdl_core.h), up to `GetFolder`.
#[repr(C)]
struct FolderViewTable {
    unknown: UnknownTable,
    get_current_view_mode: usize,
    set_current_view_mode: usize,
    get_folder: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
}

/// `IPersistFolder2` (ShObjIdl_core.h).
#[repr(C)]
struct PersistFolder2Table {
    unknown: UnknownTable,
    get_class_id: usize,
    initialize: usize,
    get_cur_folder: unsafe extern "system" fn(*mut c_void, *mut *mut ITEMIDLIST) -> HRESULT,
}

/// `IUIAutomation` (UIAutomationClient.h), up to `ControlViewWalker`.
#[repr(C)]
struct AutomationTable {
    unknown: UnknownTable,
    /// CompareElements to ElementFromHandle.
    before_point: [usize; 4],
    element_from_point: unsafe extern "system" fn(*mut c_void, POINT, *mut *mut c_void) -> HRESULT,
    /// GetFocusedElement to CreateTreeWalker.
    before_walker: [usize; 6],
    control_view_walker: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

/// `IUIAutomation2`, up to `put_TransactionTimeout`.
#[repr(C)]
struct Automation2Table {
    unknown: UnknownTable,
    /// The `IUIAutomation` methods, then get_AutoSetFocus, put_AutoSetFocus and
    /// get_ConnectionTimeout.
    before_timeouts: [usize; 58],
    set_connection_timeout: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    /// get_TransactionTimeout.
    before_transaction: usize,
    set_transaction_timeout: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
}

/// `IUIAutomationTreeWalker`, up to `GetParentElement`.
#[repr(C)]
struct TreeWalkerTable {
    unknown: UnknownTable,
    get_parent_element:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
}

/// `IUIAutomationElement`, up to `CurrentName`.
#[repr(C)]
struct ElementTable {
    unknown: UnknownTable,
    /// SetFocus to CurrentProcessId.
    before_type: [usize; 18],
    current_control_type: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    current_localized_control_type: usize,
    current_name: unsafe extern "system" fn(*mut c_void, *mut *const u16) -> HRESULT,
}

/// A VARIANT (OAIdl.h): 24 bytes on 64-bit Windows. Only `VT_I4` is made here.
#[repr(C)]
struct Variant {
    kind: u16,
    reserved: [u16; 3],
    value: i64,
    rest: i64,
}

impl Variant {
    /// A VARIANT that holds a 32-bit number.
    ///
    /// @param value the number.
    /// @return the VARIANT.
    fn number(value: i32) -> Variant {
        Variant {
            kind: VARIANT_I4,
            reserved: [0; 3],
            value: i64::from(value),
            rest: 0,
        }
    }
}

/// A COM object of another component, released when dropped.
struct ComPointer(*mut c_void);

impl ComPointer {
    /// Wraps an interface pointer a call gave back.
    ///
    /// @param result the call's result.
    /// @param pointer the pointer it gave.
    /// @return the object, or None when the call failed or gave nothing.
    fn from_call(result: HRESULT, pointer: *mut c_void) -> Option<ComPointer> {
        if pointer.is_null() {
            return None;
        }
        let object = ComPointer(pointer);
        (result >= 0).then_some(object)
    }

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

    /// Asks the object for another interface.
    ///
    /// @param id the interface.
    /// @return the interface, or None.
    fn query(&self, id: &GUID) -> Option<ComPointer> {
        let mut out: *mut c_void = std::ptr::null_mut();
        let query = self.table::<UnknownTable>().query_interface;
        // SAFETY: the object is alive, `id` lives for the whole call and `out` receives the
        // pointer.
        let result = unsafe { query(self.0, id, &raw mut out) };
        ComPointer::from_call(result, out)
    }
}

impl Drop for ComPointer {
    fn drop(&mut self) {
        let release = self.table::<UnknownTable>().release;
        // SAFETY: the object is alive and this is the one reference this value holds.
        unsafe { release(self.0) };
    }
}

/// Makes a COM object.
///
/// @param class the class id.
/// @param interface the interface id.
/// @param context where the object may run.
/// @return the object, or None.
fn create(class: &GUID, interface: &GUID, context: u32) -> Option<ComPointer> {
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: the ids live for the whole call and `out` receives the interface pointer.
    let result = unsafe {
        CoCreateInstance(
            class,
            std::ptr::null_mut(),
            context,
            interface,
            &raw mut out,
        )
    };
    ComPointer::from_call(result, out)
}

/// Finds the folder an Explorer window shows, when the pointer is inside its active folder
/// view.
///
/// @param root the Explorer window (top-level).
/// @param hit the window right under the pointer.
/// @return the folder, or None when the pointer is elsewhere in the window (the folder tree,
///   the address bar) or the view shows no folder on a disk.
fn explorer_view_folder(root: HWND, hit: HWND) -> Option<PathBuf> {
    let windows = create(&ShellWindows, &IID_SHELL_WINDOWS, CLSCTX_ALL)?;
    let table = windows.table::<ShellWindowsTable>();
    let mut count = 0_i32;
    // SAFETY: the object is a live IShellWindows and `count` receives a number.
    if unsafe { (table.count)(windows.0, &raw mut count) } < 0 {
        return None;
    }
    for index in 0..count.min(SHELL_WINDOWS_LOOKED_AT) {
        let mut item: *mut c_void = std::ptr::null_mut();
        // SAFETY: the object is alive and `item` receives an IDispatch.
        let result = unsafe { (table.item)(windows.0, Variant::number(index), &raw mut item) };
        let Some(item) = ComPointer::from_call(result, item) else {
            continue;
        };
        if let Some(folder) = folder_of_browser(&item, root, hit) {
            return folder;
        }
    }
    None
}

/// Reads the folder of one Explorer window (or tab) of the shell's list, when it is the one
/// under the pointer.
///
/// @param item the window's entry in `IShellWindows`.
/// @param root the Explorer window under the pointer.
/// @param hit the window right under the pointer.
/// @return None when this entry is another window or tab or the pointer is not in its folder
///   view, or Some with its folder (None when the view shows no folder on a disk).
fn folder_of_browser(item: &ComPointer, root: HWND, hit: HWND) -> Option<Option<PathBuf>> {
    let provider = item.query(&IID_SERVICE_PROVIDER)?;
    let mut out: *mut c_void = std::ptr::null_mut();
    let query_service = provider.table::<ServiceProviderTable>().query_service;
    // SAFETY: the object is alive, the ids live for the whole call and `out` receives an
    // IShellBrowser.
    let result = unsafe {
        query_service(
            provider.0,
            &SID_STopLevelBrowser,
            &IID_SHELL_BROWSER,
            &raw mut out,
        )
    };
    let browser = ComPointer::from_call(result, out)?;
    let browser_table = browser.table::<ShellBrowserTable>();
    let mut frame: HWND = std::ptr::null_mut();
    // SAFETY: the object is a live IShellBrowser and `frame` receives its window.
    if unsafe { (browser_table.window.get_window)(browser.0, &raw mut frame) } < 0
        || frame.is_null()
    {
        return None;
    }
    // SAFETY: `frame` is a window handle; a stale one only makes the call return null.
    if unsafe { GetAncestor(frame, GA_ROOT) } != root {
        return None;
    }
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: the object is alive and `out` receives an IShellView.
    let result = unsafe { (browser_table.query_active_shell_view)(browser.0, &raw mut out) };
    let view = ComPointer::from_call(result, out)?;
    let mut view_window: HWND = std::ptr::null_mut();
    // SAFETY: IShellView starts with IOleWindow; `view_window` receives its window.
    if unsafe { (view.table::<OleWindowTable>().get_window)(view.0, &raw mut view_window) } < 0
        || view_window.is_null()
    {
        return None;
    }
    // The view of another tab of the same window, or the pointer outside the folder view.
    // SAFETY: both are window handles; stale ones only make the call return false.
    let inside = view_window == hit || unsafe { IsChild(view_window, hit) } != 0;
    if !inside {
        return None;
    }
    Some(view_folder(&view))
}

/// Reads the folder a shell view shows.
///
/// @param view the IShellView.
/// @return its path, or None when it is not a folder on a disk.
fn view_folder(view: &ComPointer) -> Option<PathBuf> {
    let folder_view = view.query(&IID_FOLDER_VIEW)?;
    let mut out: *mut c_void = std::ptr::null_mut();
    let get_folder = folder_view.table::<FolderViewTable>().get_folder;
    // SAFETY: the object is a live IFolderView and `out` receives an IPersistFolder2.
    let result = unsafe { get_folder(folder_view.0, &IID_PERSIST_FOLDER2, &raw mut out) };
    let persist = ComPointer::from_call(result, out)?;
    let mut list: *mut ITEMIDLIST = std::ptr::null_mut();
    let get_cur_folder = persist.table::<PersistFolder2Table>().get_cur_folder;
    // SAFETY: the object is alive and `list` receives an item list the shell allocated.
    let result = unsafe { get_cur_folder(persist.0, &raw mut list) };
    if list.is_null() {
        return None;
    }
    let path = if result >= 0 { path_of(list) } else { None };
    // SAFETY: the item list was allocated with CoTaskMemAlloc and is freed once.
    unsafe { CoTaskMemFree(list.cast::<c_void>().cast_const()) };
    path
}

/// Makes UI Automation give up on a window that does not answer (a hung Explorer) after a
/// short time, where Windows offers it (`IUIAutomation2`, Windows 8 and later).
///
/// @param automation the UI Automation object.
fn limit_waiting(automation: &ComPointer) {
    let Some(automation2) = automation.query(&IID_AUTOMATION2) else {
        return;
    };
    let table = automation2.table::<Automation2Table>();
    // SAFETY: the object is a live IUIAutomation2; the call takes a number.
    let _ = unsafe { (table.set_connection_timeout)(automation2.0, AUTOMATION_TIMEOUT_MS) };
    // SAFETY: as above.
    let _ = unsafe { (table.set_transaction_timeout)(automation2.0, AUTOMATION_TIMEOUT_MS) };
}

/// Finds with UI Automation what is under the pointer in a folder view: its background, an
/// item (by its shown name), or anything else.
///
/// @param point the pointer, in screen pixels.
/// @return what is there.
fn item_at(point: POINT) -> HitItem {
    let Some(automation) = create(&CLASS_AUTOMATION, &IID_AUTOMATION, CLSCTX_INPROC_SERVER) else {
        return HitItem::Other;
    };
    limit_waiting(&automation);
    let table = automation.table::<AutomationTable>();
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: the object is a live IUIAutomation and `out` receives an element.
    let result = unsafe { (table.element_from_point)(automation.0, point, &raw mut out) };
    let Some(mut element) = ComPointer::from_call(result, out) else {
        return HitItem::Other;
    };
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: as above; `out` receives a tree walker.
    let result = unsafe { (table.control_view_walker)(automation.0, &raw mut out) };
    let Some(walker) = ComPointer::from_call(result, out) else {
        return HitItem::Other;
    };
    for _ in 0..PARENTS_LOOKED_AT {
        let mut kind = 0_i32;
        let control_type = element.table::<ElementTable>().current_control_type;
        // SAFETY: the object is a live IUIAutomationElement and `kind` receives a number.
        if unsafe { control_type(element.0, &raw mut kind) } < 0 {
            return HitItem::Other;
        }
        match kind {
            CONTROL_LIST => return HitItem::Background,
            CONTROL_LIST_ITEM => {
                return element_name(&element).map_or(HitItem::Other, HitItem::Item);
            }
            CONTROL_TREE | CONTROL_TREE_ITEM => return HitItem::Other,
            _ => {}
        }
        let mut out: *mut c_void = std::ptr::null_mut();
        let get_parent = walker.table::<TreeWalkerTable>().get_parent_element;
        // SAFETY: both objects are alive and `out` receives the parent element.
        let result = unsafe { get_parent(walker.0, element.0, &raw mut out) };
        let Some(parent) = ComPointer::from_call(result, out) else {
            return HitItem::Other;
        };
        element = parent;
    }
    HitItem::Other
}

/// Reads a UI Automation element's name.
///
/// @param element the element.
/// @return the name, or None.
fn element_name(element: &ComPointer) -> Option<String> {
    let mut name: *const u16 = std::ptr::null();
    let current_name = element.table::<ElementTable>().current_name;
    // SAFETY: the object is a live IUIAutomationElement and `name` receives a BSTR.
    let result = unsafe { current_name(element.0, &raw mut name) };
    if name.is_null() {
        return None;
    }
    // SAFETY: `name` is a BSTR, which knows its length.
    let length = usize::try_from(unsafe { SysStringLen(name) }).unwrap_or(0);
    // SAFETY: a BSTR holds `length` UTF-16 units.
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, length) });
    // SAFETY: the BSTR was allocated for this call and is freed once.
    unsafe { SysFreeString(name) };
    (result >= 0).then_some(text)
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
