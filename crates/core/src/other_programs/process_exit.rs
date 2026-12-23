//! Waiting for a process to end without polling: the process is opened once and its handle is
//! waited on by one blocking thread, together with an event that ends the wait early. `penssh
//! ssh` keeps its request open for the whole ssh session (up to days), so the gate waits this way
//! instead of asking Windows every few milliseconds whether the ssh still runs.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent, WaitForMultipleObjects,
};

/// A wait for one process to end that another thread can stop.
pub trait ExitWait: Send + Sync {
    /// Blocks until the process ends or [`ExitWait::stop`] is called. Run it on a blocking
    /// thread.
    ///
    /// @return true when the process ended; false when the wait was stopped or failed.
    fn wait(&self) -> bool;

    /// Ends a wait running on another thread; a later wait returns at once.
    fn stop(&self);
}

/// The wait on a Windows process: its handle (opened with `SYNCHRONIZE` only) and the event that
/// stops the wait. Both handles are closed when it is dropped.
pub struct ProcessExit {
    process: OwnedHandle,
    stop_event: OwnedHandle,
}

impl ProcessExit {
    /// Opens a running process for waiting.
    ///
    /// @param pid the process id.
    /// @return the wait, or None when the process does not run or Windows refuses.
    pub fn open(pid: u32) -> Option<ProcessExit> {
        ProcessExit::try_open(pid).ok()
    }

    /// [`ProcessExit::open`] with the error of Windows: 87 when no such process runs.
    pub fn try_open(pid: u32) -> io::Result<ProcessExit> {
        // SAFETY: a plain call; the returned handle is owned below.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a valid process handle that nothing else owns.
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        // A manual-reset event, not set, without a name.
        // SAFETY: no security attributes and no name: plain pointers that may be null.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `event` is a valid event handle that nothing else owns.
        let stop_event = unsafe { OwnedHandle::from_raw_handle(event) };
        Ok(ProcessExit {
            process,
            stop_event,
        })
    }
}

impl ExitWait for ProcessExit {
    fn wait(&self) -> bool {
        let handles: [HANDLE; 2] = [
            self.process.as_raw_handle(),
            self.stop_event.as_raw_handle(),
        ];
        // SAFETY: both handles stay open for the call (they live as long as `self`).
        let woken = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        woken == WAIT_OBJECT_0
    }

    fn stop(&self) {
        // SAFETY: the event handle is open for as long as `self` lives.
        unsafe { SetEvent(self.stop_event.as_raw_handle()) };
    }
}

#[cfg(test)]
mod tests {
    use super::{ExitWait, ProcessExit};
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// Starts `ping.exe` for about `seconds` seconds.
    ///
    /// @param seconds how many pings, one a second.
    /// @return the child.
    fn pinger(seconds: u32) -> Child {
        Command::new("ping.exe")
            .args(["-n", &seconds.to_string(), "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn a_wait_ends_when_the_process_ends() {
        let mut child = pinger(2);
        let exit = ProcessExit::open(child.id()).unwrap();
        let started = Instant::now();
        assert!(exit.wait(), "the process ended");
        assert!(started.elapsed() < Duration::from_secs(10));
        child.wait().unwrap();
    }

    #[test]
    fn stop_ends_a_wait_on_a_running_process() {
        let mut child = pinger(30);
        let exit = Arc::new(ProcessExit::open(child.id()).unwrap());
        let waiting = exit.clone();
        let waiter = std::thread::spawn(move || waiting.wait());
        std::thread::sleep(Duration::from_millis(50));
        let stopped = Instant::now();
        exit.stop();
        assert!(!waiter.join().unwrap(), "stopped, not ended");
        assert!(stopped.elapsed() < Duration::from_secs(5));
        // A later wait returns at once.
        assert!(!exit.wait());
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
