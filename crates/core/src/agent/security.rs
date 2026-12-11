//! Windows security for the agent: the current user's SID, the agent pipe's security descriptor
//! (the current user only), and the check for key files other accounts can read.

use std::io;
use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetTokenInformation, IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid,
    WinLocalSystemSid,
};
use windows_sys::Win32::Storage::FileSystem::FILE_READ_DATA;
use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::secrets::wide;

/// The SID of the Windows account PenSSH runs as.
pub struct UserSid {
    /// The TOKEN_USER structure with the SID after it, aligned for the structure.
    buffer: Vec<u64>,
}

impl UserSid {
    /// Reads the SID of the current process's user.
    ///
    /// @return the SID, or the Win32 error.
    pub fn current() -> io::Result<UserSid> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: GetCurrentProcess returns a pseudo handle and has no preconditions.
        let process = unsafe { GetCurrentProcess() };
        // SAFETY: `token` receives a handle that is closed below.
        let opened = unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) };
        if opened == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = read_token_user(token);
        // SAFETY: `token` was opened above and is closed once.
        unsafe { CloseHandle(token) };
        result
    }

    /// The SID for Win32 calls; valid while `self` lives.
    ///
    /// @return the SID pointer.
    pub fn as_psid(&self) -> PSID {
        let user = self.buffer.as_ptr().cast::<TOKEN_USER>();
        // SAFETY: the buffer was filled by GetTokenInformation(TokenUser) and starts with a
        // TOKEN_USER; reading one field does not outlive the buffer.
        unsafe { (*user).User.Sid }
    }

    /// The SID as text: `S-1-5-21-…`.
    ///
    /// @return the text, or the Win32 error.
    pub fn to_sddl(&self) -> io::Result<String> {
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: the SID is valid while `self` lives; `text` receives a LocalAlloc buffer freed
        // below.
        let converted = unsafe { ConvertSidToStringSidW(self.as_psid(), &raw mut text) };
        if converted == 0 || text.is_null() {
            return Err(io::Error::last_os_error());
        }
        let result = wide_to_string(text);
        // SAFETY: `text` came from ConvertSidToStringSidW and is freed once.
        unsafe { LocalFree(text.cast()) };
        Ok(result)
    }
}

/// Reads the TOKEN_USER of a token into an aligned buffer.
///
/// @param token an open token handle with TOKEN_QUERY.
/// @return the SID, or the Win32 error.
fn read_token_user(token: HANDLE) -> io::Result<UserSid> {
    let mut needed: u32 = 0;
    // SAFETY: asking for the size only: no buffer is written.
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &raw mut needed) };
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    let words = usize::try_from(needed).unwrap_or(0).div_ceil(8);
    let mut buffer = vec![0_u64; words];
    // SAFETY: `buffer` holds at least `needed` bytes.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &raw mut needed,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(UserSid { buffer })
}

/// Reads a NUL-terminated UTF-16 string.
///
/// @param text the string; must be valid and NUL-terminated.
/// @return the text.
fn wide_to_string(text: *const u16) -> String {
    let mut length = 0;
    loop {
        // SAFETY: the string is NUL-terminated, so every index up to the NUL is in bounds.
        let unit = unsafe { *text.wrapping_add(length) };
        if unit == 0 {
            break;
        }
        length += 1;
    }
    // SAFETY: the first `length` units were read above.
    let units = unsafe { std::slice::from_raw_parts(text, length) };
    String::from_utf16_lossy(units)
}

/// The security attributes of the agent pipe: full access for the current user, nobody else.
pub struct PipeSecurity {
    descriptor: PSECURITY_DESCRIPTOR,
    attributes: SECURITY_ATTRIBUTES,
}

// SAFETY: the descriptor is built once, never changed, and only read by CreateNamedPipeW; it is
// freed in Drop after every use.
unsafe impl Send for PipeSecurity {}
// SAFETY: see Send: shared use only reads the descriptor.
unsafe impl Sync for PipeSecurity {}

impl PipeSecurity {
    /// Builds the descriptor `O:<current user SID>D:P(A;;GA;;;<current user SID>)`: owned by the
    /// current user (also when PenSSH runs elevated, whose default owner is Administrators, so
    /// clients can check the owner), with a protected DACL that allows
    /// only the current user.
    ///
    /// @return the security attributes, or the Win32 error.
    pub fn current_user_only() -> io::Result<PipeSecurity> {
        let sid = UserSid::current()?.to_sddl()?;
        let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated; `descriptor` receives a LocalAlloc buffer freed in
        // Drop.
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &raw mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if converted == 0 || descriptor.is_null() {
            return Err(io::Error::last_os_error());
        }
        let length = u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0);
        Ok(PipeSecurity {
            descriptor,
            attributes: SECURITY_ATTRIBUTES {
                nLength: length,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            },
        })
    }

    /// The attributes for `CreateNamedPipeW`; valid while `self` lives.
    ///
    /// @return a pointer to the SECURITY_ATTRIBUTES.
    pub fn as_attributes_ptr(&self) -> *mut std::ffi::c_void {
        (&raw const self.attributes).cast_mut().cast()
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        let memory: HLOCAL = self.descriptor;
        // SAFETY: the descriptor came from ConvertStringSecurityDescriptorToSecurityDescriptorW
        // and is freed once.
        unsafe { LocalFree(memory) };
    }
}

/// Gives a file (or folder) a protected DACL that allows only the current user, SYSTEM and
/// Administrators, as OpenSSH for Windows wants for its config files: it refuses a config that
/// others can write. Inherited entries are dropped.
///
/// @param path the file.
/// @return the Win32 error, if any.
pub fn restrict_to_user_system_admins(path: &Path) -> io::Result<()> {
    let sid = UserSid::current()?.to_sddl()?;
    set_dacl(
        path,
        &format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)(A;;FA;;;BA)"),
        true,
    )
}

/// Gives a folder a protected DACL that allows only the current user, SYSTEM and Administrators,
/// inherited by the files and folders made in it later (a new `~/.ssh` folder, docs/spec.md,
/// Milestone 11, "Add to ~/.ssh/config").
///
/// @param folder the folder.
/// @return the Win32 error, if any.
pub fn restrict_folder_to_user_system_admins(folder: &Path) -> io::Result<()> {
    let sid = UserSid::current()?.to_sddl()?;
    set_dacl(
        folder,
        &format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
        true,
    )
}

/// Replaces a file's DACL with the DACL of an SDDL text.
///
/// @param path the file or folder.
/// @param sddl the security descriptor as text; only its DACL is used.
/// @param protected true to stop inheriting entries from the folder above.
/// @return the Win32 error, if any.
fn set_dacl(path: &Path, sddl: &str, protected: bool) -> io::Result<()> {
    use windows_sys::Win32::Security::Authorization::SetNamedSecurityInfoW;
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, PROTECTED_DACL_SECURITY_INFORMATION,
        UNPROTECTED_DACL_SECURITY_INFORMATION,
    };

    let sddl = wide(sddl);
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `sddl` is NUL-terminated; `descriptor` receives a LocalAlloc buffer freed below.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &raw mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if converted == 0 || descriptor.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `descriptor` is valid; `dacl` points into it and is used before it is freed.
    let found = unsafe {
        GetSecurityDescriptorDacl(
            descriptor,
            &raw mut present,
            &raw mut dacl,
            &raw mut defaulted,
        )
    };
    let result = if found == 0 || present == 0 || dacl.is_null() {
        Err(io::Error::other("the security descriptor has no DACL"))
    } else {
        let name = wide_path(path);
        let inheritance = if protected {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        // SAFETY: `name` is NUL-terminated and `dacl` is valid while `descriptor` lives.
        let status = unsafe {
            SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | inheritance,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl,
                std::ptr::null(),
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(
                i32::try_from(status).unwrap_or(i32::MAX),
            ))
        }
    };
    // SAFETY: `descriptor` came from ConvertStringSecurityDescriptorToSecurityDescriptorW and is
    // freed once.
    unsafe { LocalFree(descriptor) };
    result
}

/// Lets everyone read and write a folder and what is made in it (tests of the ACL code).
///
/// @param folder the folder.
/// @return the Win32 error, if any.
#[cfg(test)]
pub(crate) fn open_folder_to_everyone(folder: &Path) -> io::Result<()> {
    let sid = UserSid::current()?.to_sddl()?;
    set_dacl(
        folder,
        &format!("D:(A;OICI;FA;;;WD)(A;OICI;FA;;;{sid})"),
        false,
    )
}

/// Lets everyone read and write one file (tests of the ACL code).
///
/// @param file the file.
/// @return the Win32 error, if any.
#[cfg(test)]
pub(crate) fn open_file_to_everyone(file: &Path) -> io::Result<()> {
    let sid = UserSid::current()?.to_sddl()?;
    set_dacl(file, &format!("D:P(A;;FA;;;WD)(A;;FA;;;{sid})"), true)
}

/// The owner of a kernel object, such as the server end of a named pipe seen from a client.
///
/// @param object the open object (a pipe client can read its server's owner); its handle stays
///   valid while it is borrowed.
/// @return the owner's SID as text (`S-1-5-21-…`), or the Win32 error.
pub fn object_owner_sddl(object: &impl std::os::windows::io::AsRawHandle) -> io::Result<String> {
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};

    let handle: HANDLE = object.as_raw_handle();
    let mut owner: PSID = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `handle` is open; `owner` points into `descriptor`, a LocalAlloc buffer freed
    // below.
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(
            i32::try_from(status).unwrap_or(i32::MAX),
        ));
    }
    let result = if owner.is_null() {
        Err(io::Error::other("the object has no owner"))
    } else {
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `owner` is valid while `descriptor` lives; `text` receives a LocalAlloc buffer
        // freed below.
        let converted = unsafe { ConvertSidToStringSidW(owner, &raw mut text) };
        if converted == 0 || text.is_null() {
            Err(io::Error::last_os_error())
        } else {
            let sddl = wide_to_string(text);
            // SAFETY: `text` came from ConvertSidToStringSidW and is freed once.
            unsafe { LocalFree(text.cast()) };
            Ok(sddl)
        }
    };
    // SAFETY: `descriptor` came from GetSecurityInfo and is freed once.
    unsafe { LocalFree(descriptor) };
    result
}

/// A path as a NUL-terminated UTF-16 string for Win32, from the path's own characters (not its
/// lossy display text).
///
/// @param path the path.
/// @return the wide string.
fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// Checks whether a file's DACL lets anyone other than its owner, the current user, SYSTEM and
/// Administrators read it.
///
/// @param path the file.
/// @return true when someone else can read it, or the Win32 error.
pub fn file_readable_by_others(path: &Path) -> io::Result<bool> {
    let user = UserSid::current()?;
    let name = wide_path(path);
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `name` is NUL-terminated; `owner` and `dacl` point into `descriptor`, a LocalAlloc
    // buffer freed below.
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &raw mut owner,
            std::ptr::null_mut(),
            &raw mut dacl,
            std::ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(
            i32::try_from(status).unwrap_or(i32::MAX),
        ));
    }
    let result = dacl_lets_others_read(dacl, owner, user.as_psid());
    // SAFETY: `descriptor` came from GetNamedSecurityInfoW and is freed once.
    unsafe { LocalFree(descriptor) };
    Ok(result)
}

/// Walks a DACL for allow entries with read access for someone else.
///
/// @param dacl the DACL; null means everyone has full access.
/// @param owner the file's owner.
/// @param user the current user.
/// @return true when someone else can read.
fn dacl_lets_others_read(dacl: *mut ACL, owner: PSID, user: PSID) -> bool {
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_ALL: u32 = 0x1000_0000;
    if dacl.is_null() {
        return true;
    }
    // SAFETY: a non-null DACL from GetNamedSecurityInfoW is a valid ACL.
    let count = unsafe { (*dacl).AceCount };
    for index in 0..u32::from(count) {
        let mut ace: *mut std::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `index` is below the ACL's entry count.
        let found = unsafe { GetAce(dacl, index, &raw mut ace) };
        if found == 0 || ace.is_null() {
            continue;
        }
        // SAFETY: every ACE starts with an ACE_HEADER.
        let header = unsafe { *ace.cast::<ACE_HEADER>() };
        if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE {
            continue;
        }
        let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: the header says this is an ACCESS_ALLOWED_ACE.
        let mask = unsafe { (*allowed).Mask };
        if mask & (FILE_READ_DATA | GENERIC_READ | GENERIC_ALL) == 0 {
            continue;
        }
        // SAFETY: the SID starts at SidStart inside the ACE.
        let sid: PSID = unsafe { (&raw mut (*allowed).SidStart).cast() };
        if is_trusted(sid, owner, user) {
            continue;
        }
        return true;
    }
    false
}

/// Whether a SID is one that may read a key file: the owner, the current user, SYSTEM or
/// Administrators.
///
/// @param sid the SID of an ACE.
/// @param owner the file's owner.
/// @param user the current user.
/// @return true for a trusted SID.
fn is_trusted(sid: PSID, owner: PSID, user: PSID) -> bool {
    // SAFETY: both SIDs are valid for the duration of the call.
    let is_owner = !owner.is_null() && unsafe { EqualSid(sid, owner) } != 0;
    // SAFETY: both SIDs are valid for the duration of the call.
    let is_user = unsafe { EqualSid(sid, user) } != 0;
    // SAFETY: the SID is valid for the duration of the call.
    let is_system = unsafe { IsWellKnownSid(sid, WinLocalSystemSid) } != 0;
    // SAFETY: the SID is valid for the duration of the call.
    let is_admins = unsafe { IsWellKnownSid(sid, WinBuiltinAdministratorsSid) } != 0;
    is_owner || is_user || is_system || is_admins
}

#[cfg(test)]
mod tests {
    use super::{PipeSecurity, UserSid, file_readable_by_others};

    #[test]
    fn reads_the_current_user_sid() {
        let sid = UserSid::current().unwrap().to_sddl().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
        assert!(PipeSecurity::current_user_only().is_ok());
    }

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(file_readable_by_others(std::path::Path::new(r"Z:\no\such\file")).is_err());
    }
}
