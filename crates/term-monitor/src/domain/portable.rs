//! Portable local sampling for macOS/Windows. This deliberately does not expose
//! PID-based destructive actions: sysinfo's start time has only second precision
//! and is not a stable process handle.
use crate::{DiskMountStat, MonitorSnapshot, ProcessEntry};
use std::time::Instant;
use sysinfo::{
    CpuRefreshKind, Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind,
    Users,
};

pub struct PortableSampler {
    system: System,
    disks: Disks,
    networks: Networks,
    users: Users,
    previous_net: Option<(Instant, u64, u64)>,
    initialized: bool,
}
impl Default for PortableSampler {
    fn default() -> Self {
        Self {
            system: System::new(),
            disks: Disks::new(),
            networks: Networks::new(),
            users: Users::new(),
            previous_net: None,
            initialized: false,
        }
    }
}
impl PortableSampler {
    pub fn sample(&mut self) -> MonitorSnapshot {
        if !self.initialized {
            self.system
                .refresh_cpu_list(CpuRefreshKind::new().with_cpu_usage());
            self.networks.refresh_list();
            self.disks.refresh_list();
            self.users.refresh_list();
            self.initialized = true;
        } else {
            self.system.refresh_cpu_usage();
            self.networks.refresh_list();
            self.disks.refresh_list();
        }
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            ProcessRefreshKind::new()
                .with_cpu()
                .with_memory()
                .with_user(UpdateKind::OnlyIfNotSet),
        );
        let mut snapshot = MonitorSnapshot {
            hostname: System::host_name().unwrap_or_else(|| "localhost".into()),
            kernel: format!(
                "{} {}",
                System::name().unwrap_or_default(),
                System::kernel_version().unwrap_or_default()
            )
            .trim()
            .to_owned(),
            uptime_secs: System::uptime(),
            cpu_percent: self.system.global_cpu_usage(),
            per_core_percent: self
                .system
                .cpus()
                .iter()
                .map(|cpu| cpu.cpu_usage())
                .collect(),
            mem_total_bytes: self.system.total_memory(),
            mem_used_bytes: self.system.used_memory(),
            swap_available: true,
            swap_total_bytes: self.system.total_swap(),
            swap_used_bytes: self.system.used_swap(),
            load_avg_available: !cfg!(windows),
            ..Default::default()
        };
        let load = System::load_average();
        snapshot.load_avg = [load.one as f32, load.five as f32, load.fifteen as f32];
        let mut rx = 0u64;
        let mut tx = 0u64;
        for (name, network) in &self.networks {
            if name.starts_with("lo") {
                continue;
            }
            rx = rx.saturating_add(network.total_received());
            tx = tx.saturating_add(network.total_transmitted());
        }
        snapshot.rx_total_bytes = rx;
        snapshot.tx_total_bytes = tx;
        let now = Instant::now();
        if let Some((at, prev_rx, prev_tx)) = self.previous_net {
            let elapsed = now.duration_since(at).as_secs_f64().max(0.05);
            snapshot.rx_bytes_per_sec = rx.saturating_sub(prev_rx) as f64 / elapsed;
            snapshot.tx_bytes_per_sec = tx.saturating_sub(prev_tx) as f64 / elapsed;
        }
        self.previous_net = Some((now, rx, tx));
        for disk in &self.disks {
            let total = disk.total_space();
            if total > 0 {
                snapshot.disks.push(DiskMountStat {
                    mount: disk.mount_point().to_string_lossy().into_owned(),
                    total_bytes: total,
                    used_bytes: total.saturating_sub(disk.available_space()),
                });
            }
        }
        for process in self.system.processes().values() {
            snapshot.top_processes.push(ProcessEntry {
                pid: process.pid().as_u32(),
                start_ticks: process.start_time(),
                name: process.name().to_string_lossy().into_owned(),
                user: process
                    .user_id()
                    .and_then(|id| self.users.get_user_by_id(id))
                    .map_or_else(|| "—".into(), |user| user.name().to_owned()),
                state: process.status().to_string().chars().next().unwrap_or('?'),
                cpu_percent: process.cpu_usage(),
                rss_bytes: process.memory(),
            });
        }
        snapshot.process_count = snapshot.top_processes.len();
        snapshot.top_processes.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| b.rss_bytes.cmp(&a.rss_bytes))
        });
        snapshot
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_reads_live_local_host_without_collecting_commands() {
        let mut sampler = PortableSampler::default();
        let s = sampler.sample();
        assert!(!s.hostname.is_empty());
        assert!(s.mem_total_bytes > 0);
        assert!(s.process_count > 0);
        assert!(s.top_processes.iter().any(|p| p.pid == std::process::id()));
        assert!(!s.process_actions_available && !s.disk_io_available);
    }
}
