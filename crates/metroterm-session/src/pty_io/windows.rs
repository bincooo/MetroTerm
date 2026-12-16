//! Best-effort cancellation of blocking ConPTY pipe calls on disconnect.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::Threading::{GetCurrentThreadId, OpenThread, THREAD_TERMINATE};

pub(crate) struct IoCancellation {
    finished: Arc<AtomicBool>,
}

impl IoCancellation {
    /// Must be called from the thread which makes the synchronous I/O calls.
    pub(crate) fn start(stop: Arc<AtomicBool>) -> io::Result<Self> {
        // SAFETY: current thread ID is valid while this thread is running;
        // the returned owned handle prevents confusion if an ID is reused.
        let raw = unsafe { OpenThread(THREAD_TERMINATE, 0, GetCurrentThreadId()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenThread returned a newly owned non-null handle.
        let thread_handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let finished = Arc::new(AtomicBool::new(false));
        let watcher_done = finished.clone();
        thread::Builder::new()
            .name("metroterm-pty-cancel".into())
            .spawn(move || {
                while !watcher_done.load(Ordering::Acquire) {
                    if stop.load(Ordering::Acquire) {
                        // SAFETY: the owned handle references the original thread.
                        // Repeating also covers a stop racing the next ReadFile/WriteFile.
                        // Cancellation is best effort; completion must still be observed.
                        unsafe { CancelSynchronousIo(thread_handle.as_raw_handle()) };
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            })?;
        Ok(Self { finished })
    }
}

impl Drop for IoCancellation {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Read;
    use std::os::windows::io::FromRawHandle;
    use std::ptr;
    use std::sync::mpsc;
    use windows_sys::Win32::System::Pipes::CreatePipe;

    #[test]
    #[ignore = "requires Windows; exercises a real blocked synchronous pipe read"]
    fn cancelling_blocked_pipe_read_completes_worker() {
        let mut read = ptr::null_mut();
        let mut write = ptr::null_mut();
        // SAFETY: valid output pointers and default non-inherited pipe attributes.
        assert_ne!(
            unsafe { CreatePipe(&mut read, &mut write, ptr::null(), 0) },
            0
        );
        // SAFETY: each successful CreatePipe handle is transferred exactly once.
        let mut reader = unsafe { File::from_raw_handle(read) };
        let _writer = unsafe { File::from_raw_handle(write) };
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let _cancel = IoCancellation::start(worker_stop).unwrap();
            ready_tx.send(()).unwrap();
            let result = reader.read(&mut [0]);
            done_tx.send(result).unwrap();
        });
        ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        thread::sleep(Duration::from_millis(100));
        stop.store(true, Ordering::Release);
        assert!(
            done_rx
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .is_err()
        );
        worker.join().unwrap();
    }
}
