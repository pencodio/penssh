// Design screens: none of its own (the Win32 side of the drag drawn on 2.9).

//! Finding what is under the pointer when the button comes up: the window, the Explorer folder
//! view and the folder item, through the COM interfaces of Explorer and UI Automation.

use super::{
    AUTOMATION_TIMEOUT_MS, CLASS_AUTOMATION, CLSCTX_ALL, CLSCTX_INPROC_SERVER, CONTROL_LIST,
    CONTROL_LIST_ITEM, CONTROL_TREE, CONTROL_TREE_ITEM, CoCreateInstance, CoTaskMemFree,
    DragOutcome, DropPlace, FOLDERID_Desktop, FOLDERID_PublicDesktop, GA_ROOT, GPFIDL_DEFAULT,
    GUID, GetAncestor, GetClassNameW, GetCurrentProcessId, GetWindowThreadProcessId, HRESULT, HWND,
    HitItem, IID_AUTOMATION, IID_AUTOMATION2, IID_FOLDER_VIEW, IID_PERSIST_FOLDER2,
    IID_SERVICE_PROVIDER, IID_SHELL_BROWSER, IID_SHELL_WINDOWS, ITEMIDLIST, IsChild, LONGEST_PATH,
    OsString, OsStringExt, PARENTS_LOOKED_AT, POINT, PathBuf, SHELL_WINDOWS_LOOKED_AT,
    SHGetKnownFolderPath, SHGetPathFromIDListEx, SID_STopLevelBrowser, ShellHit, ShellWindows,
    SysFreeString, SysStringLen, VARIANT_I4, WindowFromPoint, c_void, decide, place_of,
};

/// Notes what the user dropped on, without touching the disk: core looks the folder up later,
/// off the UI thread.
///
/// @return what the window does.
pub(super) fn decide_under_pointer() -> DragOutcome {
    decide(&shell_hit_under_pointer())
}

/// The window under the pointer.
pub(super) struct UnderPointer {
    pub(super) point: POINT,
    /// The window right under the pointer.
    pub(super) window: HWND,
    /// Its top-level window.
    pub(super) root: HWND,
    /// The top-level window's class name.
    pub(super) class: String,
    pub(super) place: DropPlace,
}

/// Finds the window under the pointer.
///
/// @return the window, or None when Windows does not say.
pub(super) fn window_under_pointer() -> Option<UnderPointer> {
    let (x, y) = super::super::cursor_position()?;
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
pub(super) fn shell_hit_under_pointer() -> ShellHit {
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
pub(super) fn class_name(window: HWND) -> String {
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
pub(super) fn known_folder(id: &GUID) -> Option<PathBuf> {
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
pub(super) fn wide_until_nul(text: *const u16) -> Vec<u16> {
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
pub(super) fn path_of(item: *const ITEMIDLIST) -> Option<PathBuf> {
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
pub(super) fn same_guid(one: &GUID, other: &GUID) -> bool {
    one.data1 == other.data1
        && one.data2 == other.data2
        && one.data3 == other.data3
        && one.data4 == other.data4
}

// ------------------------------------------------------------------ COM objects of others

/// The start of a COM object: a pointer to its function table.
#[repr(C)]
pub(super) struct ComObject {
    table: *const c_void,
}

/// The `IUnknown` part of every COM function table.
#[repr(C)]
pub(super) struct UnknownTable {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// The `IOleWindow` part of `IShellBrowser` and `IShellView`.
#[repr(C)]
pub(super) struct OleWindowTable {
    unknown: UnknownTable,
    get_window: unsafe extern "system" fn(*mut c_void, *mut HWND) -> HRESULT,
}

/// `IShellWindows` (ExDisp.h), up to `Item`; the four calls after `IUnknown` are `IDispatch`'s.
#[repr(C)]
pub(super) struct ShellWindowsTable {
    unknown: UnknownTable,
    dispatch: [usize; 4],
    count: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    item: unsafe extern "system" fn(*mut c_void, Variant, *mut *mut c_void) -> HRESULT,
}

/// `IServiceProvider` (ServProv.h).
#[repr(C)]
pub(super) struct ServiceProviderTable {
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
pub(super) struct ShellBrowserTable {
    window: OleWindowTable,
    context_sensitive_help: usize,
    /// InsertMenusSB to SendControlMsg.
    others: [usize; 10],
    query_active_shell_view: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

/// `IFolderView` (ShObjIdl_core.h), up to `GetFolder`.
#[repr(C)]
pub(super) struct FolderViewTable {
    unknown: UnknownTable,
    get_current_view_mode: usize,
    set_current_view_mode: usize,
    get_folder: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
}

/// `IPersistFolder2` (ShObjIdl_core.h).
#[repr(C)]
pub(super) struct PersistFolder2Table {
    unknown: UnknownTable,
    get_class_id: usize,
    initialize: usize,
    get_cur_folder: unsafe extern "system" fn(*mut c_void, *mut *mut ITEMIDLIST) -> HRESULT,
}

/// `IUIAutomation` (UIAutomationClient.h), up to `ControlViewWalker`.
#[repr(C)]
pub(super) struct AutomationTable {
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
pub(super) struct Automation2Table {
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
pub(super) struct TreeWalkerTable {
    unknown: UnknownTable,
    get_parent_element:
        unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
}

/// `IUIAutomationElement`, up to `CurrentName`.
#[repr(C)]
pub(super) struct ElementTable {
    unknown: UnknownTable,
    /// SetFocus to CurrentProcessId.
    before_type: [usize; 18],
    current_control_type: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    current_localized_control_type: usize,
    current_name: unsafe extern "system" fn(*mut c_void, *mut *const u16) -> HRESULT,
}

/// A VARIANT (OAIdl.h): 24 bytes on 64-bit Windows. Only `VT_I4` is made here.
#[repr(C)]
pub(super) struct Variant {
    pub(super) kind: u16,
    pub(super) reserved: [u16; 3],
    pub(super) value: i64,
    pub(super) rest: i64,
}

impl Variant {
    /// A VARIANT that holds a 32-bit number.
    ///
    /// @param value the number.
    /// @return the VARIANT.
    pub(super) fn number(value: i32) -> Variant {
        Variant {
            kind: VARIANT_I4,
            reserved: [0; 3],
            value: i64::from(value),
            rest: 0,
        }
    }
}

/// A COM object of another component, released when dropped.
pub(super) struct ComPointer(*mut c_void);

impl ComPointer {
    /// Wraps an interface pointer a call gave back.
    ///
    /// @param result the call's result.
    /// @param pointer the pointer it gave.
    /// @return the object, or None when the call failed or gave nothing.
    pub(super) fn from_call(result: HRESULT, pointer: *mut c_void) -> Option<ComPointer> {
        if pointer.is_null() {
            return None;
        }
        let object = ComPointer(pointer);
        (result >= 0).then_some(object)
    }

    /// The object's function table, read as `T`.
    ///
    /// @return the table.
    pub(super) fn table<T>(&self) -> &T {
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
    pub(super) fn query(&self, id: &GUID) -> Option<ComPointer> {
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
pub(super) fn create(class: &GUID, interface: &GUID, context: u32) -> Option<ComPointer> {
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
pub(super) fn explorer_view_folder(root: HWND, hit: HWND) -> Option<PathBuf> {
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
pub(super) fn folder_of_browser(
    item: &ComPointer,
    root: HWND,
    hit: HWND,
) -> Option<Option<PathBuf>> {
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
pub(super) fn view_folder(view: &ComPointer) -> Option<PathBuf> {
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
pub(super) fn limit_waiting(automation: &ComPointer) {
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
pub(super) fn item_at(point: POINT) -> HitItem {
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
pub(super) fn element_name(element: &ComPointer) -> Option<String> {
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
