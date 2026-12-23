//! The named mutexes of an update (docs/spec.md, Milestone 19, "Restart and watch"): one around all
//! file work, because the old and the new PenSSH are two processes and both may put files back or
//! clean up, and the one under which the `penssh` command starts PenSSH.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::agent::security::PipeSecurity;
use crate::secrets::wide;

/// How long to wait for the other process. Its work takes about a second, and some more when an
/// antivirus has files open.
pub(super) const LOCK_WAIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });

/// The mutex, held by this thread until it is dropped.
pub(super) struct NamedLock {
    mutex: OwnedHandle,
    /// Windows lets only the thread that took a mutex release it.
    _stays_on_its_thread: std::marker::PhantomData<*const ()>,
}

impl NamedLock {
    /// Waits for the mutex. One that a process left behind when it ended in the middle of its
    /// work is taken over: the files and the note say what is left to do, as after a power loss.
    ///
    /// @param name the mutex name.
    /// @param wait how long to wait.
    /// @return the lock, or None when the time is up or Windows refuses the mutex.
    pub(super) fn take(name: &str, wait: Duration) -> Option<NamedLock> {
        let name = wide(name);
        // Without it, the mutex of an elevated PenSSH would refuse the same user's normal one.
        let security = PipeSecurity::current_user_only().ok()?;
        // SAFETY: name ends with a zero; it and the attributes live for the whole call.
        let raw = unsafe { CreateMutexW(security.as_attributes_ptr().cast(), 0, name.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: raw is a valid handle that nothing else owns.
        let mutex = unsafe { OwnedHandle::from_raw_handle(raw) };
        let milliseconds = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: the handle is open for the whole call.
        let waited = unsafe { WaitForSingleObject(mutex.as_raw_handle(), milliseconds) };
        matches!(waited, WAIT_OBJECT_0 | WAIT_ABANDONED).then(|| NamedLock {
            mutex,
            _stays_on_its_thread: std::marker::PhantomData,
        })
    }
}

impl Drop for NamedLock {
    fn drop(&mut self) {
        // SAFETY: the handle is open, and this thread holds the mutex.
        unsafe { ReleaseMutex(self.mutex.as_raw_handle()) };
    }
}

#[cfg(test)]
mod tests {
    use super::NamedLock;
    use std::time::Duration;

    const SHORT: Duration = Duration::from_millis(50);

    fn name() -> String {
        format!(r"Local\penssh-lock-test-{}", crate::profiles::new_id(&[]))
    }

    fn is_free_for_another_thread(name: &str) -> bool {
        let name = name.to_owned();
        std::thread::spawn(move || NamedLock::take(&name, SHORT).is_some())
            .join()
            .unwrap()
    }

    #[test]
    fn only_one_at_a_time_holds_the_lock_and_the_wait_ends() {
        let name = name();
        let held = NamedLock::take(&name, SHORT).unwrap();
        assert!(!is_free_for_another_thread(&name));
        drop(held);
        assert!(is_free_for_another_thread(&name));
    }

    #[test]
    fn an_elevated_penssh_shares_the_lock_because_it_belongs_to_the_user() {
        use crate::agent::security::{UserSid, object_owner_sddl};
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
        use windows_sys::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
        };

        let lock = NamedLock::take(&name(), SHORT).unwrap();
        let user = UserSid::current().unwrap();
        assert_eq!(
            object_owner_sddl(&lock.mutex).unwrap(),
            user.to_sddl().unwrap()
        );

        let mut rights: *mut ACL = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: the handle is open; rights points into descriptor, which is freed below.
        let status = unsafe {
            GetSecurityInfo(
                lock.mutex.as_raw_handle(),
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut rights,
                std::ptr::null_mut(),
                &raw mut descriptor,
            )
        };
        assert_eq!(status, 0);
        assert!(!rights.is_null());
        // SAFETY: rights is a valid ACL while descriptor lives.
        let count = unsafe { (*rights).AceCount };
        assert_eq!(count, 1);
        let mut entry = std::ptr::null_mut();
        // SAFETY: rights is a valid ACL; entry receives a pointer into it.
        assert_ne!(unsafe { GetAce(rights, 0, &raw mut entry) }, 0);
        let allowed = entry.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: the entry is an ACCESS_ALLOWED_ACE; only the address of its SID is taken.
        let sid = unsafe { &raw mut (*allowed).SidStart };
        // SAFETY: both SIDs are valid for the call.
        assert_ne!(unsafe { EqualSid(sid.cast(), user.as_psid()) }, 0);
        // SAFETY: descriptor came from GetSecurityInfo and is freed once.
        unsafe { LocalFree(descriptor) };
    }

    #[test]
    fn a_lock_left_behind_by_a_dead_owner_is_taken_over() {
        let name = name();
        let other = name.clone();
        // Windows sees a thread that ends without releasing the mutex like a process that died.
        std::thread::spawn(move || std::mem::forget(NamedLock::take(&other, SHORT).unwrap()))
            .join()
            .unwrap();
        assert!(NamedLock::take(&name, SHORT).is_some());
    }
}
