//! The named mutex around all file work of an update: the old and the new PenSSH are two
//! processes, and both may put files back or clean up (docs/spec.md, Milestone 19, "Restart and
//! watch").

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::secrets::wide;

/// How long to wait for the other process. Its work takes about a second, and some more when an
/// antivirus has files open.
pub(super) const LOCK_WAIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });

/// The mutex, held by this thread until it is dropped.
pub(super) struct FilesLock {
    mutex: OwnedHandle,
    /// Windows lets only the thread that took a mutex release it.
    _stays_on_its_thread: std::marker::PhantomData<*const ()>,
}

impl FilesLock {
    /// Waits for the mutex. One that a process left behind when it ended in the middle of its
    /// work is taken over: the files and the note say what is left to do, as after a power loss.
    ///
    /// @param name the mutex name.
    /// @param wait how long to wait.
    /// @return the lock, or None when the time is up or Windows refuses the mutex.
    pub(super) fn take(name: &str, wait: Duration) -> Option<FilesLock> {
        let name = wide(name);
        // SAFETY: name ends with a zero and lives for the whole call; no security attributes
        // means the default, this user.
        let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: raw is a valid handle that nothing else owns.
        let mutex = unsafe { OwnedHandle::from_raw_handle(raw) };
        let milliseconds = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: the handle is open for the whole call.
        let waited = unsafe { WaitForSingleObject(mutex.as_raw_handle(), milliseconds) };
        matches!(waited, WAIT_OBJECT_0 | WAIT_ABANDONED).then(|| FilesLock {
            mutex,
            _stays_on_its_thread: std::marker::PhantomData,
        })
    }
}

impl Drop for FilesLock {
    fn drop(&mut self) {
        // SAFETY: the handle is open, and this thread holds the mutex.
        unsafe { ReleaseMutex(self.mutex.as_raw_handle()) };
    }
}

#[cfg(test)]
mod tests {
    use super::FilesLock;
    use std::time::Duration;

    const SHORT: Duration = Duration::from_millis(50);

    fn name() -> String {
        format!(r"Local\penssh-lock-test-{}", crate::profiles::new_id(&[]))
    }

    fn is_free_for_another_thread(name: &str) -> bool {
        let name = name.to_owned();
        std::thread::spawn(move || FilesLock::take(&name, SHORT).is_some())
            .join()
            .unwrap()
    }

    #[test]
    fn only_one_at_a_time_holds_the_lock_and_the_wait_ends() {
        let name = name();
        let held = FilesLock::take(&name, SHORT).unwrap();
        assert!(!is_free_for_another_thread(&name));
        drop(held);
        assert!(is_free_for_another_thread(&name));
    }

    #[test]
    fn a_lock_left_behind_by_a_dead_owner_is_taken_over() {
        let name = name();
        let other = name.clone();
        // Windows sees a thread that ends without releasing the mutex like a process that died.
        std::thread::spawn(move || std::mem::forget(FilesLock::take(&other, SHORT).unwrap()))
            .join()
            .unwrap();
        assert!(FilesLock::take(&name, SHORT).is_some());
    }
}
