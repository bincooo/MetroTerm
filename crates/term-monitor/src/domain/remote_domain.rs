//! Parsing and interval calculations for the fixed SSH monitor protocol.
use super::*;
mod darwin;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Linux,
    Darwin,
}

#[derive(Default)]
pub struct RemoteMonitorSampler {
    source: Option<Source>,
    previous_cpu: Option<CpuJiffies>,
    previous_cores: Vec<CpuJiffies>,
    previous_rates: Option<(Instant, u64, u64, u64, u64)>,
    previous_processes: HashMap<(u32, u64), u64>,
    pub latest: MonitorSnapshot,
    pub history: TelemetryHistory,
}

impl RemoteMonitorSampler {
    pub fn ingest(&mut self, text: &str) -> Result<(), String> {
        if text.len() > 2 * 1024 * 1024 {
            return Err("Remote sample too large".into());
        }
        let mut sections: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut current = "";
        for line in text.lines() {
            if let Some(name) = line.strip_prefix('@').filter(|n| {
                matches!(
                    *n,
                    "sys"
                        | "uptime"
                        | "load"
                        | "cpu"
                        | "mem"
                        | "net"
                        | "blocks"
                        | "io"
                        | "df"
                        | "hz"
                        | "pagesize"
                        | "ps"
                        | "pstat"
                        | "boot"
                        | "ncpu"
                        | "memsize"
                        | "vmstat"
                        | "swap"
                        | "netstat"
                        | "macps"
                        | "end"
                )
            }) {
                if sections.contains_key(name) {
                    return Err("Duplicate remote sample section".into());
                }
                sections.insert(name, Vec::new());
                current = name;
            } else if let Some(lines) = sections.get_mut(current) {
                lines.push(line);
            }
        }
        if !sections.contains_key("end") {
            return Err("Incomplete remote sample".into());
        }
        let get = |name: &str| sections.get(name).map(Vec::as_slice).unwrap_or(&[]);
        let sys = get("sys");
        if sys.len() < 3 {
            return Err("Incomplete remote system information".into());
        }
        let source = match sys[0].trim() {
            "Darwin" => Source::Darwin,
            "Linux" => Source::Linux,
            _ => return Err("Remote host is not a supported Linux or macOS system".into()),
        };
        if self.source != Some(source) {
            self.previous_cpu = None;
            self.previous_cores.clear();
            self.previous_rates = None;
            self.previous_processes.clear();
            self.history = TelemetryHistory::default();
            self.source = Some(source);
        }
        if source == Source::Darwin {
            return self.ingest_darwin(&sections);
        }
        let clean =
            |s: &str| -> String { s.chars().filter(|c| !c.is_control()).take(256).collect() };
        let mut snap = MonitorSnapshot {
            hostname: clean(sys[2]),
            kernel: format!("Linux {}", clean(sys[1])),
            load_avg_available: true,
            disk_io_available: true,
            swap_available: true,
            process_actions_available: true,
            ..Default::default()
        };
        snap.uptime_secs = get("uptime")
            .first()
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0) as u64;
        if let Some(line) = get("load").first() {
            for (slot, n) in snap.load_avg.iter_mut().zip(line.split_whitespace()) {
                *slot = n
                    .parse::<f32>()
                    .ok()
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .unwrap_or(0.0);
            }
        }
        let mut cpu = None;
        let mut cores = Vec::new();
        for line in get("cpu") {
            if line.starts_with("cpu ") {
                cpu = parse_jiffies_line(line);
            } else if line.starts_with("cpu") {
                if let Some(v) = parse_jiffies_line(line) {
                    cores.push(v);
                }
            }
        }
        let cpu = cpu.ok_or("Missing remote CPU counters")?;
        snap.cpu_percent = self
            .previous_cpu
            .map_or(0.0, |prev| delta_cpu_percent(prev, cpu));
        if self.previous_cores.len() == cores.len() {
            snap.per_core_percent = self
                .previous_cores
                .iter()
                .zip(&cores)
                .map(|(&a, &b)| delta_cpu_percent(a, b))
                .collect();
        } else {
            snap.per_core_percent = vec![0.0; cores.len()];
        }
        let mut mem = HashMap::new();
        for line in get("mem") {
            let mut it = line.split_whitespace();
            if let (Some(k), Some(Ok(v))) = (it.next(), it.next().map(str::parse::<u64>)) {
                mem.insert(k, v.saturating_mul(1024));
            }
        }
        snap.mem_total_bytes = *mem
            .get("MemTotal:")
            .ok_or("Missing remote memory counters")?;
        if snap.mem_total_bytes == 0 {
            return Err("Invalid remote memory counters".into());
        }
        snap.mem_used_bytes = snap
            .mem_total_bytes
            .saturating_sub(*mem.get("MemAvailable:").unwrap_or(&0));
        snap.swap_total_bytes = *mem.get("SwapTotal:").unwrap_or(&0);
        snap.swap_used_bytes = snap
            .swap_total_bytes
            .saturating_sub(*mem.get("SwapFree:").unwrap_or(&0));
        let (mut rx, mut tx) = (0u64, 0u64);
        for line in get("net") {
            if let Some((iface, rest)) = line.split_once(':') {
                if iface.trim() == "lo" {
                    continue;
                }
                let f: Vec<_> = rest.split_whitespace().collect();
                if f.len() >= 9 {
                    rx = rx.saturating_add(f[0].parse().unwrap_or(0));
                    tx = tx.saturating_add(f[8].parse().unwrap_or(0));
                }
            }
        }
        snap.rx_total_bytes = rx;
        snap.tx_total_bytes = tx;
        let blocks: HashSet<_> = get("blocks").iter().map(|s| s.trim()).collect();
        let (mut rd, mut wr) = (0u64, 0u64);
        for line in get("io") {
            let f: Vec<_> = line.split_whitespace().collect();
            if f.len() >= 10 && blocks.contains(f[2]) {
                rd = rd.saturating_add(f[5].parse::<u64>().unwrap_or(0).saturating_mul(512));
                wr = wr.saturating_add(f[9].parse::<u64>().unwrap_or(0).saturating_mul(512));
            }
        }
        let now = Instant::now();
        if let Some((at, prx, ptx, prd, pwr)) = self.previous_rates {
            let dt = now.duration_since(at).as_secs_f64().max(0.05);
            snap.rx_bytes_per_sec = rx.saturating_sub(prx) as f64 / dt;
            snap.tx_bytes_per_sec = tx.saturating_sub(ptx) as f64 / dt;
            snap.disk_read_bytes_per_sec = rd.saturating_sub(prd) as f64 / dt;
            snap.disk_write_bytes_per_sec = wr.saturating_sub(pwr) as f64 / dt;
        }
        for line in get("df").iter().skip(1).take(256) {
            let f: Vec<_> = line.split_whitespace().collect();
            if f.len() >= 6 && (f[5] == "/" || f[0].starts_with("/dev/")) {
                if let (Ok(t), Ok(u)) = (f[1].parse::<u64>(), f[2].parse::<u64>()) {
                    snap.disks.push(DiskMountStat {
                        mount: clean(f[5]),
                        total_bytes: t.saturating_mul(1024),
                        used_bytes: u.saturating_mul(1024),
                    });
                }
            }
        }
        let hz = get("hz")
            .first()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .ok_or("Missing remote clock rate")?;
        let page = get("pagesize")
            .first()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|v| *v > 0)
            .ok_or("Missing remote page size")?;
        let users: HashMap<u32, String> = get("ps")
            .iter()
            .filter_map(|line| {
                let mut it = line.split_whitespace();
                Some((it.next()?.parse().ok()?, clean(it.next()?)))
            })
            .collect();
        let elapsed = self
            .previous_rates
            .map(|(at, _, _, _, _)| now.duration_since(at).as_secs_f64().max(0.05));
        let mut next = HashMap::new();
        for line in get("pstat").iter().take(100_000) {
            let (Some(open), Some(close)) = (line.find('('), line.rfind(')')) else {
                continue;
            };
            if close <= open {
                continue;
            }
            let Ok(pid) = line[..open].trim().parse::<u32>() else {
                continue;
            };
            let f: Vec<_> = line[close + 1..].split_whitespace().collect();
            if f.len() < 22 {
                continue;
            }
            let (Ok(start), Ok(utime), Ok(stime), Ok(rss)) = (
                f[19].parse::<u64>(),
                f[11].parse::<u64>(),
                f[12].parse::<u64>(),
                f[21].parse::<u64>(),
            ) else {
                continue;
            };
            if pid == 0 || start == 0 {
                continue;
            }
            let ticks = utime.saturating_add(stime);
            let key = (pid, start);
            next.insert(key, ticks);
            snap.top_processes.push(ProcessEntry {
                pid,
                start_ticks: start,
                name: clean(&line[open + 1..close]),
                user: users.get(&pid).cloned().unwrap_or_else(|| "—".into()),
                state: f[0].chars().next().unwrap_or('?'),
                cpu_percent: process_cpu_percent(
                    self.previous_processes.get(&key).copied(),
                    ticks,
                    elapsed,
                    hz,
                ),
                rss_bytes: rss.saturating_mul(page),
            });
        }
        snap.process_count = snap.top_processes.len();
        crate::domain::sort_processes(&mut snap.top_processes);
        self.previous_cpu = Some(cpu);
        self.previous_cores = cores;
        self.previous_rates = Some((now, rx, tx, rd, wr));
        self.previous_processes = next;
        self.history.push_snapshot(&snap);
        self.latest = snap;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(start: u64, ticks: u64) -> String {
        // Fields after ')' are Linux stat fields 3 through 24.
        let stat = format!(
            "42 (name with ) parens) S 0 0 0 0 0 0 0 0 0 0 {ticks} 0 0 0 0 0 0 0 {start} 0 2"
        );
        format!(
            "@sys\nLinux\n6.1\nhost\n@uptime\n10.5 0\n@load\n0.2 0.3 0.4\n@cpu\ncpu 20 0 10 70\ncpu0 20 0 10 70\n@mem\nMemTotal: 100 kB\nMemAvailable: 40 kB\nSwapTotal: 10 kB\nSwapFree: 5 kB\n@net\neth0: 100 0 0 0 0 0 0 0 200 0\n@blocks\nsda\n@io\n8 0 sda 0 0 20 0 0 0 30 0\n@df\nFilesystem 1024-blocks Used Available Capacity Mounted\n/dev/sda 100 50 50 50% /\n@hz\n100\n@pagesize\n4096\n@ps\n42 alice\n@pstat\n{stat}\n@end\n"
        )
    }
    #[test]
    fn remote_parses_identity_metrics_and_rejects_incomplete() {
        let mut s = RemoteMonitorSampler::default();
        s.ingest(&sample(1000, 2)).unwrap();
        assert_eq!(s.latest.hostname, "host");
        assert_eq!(s.latest.mem_used_bytes, 60 * 1024);
        assert_eq!(s.latest.top_processes[0].pid, 42);
        assert_eq!(s.latest.top_processes[0].start_ticks, 1000);
        assert_eq!(s.latest.top_processes[0].name, "name with ) parens");
        assert_eq!(s.latest.top_processes[0].rss_bytes, 8192);
        assert_eq!(s.latest.top_processes[0].user, "alice");
        assert!(s.ingest(&sample(1000, 2).replace("@end\n", "")).is_err());
        assert!(
            s.ingest(&sample(1000, 2).replace("@end\n", "@cpu\n@end\n"))
                .is_err()
        );
        s.ingest(&sample(2000, 100)).unwrap();
        assert_eq!(s.latest.top_processes[0].cpu_percent, 0.0); // reused PID is a different process
    }
}
