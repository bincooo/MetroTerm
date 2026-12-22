//! Host telemetry sampler & process monitor for the Right Panel (`280px`).
//!
//! Reference: `MetroTerm/src/components/monitor/MonitorPanel.tsx` & `oxideterm-connection-monitor`.
//! Samples real Linux `/proc` metrics (CPU total & per-core %, Memory, Swap, Network RX/TX rates,
//! mounted filesystem usage, disk I/O, and interval-based process CPU) with graceful cross-platform fallback.

#[cfg(any(target_os = "windows", target_os = "macos", test))]
mod portable;
pub mod remote_domain;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::time::Instant;

use serde::{Deserialize, Serialize};

pub const HISTORY_CAPACITY: usize = 60;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DiskMountStat {
    pub mount: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProcessEntry {
    pub pid: u32,
    /// Linux /proc start time identifies this process across PID reuse.
    pub start_ticks: u64,
    pub name: String,
    pub user: String,
    pub state: char,
    pub cpu_percent: f32,
    pub rss_bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MonitorSnapshot {
    pub hostname: String,
    pub kernel: String,
    pub uptime_secs: u64,
    pub load_avg: [f32; 3],
    pub cpu_percent: f32,
    #[serde(default)]
    pub cpu_estimated: bool,
    #[serde(default)]
    pub cpu_core_count: usize,
    pub per_core_percent: Vec<f32>,
    pub mem_total_bytes: u64,
    pub mem_used_bytes: u64,
    #[serde(default)]
    pub swap_available: bool,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub rx_total_bytes: u64,
    pub tx_total_bytes: u64,
    #[serde(default)]
    pub load_avg_available: bool,
    #[serde(default)]
    pub disk_io_available: bool,
    #[serde(default)]
    pub process_actions_available: bool,
    pub disk_read_bytes_per_sec: f64,
    pub disk_write_bytes_per_sec: f64,
    pub disks: Vec<DiskMountStat>,
    pub process_count: usize,
    pub top_processes: Vec<ProcessEntry>,
}

impl MonitorSnapshot {
    #[must_use]
    pub fn mem_percent(&self) -> f32 {
        if self.mem_total_bytes == 0 {
            0.0
        } else {
            ((self.mem_used_bytes as f64 / self.mem_total_bytes as f64) * 100.0) as f32
        }
    }

    #[must_use]
    pub fn swap_percent(&self) -> f32 {
        if self.swap_total_bytes == 0 {
            0.0
        } else {
            ((self.swap_used_bytes as f64 / self.swap_total_bytes as f64) * 100.0) as f32
        }
    }
}

/// Filter all sampled processes before limiting the displayed rows.
#[must_use]
pub fn matching_processes<'a>(
    snapshot: &'a MonitorSnapshot,
    query: &str,
    sort_memory: bool,
) -> Vec<&'a ProcessEntry> {
    let query = query.trim().to_lowercase();
    let mut rows: Vec<_> = snapshot
        .top_processes
        .iter()
        .filter(|p| {
            query.is_empty()
                || p.name.to_lowercase().contains(&query)
                || p.user.to_lowercase().contains(&query)
                || p.pid.to_string().contains(&query)
        })
        .collect();
    if sort_memory {
        rows.sort_by_key(|p| std::cmp::Reverse(p.rss_bytes));
    } else {
        rows.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| b.rss_bytes.cmp(&a.rss_bytes))
        });
    }
    rows
}

/// Fixed widths for the process table's PID / User / CPU / Memory columns. The
/// Name column takes the remaining width. These are not user-resizable.
pub const PROCESS_COLUMN_WIDTHS: [f32; 4] = [46.0, 54.0, 42.0, 68.0];

/// Rolling 60-sample sparkline series matching `MetroTerm`'s `Spark` charts.
#[derive(Clone, Debug, Default)]
pub struct TelemetryHistory {
    pub cpu: VecDeque<f32>,
    pub mem: VecDeque<f32>,
    pub rx_kbps: VecDeque<f32>,
    pub tx_kbps: VecDeque<f32>,
    pub disk_read_kbps: VecDeque<f32>,
    pub disk_write_kbps: VecDeque<f32>,
}

impl TelemetryHistory {
    pub fn push_snapshot(&mut self, snap: &MonitorSnapshot) {
        push_ring(&mut self.cpu, snap.cpu_percent);
        push_ring(&mut self.mem, snap.mem_percent());
        push_ring(&mut self.rx_kbps, (snap.rx_bytes_per_sec / 1024.0) as f32);
        push_ring(&mut self.tx_kbps, (snap.tx_bytes_per_sec / 1024.0) as f32);
        push_ring(
            &mut self.disk_read_kbps,
            (snap.disk_read_bytes_per_sec / 1024.0) as f32,
        );
        push_ring(
            &mut self.disk_write_kbps,
            (snap.disk_write_bytes_per_sec / 1024.0) as f32,
        );
    }
}

fn push_ring(ring: &mut VecDeque<f32>, value: f32) {
    if ring.len() >= HISTORY_CAPACITY {
        ring.pop_front();
    }
    ring.push_back(value.clamp(0.0, 1_000_000.0));
}

#[derive(Clone, Copy, Debug, Default)]
struct CpuJiffies {
    idle: u64,
    total: u64,
}

/// Stateful host sampler computing delta CPU% and network throughput between ticks.
pub struct HostMonitorSampler {
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    prev_total_cpu: Option<CpuJiffies>,
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    prev_core_cpus: Vec<CpuJiffies>,
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    prev_net: Option<(u64, u64, Instant)>,
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    prev_disk: Option<(u64, u64, Instant)>,
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    prev_processes: HashMap<(u32, u64), u64>,
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    prev_process_at: Option<Instant>,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    portable: portable::PortableSampler,
    pub history: TelemetryHistory,
    pub latest: MonitorSnapshot,
    pub paused: bool,
    pub interval_secs: u64,
}

impl Default for HostMonitorSampler {
    fn default() -> Self {
        let mut sampler = Self::new_idle();
        sampler.sample_now();
        sampler
    }
}

impl HostMonitorSampler {
    /// Construct without collecting telemetry; useful while a monitor is hidden.
    #[must_use]
    pub fn new_idle() -> Self {
        Self {
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            prev_total_cpu: None,
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            prev_core_cpus: Vec::new(),
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            prev_net: None,
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            prev_disk: None,
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            prev_processes: HashMap::new(),
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            prev_process_at: None,
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            portable: portable::PortableSampler::default(),
            history: TelemetryHistory::default(),
            latest: MonitorSnapshot::default(),
            paused: false,
            interval_secs: 2,
        }
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub fn sample_now(&mut self) -> &MonitorSnapshot {
        self.latest = self.portable.sample();
        self.history.push_snapshot(&self.latest);
        &self.latest
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    pub fn sample_now(&mut self) -> &MonitorSnapshot {
        let mut snap = MonitorSnapshot {
            hostname: read_trimmed("/proc/sys/kernel/hostname")
                .unwrap_or_else(|| "localhost".to_owned()),
            kernel: read_os_description(),
            uptime_secs: read_uptime_secs(),
            load_avg: read_loadavg(),
            load_avg_available: true,
            disk_io_available: true,
            swap_available: true,
            process_actions_available: cfg!(target_os = "linux"),
            ..Default::default()
        };

        let (total_jiffies, core_jiffies) = read_cpu_jiffies();
        if let Some(prev) = self.prev_total_cpu {
            snap.cpu_percent = delta_cpu_percent(prev, total_jiffies);
        }
        self.prev_total_cpu = Some(total_jiffies);

        if self.prev_core_cpus.len() == core_jiffies.len() {
            snap.per_core_percent = self
                .prev_core_cpus
                .iter()
                .zip(&core_jiffies)
                .map(|(&p, &c)| delta_cpu_percent(p, c))
                .collect();
        } else {
            snap.per_core_percent = vec![0.0; core_jiffies.len()];
        }
        self.prev_core_cpus = core_jiffies;

        let (mem_total, mem_used, swap_total, swap_used) = read_meminfo();
        snap.mem_total_bytes = mem_total;
        snap.mem_used_bytes = mem_used;
        snap.swap_total_bytes = swap_total;
        snap.swap_used_bytes = swap_used;

        let (rx_total, tx_total) = read_net_totals();
        snap.rx_total_bytes = rx_total;
        snap.tx_total_bytes = tx_total;
        let now = Instant::now();
        if let Some((prev_rx, prev_tx, prev_at)) = self.prev_net {
            let dt = now.duration_since(prev_at).as_secs_f64().max(0.05);
            snap.rx_bytes_per_sec = rx_total.saturating_sub(prev_rx) as f64 / dt;
            snap.tx_bytes_per_sec = tx_total.saturating_sub(prev_tx) as f64 / dt;
        }
        self.prev_net = Some((rx_total, tx_total, now));

        let (disk_read, disk_write) = read_disk_totals();
        if let Some((prev_read, prev_write, prev_at)) = self.prev_disk {
            let dt = now.duration_since(prev_at).as_secs_f64().max(0.05);
            snap.disk_read_bytes_per_sec = disk_read.saturating_sub(prev_read) as f64 / dt;
            snap.disk_write_bytes_per_sec = disk_write.saturating_sub(prev_write) as f64 / dt;
        }
        self.prev_disk = Some((disk_read, disk_write, now));
        snap.disks = read_disks();
        let elapsed = self
            .prev_process_at
            .map(|prev| now.duration_since(prev).as_secs_f64().max(0.05));
        let (proc_count, procs, process_ticks) =
            read_processes(usize::MAX, &self.prev_processes, elapsed);
        self.prev_processes = process_ticks;
        self.prev_process_at = Some(now);
        snap.process_count = proc_count;
        snap.top_processes = procs;

        self.history.push_snapshot(&snap);
        self.latest = snap;
        &self.latest
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessSignal {
    Terminate,
    Kill,
}

/// Return the command line of the same process that was sampled, not a reused PID.
pub fn process_command_line(pid: u32, start_ticks: u64) -> Result<String, String> {
    verify_process_identity(pid, start_ticks)?;
    let bytes = fs::read(format!("/proc/{pid}/cmdline"))
        .map_err(|err| format!("Could not read command line: {err}"))?;
    verify_process_identity(pid, start_ticks)?;
    if bytes.is_empty() {
        return Err("This process has no readable command line".into());
    }
    let payload = bytes.strip_suffix(&[0]).unwrap_or(&bytes);
    let args: Vec<_> = payload
        .split(|&b| b == 0)
        .map(|arg| quote_command_arg(&String::from_utf8_lossy(arg)))
        .collect();
    Ok(args.join(" "))
}

fn quote_command_arg(arg: &str) -> String {
    if !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_+-./:=@%".contains(c))
    {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

fn verify_process_identity(pid: u32, expected_start: u64) -> Result<(), String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))
        .map_err(|err| format!("Process has exited or is inaccessible: {err}"))?;
    let end = stat
        .rfind(')')
        .ok_or("Process information has an invalid format")?;
    let start = stat
        .get(end + 2..)
        .and_then(|after| after.split_whitespace().nth(19))
        .and_then(|field| field.parse::<u64>().ok())
        .ok_or("Process start time is unavailable")?;
    if start != expected_start {
        return Err("Process has exited; PID was reused".into());
    }
    Ok(())
}

/// Signal a stable Linux pidfd after checking the sampled process identity.
/// Never fall back to an unchecked PID, which could target a different process.
pub fn send_process_signal(pid: u32, start_ticks: u64, sig: ProcessSignal) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        // SAFETY: `pidfd_open(2)` 只读取 `pid` 并返回新的 fd 或 -1，不涉及指针或所有权；
        // 参数均为整数，调用失败由下方 `raw < 0` 分支处理。
        let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
        if raw < 0 {
            return Err(format!(
                "Could not safely open process: {}",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: `raw` 已确认 >= 0（上方分支已提前返回），是 `pidfd_open` 刚返回的、由本函数
        // 独占的有效 fd；`from_raw_fd` 取得其所有权，`fd` 离开作用域时负责关闭，不会重复释放。
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        verify_process_identity(pid, start_ticks)?;
        let signal = match sig {
            ProcessSignal::Terminate => libc::SIGTERM,
            ProcessSignal::Kill => libc::SIGKILL,
        };
        // SAFETY: `fd.as_raw_fd()` 是仍存活的 pidfd；`signal` 为 SIGTERM/SIGKILL 常量；
        // siginfo 传空指针在 `pidfd_send_signal` 中是合法用法（表示不带额外 siginfo），
        // 第四个参数 0 为保留位。所有参数类型与内核 ABI 一致。
        let rc = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (pid, start_ticks, sig);
        Err("Secure process operations are not supported on this system".into())
    }
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_trimmed(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_uptime_secs() -> u64 {
    fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map_or(0, |v| v as u64)
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_loadavg() -> [f32; 3] {
    let Ok(s) = fs::read_to_string("/proc/loadavg") else {
        return [0.0; 3];
    };
    let mut parts = s.split_whitespace();
    [
        parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0),
        parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0),
        parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0),
    ]
}

fn parse_jiffies_line(line: &str) -> Option<CpuJiffies> {
    let vals: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|t| t.parse::<u64>().ok())
        .collect();
    if vals.len() < 4 {
        return None;
    }
    let idle = vals[3].saturating_add(vals.get(4).copied().unwrap_or(0));
    let total: u64 = vals
        .iter()
        .fold(0u64, |sum, value| sum.saturating_add(*value));
    Some(CpuJiffies { idle, total })
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_cpu_jiffies() -> (CpuJiffies, Vec<CpuJiffies>) {
    let Ok(text) = fs::read_to_string("/proc/stat") else {
        return (CpuJiffies::default(), Vec::new());
    };
    let mut total = CpuJiffies::default();
    let mut cores = Vec::new();
    for line in text.lines() {
        if line.starts_with("cpu ") {
            if let Some(j) = parse_jiffies_line(line) {
                total = j;
            }
        } else if line.starts_with("cpu") {
            if let Some(j) = parse_jiffies_line(line) {
                cores.push(j);
            }
        }
    }
    (total, cores)
}

fn delta_cpu_percent(prev: CpuJiffies, cur: CpuJiffies) -> f32 {
    let dt = cur.total.saturating_sub(prev.total);
    if dt == 0 {
        return 0.0;
    }
    let didle = cur.idle.saturating_sub(prev.idle);
    let busy = dt.saturating_sub(didle);
    ((busy as f64 / dt as f64) * 100.0).clamp(0.0, 100.0) as f32
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_meminfo() -> (u64, u64, u64, u64) {
    let Ok(text) = fs::read_to_string("/proc/meminfo") else {
        return (0, 0, 0, 0);
    };
    let mut mem_total = 0u64;
    let mut mem_avail = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(key) = it.next() else { continue };
        let Some(kb) = it.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        let bytes = kb * 1024;
        match key {
            "MemTotal:" => mem_total = bytes,
            "MemAvailable:" => mem_avail = bytes,
            "SwapTotal:" => swap_total = bytes,
            "SwapFree:" => swap_free = bytes,
            _ => {}
        }
    }
    (
        mem_total,
        mem_total.saturating_sub(mem_avail),
        swap_total,
        swap_total.saturating_sub(swap_free),
    )
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_net_totals() -> (u64, u64) {
    let Ok(text) = fs::read_to_string("/proc/net/dev") else {
        return (0, 0);
    };
    let mut rx = 0u64;
    let mut tx = 0u64;
    for line in text.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        if iface.trim() == "lo" {
            continue;
        }
        let cols: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|v| v.parse::<u64>().ok())
            .collect();
        if cols.len() >= 9 {
            rx = rx.saturating_add(cols[0]);
            tx = tx.saturating_add(cols[8]);
        }
    }
    (rx, tx)
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_os_description() -> String {
    let name = fs::read_to_string("/etc/os-release").ok().and_then(|s| {
        s.lines().find_map(|line| {
            line.strip_prefix("PRETTY_NAME=")
                .map(|v| v.trim_matches('"').to_owned())
        })
    });
    name.map_or_else(
        || std::env::consts::OS.to_owned(),
        |n| format!("Linux ({n})"),
    )
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn decode_mount(value: &str) -> String {
    value
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_disks() -> Vec<DiskMountStat> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
        for line in mounts.lines() {
            let mut parts = line.split_whitespace();
            let device = parts.next().unwrap_or("");
            let mount = decode_mount(parts.next().unwrap_or(""));
            if mount != "/" && !device.starts_with("/dev/") {
                continue;
            }
            if !seen.insert(mount.clone()) {
                continue;
            }
            let Ok(path) = CString::new(mount.as_bytes()) else {
                continue;
            };
            // SAFETY: `libc::statvfs` 是全零有效的 POD 结构体，`zeroed()` 可安全构造；
            // 随后由 `statvfs` 填充，读取前已检查返回值 == 0。
            let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
            // SAFETY: `path` 是 `CString`，其 `as_ptr()` 指向以 NUL 结尾的有效缓冲区且在此调用期间存活；
            // `stat` 是可写的、正确类型的栈变量。调用失败时返回值非 0，已在下文跳过。
            if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
                continue;
            }
            let block = stat.f_frsize as u64;
            let total = (stat.f_blocks as u64).saturating_mul(block);
            let free = (stat.f_bfree as u64).saturating_mul(block);
            if total == 0 {
                continue;
            }
            result.push(DiskMountStat {
                mount,
                total_bytes: total,
                used_bytes: total.saturating_sub(free),
            });
        }
        result.sort_by(|a, b| (a.mount != "/", &a.mount).cmp(&(b.mount != "/", &b.mount)));
        result
    }
    #[cfg(not(unix))]
    {
        Vec::new()
    }
}

/// Counters for whole physical devices, avoiding partitions and stacked virtual devices.
#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_disk_totals() -> (u64, u64) {
    let disks: HashSet<String> = fs::read_dir("/sys/block")
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("device").exists())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let text = fs::read_to_string("/proc/diskstats").unwrap_or_default();
    let mut read = 0u64;
    let mut write = 0u64;
    for line in text.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() < 10 || !disks.contains(fields[2]) {
            continue;
        }
        read = read.saturating_add(fields[5].parse::<u64>().unwrap_or(0).saturating_mul(512));
        write = write.saturating_add(fields[9].parse::<u64>().unwrap_or(0).saturating_mul(512));
    }
    (read, write)
}

/// Order processes by CPU% then memory, matching the local monitor.
pub(crate) fn sort_processes(processes: &mut [ProcessEntry]) {
    processes.sort_by(|a, b| {
        b.cpu_percent
            .total_cmp(&a.cpu_percent)
            .then_with(|| b.rss_bytes.cmp(&a.rss_bytes))
    });
}

fn process_cpu_percent(
    previous: Option<u64>,
    current: u64,
    elapsed: Option<f64>,
    ticks_per_sec: f64,
) -> f32 {
    match (previous, elapsed) {
        (Some(prev), Some(seconds)) if seconds > 0.0 && ticks_per_sec > 0.0 => {
            ((current.saturating_sub(prev) as f64 / ticks_per_sec / seconds) * 100.0) as f32
        }
        _ => 0.0,
    }
}

#[cfg(any(not(any(target_os = "windows", target_os = "macos")), test))]
fn read_processes(
    limit: usize,
    previous: &HashMap<(u32, u64), u64>,
    elapsed: Option<f64>,
) -> (usize, Vec<ProcessEntry>, HashMap<(u32, u64), u64>) {
    let Ok(dir) = fs::read_dir("/proc") else {
        return (0, Vec::new(), HashMap::new());
    };
    let users: HashMap<u32, String> = fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<_> = l.split(':').collect();
            Some((f.get(2)?.parse().ok()?, f.first()?.to_string()))
        })
        .collect();
    #[cfg(unix)]
    let (page_size, ticks_per_sec) = {
        // SAFETY: `sysconf` 只读取系统配置，无指针参数、无内存访问；
        // `_SC_PAGESIZE` / `_SC_CLK_TCK` 是合法常量，返回值 <= 0 时已回退到默认值。
        let p = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let t = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        (
            if p > 0 { p as u64 } else { 4096 },
            if t > 0 { t as f64 } else { 100.0 },
        )
    };
    #[cfg(not(unix))]
    let (page_size, ticks_per_sec) = (4096u64, 100.0);
    let mut list = Vec::new();
    let mut next = HashMap::new();
    let mut total_count = 0;
    for entry in dir.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        total_count += 1;
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let (Some(lparen), Some(rparen)) = (stat.find('('), stat.rfind(')')) else {
            continue;
        };
        let after: Vec<&str> = stat[rparen + 2..].split_whitespace().collect();
        if after.len() < 22 {
            continue;
        }
        let cpu_ticks = after[11]
            .parse::<u64>()
            .unwrap_or(0)
            .saturating_add(after[12].parse::<u64>().unwrap_or(0));
        let start = after[19].parse::<u64>().unwrap_or(0);
        let key = (pid, start);
        next.insert(key, cpu_ticks);
        let cpu_percent = process_cpu_percent(
            previous.get(&key).copied(),
            cpu_ticks,
            elapsed,
            ticks_per_sec,
        );
        #[cfg(unix)]
        let user = {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(entry.path())
                .ok()
                .map(|m| m.uid())
                .map(|uid| users.get(&uid).cloned().unwrap_or_else(|| uid.to_string()))
                .unwrap_or_else(|| "—".into())
        };
        #[cfg(not(unix))]
        let user = {
            let _ = &users;
            "—".into()
        };
        list.push(ProcessEntry {
            pid,
            start_ticks: start,
            name: stat[lparen + 1..rparen].to_owned(),
            user,
            state: after[0].chars().next().unwrap_or('S'),
            cpu_percent,
            rss_bytes: after[21]
                .parse::<u64>()
                .unwrap_or(0)
                .saturating_mul(page_size),
        });
    }
    sort_processes(&mut list);
    list.truncate(limit);
    (total_count, list, next)
}

#[must_use]
pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtering_precedes_sort_and_the_view_limit() {
        let mut snap = MonitorSnapshot::default();
        for pid in 1..=30 {
            snap.top_processes.push(ProcessEntry {
                pid,
                name: format!("job-{pid}"),
                user: if pid == 30 { "Alice" } else { "bob" }.into(),
                cpu_percent: pid as f32,
                rss_bytes: (31 - pid) as u64,
                ..Default::default()
            });
        }
        let all = matching_processes(&snap, "", false);
        assert_eq!(all[0].pid, 30);
        assert_eq!(matching_processes(&snap, "", true)[0].pid, 1);
        assert_eq!(matching_processes(&snap, "ALICE", true)[0].pid, 30);
        assert_eq!(matching_processes(&snap, "job-30", false)[0].pid, 30);
        assert_eq!(matching_processes(&snap, "30", true)[0].pid, 30);
        assert!(matching_processes(&snap, "absent", false).is_empty());
    }

    #[test]
    fn process_column_widths_are_fixed_and_fit_the_default_panel() {
        assert_eq!(PROCESS_COLUMN_WIDTHS, [46.0, 54.0, 42.0, 68.0]);
        // Together with the 40px Name floor and the shared 6px side padding
        // and 4px gaps, the four fixed columns fit the default 280px panel
        // without horizontal scrolling.
        let fixed: f32 = PROCESS_COLUMN_WIDTHS.iter().sum();
        let gaps = 4.0 * 4.0;
        assert!(
            fixed + 40.0 + 6.0 * 2.0 + gaps <= 280.0,
            "fixed columns must fit the default 280px panel"
        );
    }

    #[test]
    fn process_cpu_uses_real_interval_ticks_and_handles_reset() {
        assert_eq!(process_cpu_percent(Some(100), 150, Some(2.0), 100.0), 25.0);
        assert_eq!(process_cpu_percent(None, 150, Some(2.0), 100.0), 0.0);
        assert_eq!(process_cpu_percent(Some(150), 100, Some(2.0), 100.0), 0.0);
    }

    #[test]
    fn mount_paths_decode_linux_escapes() {
        assert_eq!(decode_mount("/mnt/my\\040disk"), "/mnt/my disk");
    }

    #[test]
    fn command_line_and_pid_reuse_checks() {
        let mut sampler = HostMonitorSampler::default();
        sampler.sample_now();
        let entry = sampler
            .latest
            .top_processes
            .iter()
            .find(|p| p.pid == std::process::id())
            .unwrap();
        assert!(
            !process_command_line(entry.pid, entry.start_ticks)
                .unwrap()
                .is_empty()
        );
        assert!(process_command_line(entry.pid, entry.start_ticks.wrapping_add(1)).is_err());
        assert!(
            send_process_signal(
                entry.pid,
                entry.start_ticks.wrapping_add(1),
                ProcessSignal::Terminate
            )
            .is_err()
        );
        assert_eq!(quote_command_arg("two words"), "'two words'");
        assert_eq!(quote_command_arg("it's"), "'it'\\''s'");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn signals_target_only_the_sampled_process() {
        use std::process::{Command, Stdio};
        for signal in [ProcessSignal::Terminate, ProcessSignal::Kill] {
            let mut child = Command::new("sleep")
                .arg("30")
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            let mut sampler = HostMonitorSampler::default();
            sampler.sample_now();
            let entry = sampler
                .latest
                .top_processes
                .iter()
                .find(|p| p.pid == child.id())
                .unwrap();
            assert!(
                send_process_signal(entry.pid, entry.start_ticks.wrapping_add(1), signal).is_err()
            );
            assert!(child.try_wait().unwrap().is_none());
            send_process_signal(entry.pid, entry.start_ticks, signal).unwrap();
            assert!(!child.wait().unwrap().success());
        }
    }

    #[test]
    fn host_monitor_samples_real_metrics_and_tracks_ring_history() {
        let mut sampler = HostMonitorSampler::default();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let snap = sampler.sample_now();
        assert!(snap.mem_total_bytes > 0);
        assert!(snap.process_count > 0);
        assert_eq!(sampler.history.mem.len(), 2);
    }
}
