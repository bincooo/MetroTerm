//! Cross-platform serial configuration and worker.
use crate::{WorkerByteEvent, pty_io::emit};
use async_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialDataBits {
    Five,
    Six,
    Seven,
    #[default]
    Eight,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialParity {
    #[default]
    None,
    Odd,
    Even,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialStopBits {
    #[default]
    One,
    Two,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SerialFlowControl {
    #[default]
    None,
    Software,
    Hardware,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SerialSettings {
    pub baud_rate: u32,
    pub data_bits: SerialDataBits,
    pub parity: SerialParity,
    pub stop_bits: SerialStopBits,
    pub flow_control: SerialFlowControl,
}
impl Default for SerialSettings {
    fn default() -> Self {
        Self {
            baud_rate: 115_200,
            data_bits: SerialDataBits::Eight,
            parity: SerialParity::None,
            stop_bits: SerialStopBits::One,
            flow_control: SerialFlowControl::None,
        }
    }
}

/// Enumerate device names without opening a terminal session. OS discovery may
/// be incomplete for virtual/permission-restricted devices; manual paths remain valid.
pub fn available_devices() -> anyhow::Result<Vec<String>> {
    let mut names: Vec<_> = serialport::available_ports()?
        .into_iter()
        .map(|p| p.port_name)
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}

pub(super) struct SerialTransport {
    tx: Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
}
impl SerialTransport {
    pub(super) fn start(
        device: String,
        settings: SerialSettings,
        generation: u64,
        events: Sender<WorkerByteEvent>,
    ) -> Self {
        let (tx, rx) = async_channel::bounded(64);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        thread::spawn(move || run(device, settings, generation, events, rx, worker_stop));
        Self { tx, stop }
    }
    pub(super) fn send(&self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() > 64 * 1024 {
            return Err("Serial input exceeds the 64 KiB per-write limit; nothing was sent.");
        }
        self.tx.try_send(bytes.to_vec()).map_err(|e| match e {
            async_channel::TrySendError::Full(_) => "Serial input queue is full; nothing was sent.",
            async_channel::TrySendError::Closed(_) => {
                "Serial connection is closed; nothing was sent."
            }
        })
    }
}
impl Drop for SerialTransport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.tx.close();
    }
}
// Serialize openings of an identical device name during local reconnect. The
// OS remains authoritative for aliases and access by other processes.
fn device_lock(device: &str) -> Arc<parking_lot::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<
        parking_lot::Mutex<
            std::collections::HashMap<String, std::sync::Weak<parking_lot::Mutex<()>>>,
        >,
    > = std::sync::OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(|| parking_lot::Mutex::new(std::collections::HashMap::new()))
        .lock();
    locks.retain(|_, value| value.strong_count() > 0);
    if let Some(lock) = locks.get(device).and_then(std::sync::Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(parking_lot::Mutex::new(()));
    locks.insert(device.to_owned(), Arc::downgrade(&lock));
    lock
}

fn run(
    device: String,
    settings: SerialSettings,
    generation: u64,
    events: Sender<WorkerByteEvent>,
    writes: Receiver<Vec<u8>>,
    stop: Arc<AtomicBool>,
) {
    let lock = device_lock(&device);
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    let _permit = loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        if let Some(permit) = lock.try_lock() {
            break permit;
        }
        if std::time::Instant::now() >= deadline {
            emit(
                &events,
                &stop,
                WorkerByteEvent::TcpError(generation, "Serial device is already in use".into()),
            );
            return;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let open = || -> anyhow::Result<Box<dyn serialport::SerialPort>> {
        anyhow::ensure!(!device.trim().is_empty(), "Serial device is required");
        anyhow::ensure!(settings.baud_rate > 0, "Serial baud rate must be positive");
        let bits = match settings.data_bits {
            SerialDataBits::Five => serialport::DataBits::Five,
            SerialDataBits::Six => serialport::DataBits::Six,
            SerialDataBits::Seven => serialport::DataBits::Seven,
            SerialDataBits::Eight => serialport::DataBits::Eight,
        };
        let parity = match settings.parity {
            SerialParity::None => serialport::Parity::None,
            SerialParity::Odd => serialport::Parity::Odd,
            SerialParity::Even => serialport::Parity::Even,
        };
        let stops = match settings.stop_bits {
            SerialStopBits::One => serialport::StopBits::One,
            SerialStopBits::Two => serialport::StopBits::Two,
        };
        let flow = match settings.flow_control {
            SerialFlowControl::None => serialport::FlowControl::None,
            SerialFlowControl::Software => serialport::FlowControl::Software,
            SerialFlowControl::Hardware => serialport::FlowControl::Hardware,
        };
        Ok(serialport::new(&device, settings.baud_rate)
            .data_bits(bits)
            .parity(parity)
            .stop_bits(stops)
            .flow_control(flow)
            .timeout(Duration::from_millis(20))
            .open()?)
    };
    let mut port = match open() {
        Ok(port) => port,
        Err(e) => {
            emit(
                &events,
                &stop,
                WorkerByteEvent::TcpError(generation, e.to_string()),
            );
            return;
        }
    };
    if !emit(&events, &stop, WorkerByteEvent::TcpConnected(generation)) {
        return;
    }
    let mut buf = [0u8; 16_384];
    let mut pending: Option<(Vec<u8>, usize)> = None;
    while !stop.load(Ordering::Acquire) {
        match port.read(&mut buf) {
            Ok(0) => {
                emit(
                    &events,
                    &stop,
                    WorkerByteEvent::TcpError(generation, "Serial device closed".into()),
                );
                break;
            }
            Ok(n) => {
                if !emit(
                    &events,
                    &stop,
                    WorkerByteEvent::PtyOutput(generation, buf[..n].to_vec()),
                ) {
                    break;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(e) => {
                emit(
                    &events,
                    &stop,
                    WorkerByteEvent::TcpError(generation, e.to_string()),
                );
                break;
            }
        }
        if pending.is_none() {
            match writes.try_recv() {
                Ok(bytes) => pending = Some((bytes, 0)),
                Err(async_channel::TryRecvError::Closed) => break,
                Err(async_channel::TryRecvError::Empty) => {}
            }
        }
        if let Some((bytes, offset)) = &mut pending {
            if *offset == bytes.len() {
                pending = None;
                continue;
            }
            match port.write(&bytes[*offset..]) {
                Ok(0) => {
                    emit(
                        &events,
                        &stop,
                        WorkerByteEvent::TcpError(
                            generation,
                            "Serial device stopped accepting data".into(),
                        ),
                    );
                    break;
                }
                Ok(n) => {
                    *offset += n;
                    if *offset == bytes.len() {
                        pending = None;
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => {
                    emit(
                        &events,
                        &stop,
                        WorkerByteEvent::TcpError(generation, e.to_string()),
                    );
                    break;
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::fd::FromRawFd;
    use std::time::Instant;

    #[test]
    fn serial_virtual_pty_roundtrip_and_unplug() {
        let mut master = -1;
        let mut slave = -1;
        // SAFETY: valid output pointers; null arguments request default termios and size.
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            0
        );
        let mut name = [0i8; 512];
        // SAFETY: slave is an open descriptor, buffer has the given size.
        assert_eq!(
            unsafe { libc::ttyname_r(slave, name.as_mut_ptr(), name.len()) },
            0
        );
        // SAFETY: ttyname_r has produced a NUL-terminated string.
        let device = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }
            .to_str()
            .unwrap()
            .to_owned();
        // SAFETY: ownership of these descriptors belongs to this test.
        unsafe {
            libc::close(slave);
            libc::fcntl(master, libc::F_SETFL, libc::O_NONBLOCK);
        }
        // SAFETY: master is valid and now exclusively owned by File.
        let mut peer = unsafe { std::fs::File::from_raw_fd(master) };
        let (events, rx) = async_channel::bounded(32);
        let transport = SerialTransport::start(
            device.clone(),
            SerialSettings::default(),
            19,
            events.clone(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let wait_event = |check: &dyn Fn(&WorkerByteEvent) -> bool| loop {
            if let Ok(event) = rx.try_recv() {
                if check(&event) {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "serial event timed out");
            thread::sleep(Duration::from_millis(5));
        };
        wait_event(&|event| matches!(event, WorkerByteEvent::TcpConnected(19)));
        peer.write_all(b"SERIAL_FROM_PEER").unwrap();
        wait_event(
            &|event| matches!(event, WorkerByteEvent::PtyOutput(19, data) if data == b"SERIAL_FROM_PEER"),
        );
        transport.send(b"SERIAL_TO_PEER").unwrap();
        let mut got = Vec::new();
        while got.len() < 14 {
            let mut data = [0; 32];
            match peer.read(&mut data) {
                Ok(n) => got.extend_from_slice(&data[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("serial read: {e}"),
            }
            assert!(Instant::now() < deadline, "serial output timed out");
        }
        assert_eq!(got, b"SERIAL_TO_PEER");
        drop(transport);
        let reconnected = SerialTransport::start(device, SerialSettings::default(), 20, events);
        wait_event(&|event| matches!(event, WorkerByteEvent::TcpConnected(20)));
        reconnected.send(b"NEW").unwrap();
        let mut after = Vec::new();
        while after.len() < 3 {
            let mut buf = [0; 8];
            match peer.read(&mut buf) {
                Ok(n) => after.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("serial reconnect read: {e}"),
            }
            assert!(Instant::now() < deadline, "serial reconnect timed out");
        }
        assert_eq!(after, b"NEW");
        drop(peer);
        wait_event(&|event| matches!(event, WorkerByteEvent::TcpError(20, _)));
    }
    #[test]
    fn settings_roundtrip_and_old_profile_default() {
        let profile = crate::ConnectionProfile::local_default();
        let mut json = serde_json::to_value(&profile).unwrap();
        json.as_object_mut().unwrap().remove("serial");
        let old: crate::ConnectionProfile = serde_json::from_value(json).unwrap();
        assert_eq!(old.serial, SerialSettings::default());
        let settings = SerialSettings {
            baud_rate: 921_600,
            data_bits: SerialDataBits::Seven,
            parity: SerialParity::Even,
            stop_bits: SerialStopBits::Two,
            flow_control: SerialFlowControl::Hardware,
        };
        assert_eq!(
            serde_json::from_str::<SerialSettings>(&serde_json::to_string(&settings).unwrap())
                .unwrap(),
            settings
        );
    }
}
