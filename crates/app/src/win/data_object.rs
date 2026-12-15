// Design screens: none of its own (the Win32 side of the drag drawn on 2.9).

//! The COM data object PenSSH hands to Windows: the marker file of the drag of remote rows out
//! to Explorer (`drag_out`), and what Cut and Copy put on the Windows clipboard (`clipboard`):
//! a file list as `CF_HDROP` with its "Preferred DropEffect", or text.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DV_E_FORMATETC, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_OUTOFMEMORY,
    GlobalFree, HANDLE, OLE_E_ADVISENOTSUPPORTED, S_OK,
};
use windows_sys::Win32::System::Com::{FORMATETC, STGMEDIUM, STGMEDIUM_0};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::UI::Shell::SHCreateStdEnumFmtEtc;
use windows_sys::core::{BOOL, GUID, HRESULT};

/// `TYMED_HGLOBAL` as the `u32` that `FORMATETC` and `STGMEDIUM` carry.
pub(super) const MEDIUM_GLOBAL: u32 = 1;
/// `DVASPECT_CONTENT`.
pub(super) const ASPECT_CONTENT: u32 = 1;
/// `DATADIR_GET`: the formats the data object gives.
const DIRECTION_GET: u32 = 1;

/// The size of `DROPFILES` (four 32-bit fields and a POINT), where the file list starts.
pub(super) const DROP_FILES_SIZE: u32 = 20;

/// `IID_IUnknown`: {00000000-0000-0000-C000-000000000046}.
pub(super) const IID_UNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
/// `IID_IDataObject`: {0000010E-0000-0000-C000-000000000046}.
const IID_DATA_OBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);

/// Builds a `CF_HDROP` block (`DROPFILES` followed by the file list) for files and folders.
/// Long paths are kept as they are.
///
/// @param paths the full paths.
/// @return the bytes.
pub(super) fn drop_files(paths: &[PathBuf]) -> Vec<u8> {
    let mut bytes = Vec::new();
    // pFiles: where the list starts.
    bytes.extend_from_slice(&DROP_FILES_SIZE.to_le_bytes());
    // pt.x, pt.y and fNC: no drop point.
    bytes.extend_from_slice(&[0; 12]);
    // fWide: the names are UTF-16.
    bytes.extend_from_slice(&1_u32.to_le_bytes());
    for path in paths {
        for unit in path.as_os_str().encode_wide() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        // The name's end.
        bytes.extend_from_slice(&[0; 2]);
    }
    // The list's end.
    bytes.extend_from_slice(&[0; 2]);
    bytes
}

/// One format the data object offers, with its bytes, handed out in global memory.
pub(super) struct Offered {
    /// The clipboard format: `CF_HDROP`, `CF_UNICODETEXT` or a registered one.
    pub(super) format: u16,
    /// The bytes.
    pub(super) bytes: Vec<u8>,
}

// ------------------------------------------------------------------ the data object

/// The function table of `IDataObject` (ObjIdl.h). Also used to call another program's data
/// object (the one on the Windows clipboard).
#[repr(C)]
pub(super) struct DataObjectTable {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    pub(super) release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    get_data_here:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    query_get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC) -> HRESULT,
    get_canonical_format_etc:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut FORMATETC) -> HRESULT,
    pub(super) set_data:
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

/// A format in global memory, as a `FORMATETC` names it.
///
/// @param format the clipboard format.
/// @return the description.
pub(super) fn global_format(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: ASPECT_CONTENT,
        lindex: -1,
        tymed: MEDIUM_GLOBAL,
    }
}

/// A COM data object that offers some formats, each in global memory. It frees itself when the
/// last reference is released, which can be after the drag (Explorer copies in the background)
/// or after the clipboard copied its data.
#[repr(C)]
pub(super) struct DataObject {
    table: &'static DataObjectTable,
    references: AtomicU32,
    /// The formats, in the order they are listed.
    offered: Vec<Offered>,
}

impl DataObject {
    /// Makes a data object with one reference.
    ///
    /// @param offered the formats and their bytes.
    /// @return the object as a COM pointer.
    pub(super) fn into_com(offered: Vec<Offered>) -> *mut c_void {
        let object = Box::new(DataObject {
            table: &DATA_OBJECT_TABLE,
            references: AtomicU32::new(1),
            offered,
        });
        Box::into_raw(object).cast::<c_void>()
    }

    /// Finds the bytes of a requested format.
    ///
    /// @param format the requested format.
    /// @return the bytes, or None when the format is not offered.
    fn bytes_of(&self, format: &FORMATETC) -> Option<&[u8]> {
        if format.dwAspect != ASPECT_CONTENT || format.tymed & MEDIUM_GLOBAL == 0 {
            return None;
        }
        self.offered
            .iter()
            .find(|offered| offered.format == format.cfFormat)
            .map(|offered| offered.bytes.as_slice())
    }
}

/// Copies bytes into new movable global memory, as the clipboard formats need.
///
/// @param bytes the bytes.
/// @return the memory, or None when it could not be had.
pub(super) fn global_copy(bytes: &[u8]) -> Option<HANDLE> {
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
pub(super) unsafe extern "system" fn data_release(this: *mut c_void) -> u32 {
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

/// `IDataObject::GetData`: hands out a new copy of an offered format.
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
    // SAFETY: `this` is a live DataObject.
    let object = unsafe { &*this.cast::<DataObject>() };
    // SAFETY: COM passes a valid FORMATETC.
    let Some(bytes) = object.bytes_of(unsafe { &*format }) else {
        return DV_E_FORMATETC;
    };
    let Some(global) = global_copy(bytes) else {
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
/// @param this the object.
/// @param format the format.
/// @return S_OK for an offered format, DV_E_FORMATETC otherwise.
unsafe extern "system" fn data_query_get_data(
    this: *mut c_void,
    format: *const FORMATETC,
) -> HRESULT {
    if format.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: `this` is a live DataObject.
    let object = unsafe { &*this.cast::<DataObject>() };
    // SAFETY: COM passes a valid FORMATETC.
    if object.bytes_of(unsafe { &*format }).is_some() {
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

/// `IDataObject::EnumFormatEtc`: lists the offered formats.
///
/// @param this the object.
/// @param direction DATADIR_GET or DATADIR_SET.
/// @param out receives the enumerator.
/// @return S_OK, or E_NOTIMPL for DATADIR_SET.
unsafe extern "system" fn data_enum_format_etc(
    this: *mut c_void,
    direction: u32,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    if direction != DIRECTION_GET {
        return E_NOTIMPL;
    }
    // SAFETY: `this` is a live DataObject.
    let object = unsafe { &*this.cast::<DataObject>() };
    let formats: Vec<FORMATETC> = object
        .offered
        .iter()
        .map(|offered| global_format(offered.format))
        .collect();
    let count = u32::try_from(formats.len()).unwrap_or(0);
    // SAFETY: `count` FORMATETCs that live for the whole call; the shell copies them.
    unsafe { SHCreateStdEnumFmtEtc(count, formats.as_ptr(), out) }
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

#[cfg(test)]
mod tests {
    use super::{DROP_FILES_SIZE, drop_files};
    use std::path::PathBuf;

    #[test]
    fn the_file_list_is_one_wide_name_with_two_ends() {
        let bytes = drop_files(&[PathBuf::from(r"C:\T\ab")]);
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
