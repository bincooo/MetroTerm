//! Bounded PTY input queue, nonblocking Unix I/O and Windows cancellation.
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::WorkerByteEvent;
use async_channel::Sender;

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(super) use windows::IoCancellation;

const QUEUE_LENGTH: usize = 64;
const MAX_BYTES: usize = 64 * 1024;

pub(super) struct PtyWriter {
    tx: Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
}

impl PtyWriter {
    pub(super) fn start(
        mut writer: Box<dyn Write + Send>,
        stop: Arc<AtomicBool>,
        generation: u64,
        events: Sender<WorkerByteEvent>,
    ) -> Self {
        let (tx, rx) = async_channel::bounded::<Vec<u8>>(QUEUE_LENGTH);
        let cancelled = stop.clone();
        thread::spawn(move || {
            #[cfg(windows)]
            let _io_cancellation = match IoCancellation::start(cancelled.clone()) {
                Ok(guard) => guard,
                Err(error) => {
                    emit(
                        &events,
                        &cancelled,
                        WorkerByteEvent::PtyError(generation, error.to_string()),
                    );
                    return;
                }
            };
            while !cancelled.load(Ordering::Acquire) {
                let bytes = match rx.try_recv() {
                    Ok(bytes) => bytes,
                    Err(async_channel::TryRecvError::Empty) => {
                        thread::sleep(Duration::from_millis(4));
                        continue;
                    }
                    Err(async_channel::TryRecvError::Closed) => break,
                };
                let mut offset = 0;
                while offset < bytes.len() && !cancelled.load(Ordering::Acquire) {
                    match writer.write(&bytes[offset..]) {
                        Ok(0) => {
                            emit(
                                &events,
                                &cancelled,
                                WorkerByteEvent::PtyError(
                                    generation,
                                    "PTY stopped accepting input".into(),
                                ),
                            );
                            return;
                        }
                        Ok(n) => offset += n,
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                        Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(4))
                        }
                        Err(err) => {
                            emit(
                                &events,
                                &cancelled,
                                WorkerByteEvent::PtyError(generation, err.to_string()),
                            );
                            return;
                        }
                    }
                }
            }
        });
        Self { tx, stop }
    }

    pub(super) fn send(&self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() > MAX_BYTES {
            return Err("PTY input exceeds 64 KiB; nothing was sent.");
        }
        self.tx.try_send(bytes.to_vec()).map_err(|err| match err {
            async_channel::TrySendError::Full(_) => "PTY input queue is full; nothing was sent.",
            async_channel::TrySendError::Closed(_) => "PTY input is closed; nothing was sent.",
        })
    }
}

impl Drop for PtyWriter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.tx.close();
    }
}

/// Apply backpressure without preventing disconnect from cancelling the reader.
pub(super) fn emit(
    tx: &Sender<WorkerByteEvent>,
    stop: &AtomicBool,
    mut event: WorkerByteEvent,
) -> bool {
    loop {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        match tx.try_send(event) {
            Ok(()) => return true,
            Err(async_channel::TrySendError::Full(value)) => {
                event = value;
                thread::sleep(Duration::from_millis(4));
            }
            Err(async_channel::TrySendError::Closed(_)) => return false,
        }
    }
}

#[cfg(unix)]
pub(super) fn make_nonblocking(master: &dyn portable_pty::MasterPty) -> io::Result<()> {
    let fd = master
        .as_raw_fd()
        .ok_or_else(|| io::Error::other("PTY master has no file descriptor"))?;
    // SAFETY: the borrowed descriptor remains open through both calls, and fcntl
    // only reads/sets its status flags. Reader and writer handle WouldBlock.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn make_nonblocking(_master: &dyn portable_pty::MasterPty) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct BlockedWriter {
        entered: mpsc::Sender<()>,
        dropped: mpsc::Sender<()>,
    }
    impl Write for BlockedWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            let _ = self.entered.send(());
            Err(io::ErrorKind::WouldBlock.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Drop for BlockedWriter {
        fn drop(&mut self) {
            let _ = self.dropped.send(());
        }
    }

    #[test]
    fn blocked_writer_queue_is_bounded_and_drop_cancels_worker() {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (dropped_tx, dropped_rx) = mpsc::channel();
        let (events, _) = async_channel::bounded(1);
        let stop = Arc::new(AtomicBool::new(false));
        let writer = PtyWriter::start(
            Box::new(BlockedWriter {
                entered: entered_tx,
                dropped: dropped_tx,
            }),
            stop,
            1,
            events,
        );
        writer.send(b"first").unwrap();
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        for _ in 0..QUEUE_LENGTH {
            writer.send(b"x").unwrap();
        }
        assert!(writer.send(b"overflow").unwrap_err().contains("full"));
        assert!(
            writer
                .send(&vec![0; MAX_BYTES + 1])
                .unwrap_err()
                .contains("64 KiB")
        );
        drop(writer);
        dropped_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    }

    struct BrokenWriter;
    impl Write for BrokenWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn failed_writer_sends_generation_tagged_error() {
        let (events, rx) = async_channel::bounded(1);
        let writer = PtyWriter::start(
            Box::new(BrokenWriter),
            Arc::new(AtomicBool::new(false)),
            9,
            events,
        );
        writer.send(b"abc").unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if let Ok(WorkerByteEvent::PtyError(generation, error)) = rx.try_recv() {
                assert_eq!(generation, 9);
                assert!(error.contains("broken"));
                break;
            }
            assert!(std::time::Instant::now() < until);
            thread::sleep(Duration::from_millis(4));
        }
    }
}
