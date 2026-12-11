//! The Authenticode signer of a program (docs/spec.md, Milestone 11, "Who asks"): "Signed by
//! Anthropic, PBC" or "Not signed" in the access prompt. A file's own signature is checked first
//! (`WinVerifyTrust`), then the Windows catalogs, which sign most programs of Windows itself.
//! The check reads the whole file, so it runs off the UI thread and is kept per path while
//! PenSSH runs. Like the rest of the prompt it helps the user recognise a program; it is no proof
//! of who asks.

use std::collections::HashMap;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{HANDLE, HWND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Cryptography::Catalog::{
    CATALOG_INFO, CryptCATAdminAcquireContext2, CryptCATAdminCalcHashFromFileHandle2,
    CryptCATAdminEnumCatalogFromHash, CryptCATAdminReleaseCatalogContext,
    CryptCATAdminReleaseContext, CryptCATCatalogInfoFromContext,
};
use windows_sys::Win32::Security::Cryptography::{
    CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW,
};
use windows_sys::Win32::Security::WinTrust::{
    CRYPT_PROVIDER_CERT, CRYPT_PROVIDER_SGNR, WINTRUST_ACTION_GENERIC_VERIFY_V2,
    WINTRUST_CATALOG_INFO, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_CATALOG, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
    WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};

/// What the prompt says about a program's signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signer {
    /// A valid signature: the signer certificate's name, "Anthropic, PBC".
    Signed(String),
    /// No signature, or one that does not verify.
    NotSigned,
}

impl Signer {
    /// The line the prompt shows: "Signed by Anthropic, PBC" or "Not signed".
    ///
    /// @return the line.
    pub fn text(&self) -> String {
        match self {
            Signer::Signed(name) => format!("Signed by {name}"),
            Signer::NotSigned => "Not signed".to_owned(),
        }
    }
}

/// A path as a NUL-terminated UTF-16 string.
///
/// @param path the path.
/// @return the wide string.
fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// Checks a program's signature: its own, then the Windows catalogs.
///
/// @param path the program's full path.
/// @return the signer, or NotSigned.
pub fn signer_of(path: &Path) -> Signer {
    embedded_signer(path)
        .or_else(|| catalog_signer(path))
        .map_or(Signer::NotSigned, Signer::Signed)
}

/// Runs `WinVerifyTrust` on prepared data and reads the signer's name, then closes the state.
///
/// @param data the trust data with its union set; its state fields are changed here.
/// @return the signer's name when the signature verifies.
fn verify(data: &mut WINTRUST_DATA) -> Option<String> {
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    let window: HWND = INVALID_HANDLE_VALUE;
    let pointer: *mut WINTRUST_DATA = data;
    // SAFETY: `action` and `data` live for the call; `data` points at valid file or catalog
    // info set by the caller.
    let status = unsafe { WinVerifyTrust(window, &raw mut action, pointer.cast()) };
    let name = if status == 0 {
        signer_name(data.hWVTStateData)
    } else {
        None
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: closes the state the call above opened; the same live pointers.
    unsafe { WinVerifyTrust(window, &raw mut action, pointer.cast()) };
    name
}

/// The simple name of the signer certificate of a verified file.
///
/// @param state the state `WinVerifyTrust` left open.
/// @return the name, or None when it cannot be read.
fn signer_name(state: HANDLE) -> Option<String> {
    // SAFETY: `state` is the open state of a successful WinVerifyTrust.
    let provider = unsafe { WTHelperProvDataFromStateData(state) };
    if provider.is_null() {
        return None;
    }
    // SAFETY: `provider` came from the state above and lives until it is closed.
    let signer_pointer = unsafe { WTHelperGetProvSignerFromChain(provider, 0, 0, 0) };
    if signer_pointer.is_null() {
        return None;
    }
    // SAFETY: the pointer is valid while the state is open; the structure is plain data.
    let signer: CRYPT_PROVIDER_SGNR = unsafe { *signer_pointer };
    if signer.csCertChain == 0 || signer.pasCertChain.is_null() {
        return None;
    }
    // SAFETY: the chain has at least one entry; the first is the signer's own certificate.
    let first: CRYPT_PROVIDER_CERT = unsafe { *signer.pasCertChain };
    if first.pCert.is_null() {
        return None;
    }
    // SAFETY: a size query with no buffer.
    let length = unsafe {
        CertGetNameStringW(
            first.pCert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            std::ptr::null_mut(),
            0,
        )
    };
    if length <= 1 {
        return None;
    }
    let mut buffer = vec![0_u16; usize::try_from(length).ok()?];
    // SAFETY: `buffer` has room for `length` units.
    let written = unsafe {
        CertGetNameStringW(
            first.pCert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            buffer.as_mut_ptr(),
            length,
        )
    };
    let written = usize::try_from(written).ok()?.saturating_sub(1);
    let name = String::from_utf16_lossy(buffer.get(..written)?);
    let name = name.trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// The signer of a file's own (embedded) signature.
///
/// @param path the file.
/// @return the signer's name, or None.
fn embedded_signer(path: &Path) -> Option<String> {
    let wide = wide_path(path);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: u32::try_from(std::mem::size_of::<WINTRUST_FILE_INFO>()).ok()?,
        pcwszFilePath: wide.as_ptr(),
        hFile: std::ptr::null_mut(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: u32::try_from(std::mem::size_of::<WINTRUST_DATA>()).ok()?,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &raw mut file,
        },
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..WINTRUST_DATA::default()
    };
    verify(&mut data)
}

/// The signer of the Windows catalog that lists a file's hash (programs of Windows itself).
///
/// @param path the file.
/// @return the signer's name, or None.
fn catalog_signer(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut admin: isize = 0;
    let algorithm: Vec<u16> = "SHA256".encode_utf16().chain(Some(0)).collect();
    // SAFETY: `admin` receives a context released below; the other arguments are optional.
    let acquired = unsafe {
        CryptCATAdminAcquireContext2(
            &raw mut admin,
            std::ptr::null(),
            algorithm.as_ptr(),
            std::ptr::null(),
            0,
        )
    };
    if acquired == 0 {
        return None;
    }
    let name = catalog_signer_with(admin, &file, path);
    // SAFETY: `admin` was acquired above and is released once.
    unsafe { CryptCATAdminReleaseContext(admin, 0) };
    name
}

/// [`catalog_signer`] with an acquired catalog context.
///
/// @param admin the catalog context.
/// @param file the open file.
/// @param path its path.
/// @return the signer's name, or None.
fn catalog_signer_with(admin: isize, file: &std::fs::File, path: &Path) -> Option<String> {
    let handle: HANDLE = file.as_raw_handle();
    let mut size: u32 = 0;
    // SAFETY: a size query: no buffer.
    unsafe {
        CryptCATAdminCalcHashFromFileHandle2(admin, handle, &raw mut size, std::ptr::null_mut(), 0)
    };
    if size == 0 || size > 256 {
        return None;
    }
    let mut hash = vec![0_u8; usize::try_from(size).ok()?];
    // SAFETY: `hash` has room for `size` bytes.
    let hashed = unsafe {
        CryptCATAdminCalcHashFromFileHandle2(admin, handle, &raw mut size, hash.as_mut_ptr(), 0)
    };
    if hashed == 0 {
        return None;
    }
    // SAFETY: `hash` holds `size` bytes; no previous catalog.
    let catalog = unsafe {
        CryptCATAdminEnumCatalogFromHash(admin, hash.as_ptr(), size, 0, std::ptr::null_mut())
    };
    if catalog == 0 {
        return None;
    }
    let name = catalog_member_signer(admin, catalog, &hash, handle, path);
    // SAFETY: `catalog` came from the enumeration above and is released once.
    unsafe { CryptCATAdminReleaseCatalogContext(admin, catalog, 0) };
    name
}

/// Verifies a file as a member of a catalog and reads the catalog's signer.
///
/// @param admin the catalog context.
/// @param catalog the catalog that lists the file's hash.
/// @param hash the file's hash.
/// @param handle the open file.
/// @param path its path.
/// @return the signer's name, or None.
fn catalog_member_signer(
    admin: isize,
    catalog: isize,
    hash: &[u8],
    handle: HANDLE,
    path: &Path,
) -> Option<String> {
    let mut info = CATALOG_INFO {
        cbStruct: u32::try_from(std::mem::size_of::<CATALOG_INFO>()).ok()?,
        ..CATALOG_INFO::default()
    };
    // SAFETY: `info` has its size set and lives for the call.
    if unsafe { CryptCATCatalogInfoFromContext(catalog, &raw mut info, 0) } == 0 {
        return None;
    }
    let tag: Vec<u16> = hash
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<String>()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let member = wide_path(path);
    let mut hash_copy = hash.to_vec();
    let mut catalog_info = WINTRUST_CATALOG_INFO {
        cbStruct: u32::try_from(std::mem::size_of::<WINTRUST_CATALOG_INFO>()).ok()?,
        dwCatalogVersion: 0,
        pcwszCatalogFilePath: info.wszCatalogFile.as_ptr(),
        pcwszMemberTag: tag.as_ptr(),
        pcwszMemberFilePath: member.as_ptr(),
        hMemberFile: handle,
        pbCalculatedFileHash: hash_copy.as_mut_ptr(),
        cbCalculatedFileHash: u32::try_from(hash_copy.len()).ok()?,
        pcCatalogContext: std::ptr::null_mut(),
        hCatAdmin: admin,
    };
    let mut data = WINTRUST_DATA {
        cbStruct: u32::try_from(std::mem::size_of::<WINTRUST_DATA>()).ok()?,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_CATALOG,
        Anonymous: WINTRUST_DATA_0 {
            pCatalog: &raw mut catalog_info,
        },
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..WINTRUST_DATA::default()
    };
    verify(&mut data)
}

/// The signers found so far, per path (ignoring case), while PenSSH runs.
#[derive(Clone, Default)]
pub struct SignerCache {
    known: Arc<Mutex<HashMap<String, Signer>>>,
}

impl SignerCache {
    /// The signer of a path when it was checked already.
    ///
    /// @param path the program's full path.
    /// @return the signer, or None when not checked yet.
    pub fn cached(&self, path: &str) -> Option<Signer> {
        let key = path.to_lowercase();
        match self.known.lock() {
            Ok(known) => known.get(&key).cloned(),
            Err(poisoned) => poisoned.into_inner().get(&key).cloned(),
        }
    }

    /// The signer of a path, checked once. Blocks while the file is checked: call it off the UI
    /// thread and off the engine's async tasks.
    ///
    /// @param path the program's full path.
    /// @param check how to check a path not seen before ([`signer_of`]; tests pass their own).
    /// @return the signer.
    pub fn signer(&self, path: &str, check: &dyn Fn(&Path) -> Signer) -> Signer {
        let key = path.to_lowercase();
        let known = match self.known.lock() {
            Ok(known) => known.get(&key).cloned(),
            Err(poisoned) => poisoned.into_inner().get(&key).cloned(),
        };
        if let Some(signer) = known {
            return signer;
        }
        let signer = check(Path::new(path));
        match self.known.lock() {
            Ok(mut known) => known.insert(key, signer.clone()),
            Err(poisoned) => poisoned.into_inner().insert(key, signer.clone()),
        };
        signer
    }
}

#[cfg(test)]
mod tests {
    use super::{Signer, SignerCache, signer_of};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_windows_program_is_signed_by_microsoft_and_a_test_exe_is_not() {
        let system = crate::terminal::system_directory().unwrap();
        // notepad.exe carries its own signature on some Windows versions and is in a catalog on
        // others: either way Microsoft signed it.
        let notepad = signer_of(&system.join("notepad.exe"));
        match &notepad {
            Signer::Signed(name) => assert!(name.contains("Microsoft"), "{name}"),
            Signer::NotSigned => panic!("notepad.exe should be signed"),
        }
        assert!(notepad.text().starts_with("Signed by Microsoft"));
        // The test program itself is built here and signed by nobody.
        let own = std::env::current_exe().unwrap();
        assert_eq!(signer_of(&own), Signer::NotSigned);
        assert_eq!(Signer::NotSigned.text(), "Not signed");
        assert_eq!(
            signer_of(Path::new(r"C:\no\such\file.exe")),
            Signer::NotSigned
        );
    }

    #[test]
    fn each_path_is_checked_once_ignoring_case() {
        let cache = SignerCache::default();
        let checks = AtomicUsize::new(0);
        let check = |_: &Path| {
            checks.fetch_add(1, Ordering::SeqCst);
            Signer::Signed("Anthropic, PBC".to_owned())
        };
        assert_eq!(
            cache.signer(r"C:\A\claude.exe", &check),
            Signer::Signed("Anthropic, PBC".to_owned())
        );
        cache.signer(r"c:\a\CLAUDE.exe", &check);
        assert_eq!(checks.load(Ordering::SeqCst), 1);
    }
}
