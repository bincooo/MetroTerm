//! Read-only macOS remote sampling. A PID alone is never used for destructive actions.
use super::*;

type Sections<'a> = HashMap<&'a str, Vec<&'a str>>;
fn first<'a>(sections: &'a Sections<'a>, key: &str) -> &'a str {
    sections
        .get(key)
        .and_then(|s| s.first())
        .copied()
        .unwrap_or("")
        .trim()
}
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(256).collect()
}
fn numbers(s: &str) -> Vec<f64> {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter_map(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .collect()
}
fn size(s: &str) -> Option<u64> {
    let s = s.trim();
    let n = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let value = s[..n].parse::<f64>().ok()?;
    let factor = match s[n..].chars().next().unwrap_or('B').to_ascii_uppercase() {
        'B' => 1.0,
        'K' => 1024.0,
        'M' => 1048576.0,
        'G' => 1073741824.0,
        'T' => 1099511627776.0,
        _ => return None,
    };
    let bytes = value * factor;
    if !bytes.is_finite() || bytes < 0.0 {
        return None;
    }
    Some(bytes as u64)
}
impl RemoteMonitorSampler {
    pub(super) fn ingest_darwin(&mut self, sections: &Sections<'_>) -> Result<(), String> {
        let sys = sections.get("sys").ok_or("Missing system section")?;
        let mem = first(sections, "memsize")
            .parse::<u64>()
            .map_err(|_| "Missing macOS memory size")?;
        let count = first(sections, "ncpu")
            .parse::<usize>()
            .ok()
            .filter(|n| *n > 0 && *n <= 65_536)
            .ok_or("Missing macOS CPU count")?;
        let vm = sections
            .get("vmstat")
            .ok_or("Missing macOS memory counters")?;
        let page = vm
            .first()
            .and_then(|s| numbers(s).first().copied())
            .filter(|n| *n > 0.0 && *n <= 1_048_576.0)
            .ok_or("Missing macOS page size")? as u64;
        if mem == 0 {
            return Err("Invalid macOS memory size".into());
        }
        if !vm.iter().any(|line| line.starts_with("Anonymous pages"))
            || !vm.iter().any(|line| line.starts_with("Pages wired down"))
        {
            return Err("Missing macOS memory usage counters".into());
        }
        let pages = |prefix: &str| {
            vm.iter()
                .find(|s| s.starts_with(prefix))
                .and_then(|s| numbers(s).last().copied())
                .unwrap_or(0.0) as u64
        };
        let used = pages("Anonymous pages")
            .saturating_sub(pages("Pages purgeable"))
            .saturating_add(pages("Pages wired down"))
            .saturating_add(pages("Pages occupied by compressor"))
            .saturating_mul(page)
            .min(mem);
        let mut snap = MonitorSnapshot {
            hostname: clean(sys[2]),
            kernel: format!("Darwin {}", clean(sys[1])),
            mem_total_bytes: mem,
            mem_used_bytes: used,
            load_avg_available: true,
            cpu_estimated: true,
            cpu_core_count: count,
            ..Default::default()
        };
        if let Some(lines) = sections.get("boot") {
            let boot = lines
                .first()
                .and_then(|l| l.split_once("sec ="))
                .and_then(|(_, v)| numbers(v).first().copied())
                .unwrap_or(0.0);
            let now = lines
                .get(1)
                .and_then(|l| l.trim().parse::<f64>().ok())
                .unwrap_or(0.0);
            if now >= boot {
                snap.uptime_secs = (now - boot) as u64;
            }
        }
        for (dst, n) in snap
            .load_avg
            .iter_mut()
            .zip(numbers(first(sections, "load")))
        {
            *dst = n.min(f32::MAX as f64) as f32;
        }
        let swap = first(sections, "swap");
        let fields: Vec<_> = swap.split_whitespace().collect();
        let mut swap_fields = 0;
        for window in fields.windows(3) {
            if window[1] == "=" {
                if window[0] == "total" {
                    if let Some(value) = size(window[2]) {
                        snap.swap_total_bytes = value;
                        swap_fields |= 1;
                    }
                } else if window[0] == "used" {
                    if let Some(value) = size(window[2]) {
                        snap.swap_used_bytes = value;
                        swap_fields |= 2;
                    }
                }
            }
        }
        snap.swap_available = swap_fields == 3;
        let mut seen = HashSet::new();
        let (mut rx, mut tx) = (0u64, 0u64);
        for line in sections.get("netstat").into_iter().flatten() {
            let f: Vec<_> = line.split_whitespace().collect();
            let n = f.len();
            if n >= 10 && f[2].starts_with("<Link") && !f[0].starts_with("lo") && seen.insert(f[0])
            {
                rx = rx.saturating_add(f[n - 5].parse().unwrap_or(0));
                tx = tx.saturating_add(f[n - 2].parse().unwrap_or(0));
            }
        }
        snap.rx_total_bytes = rx;
        snap.tx_total_bytes = tx;
        let now = Instant::now();
        if let Some((at, prx, ptx, _, _)) = self.previous_rates {
            let seconds = now.duration_since(at).as_secs_f64().max(0.05);
            snap.rx_bytes_per_sec = rx.saturating_sub(prx) as f64 / seconds;
            snap.tx_bytes_per_sec = tx.saturating_sub(ptx) as f64 / seconds;
        }
        for line in sections.get("df").into_iter().flatten().skip(1).take(256) {
            let f: Vec<_> = line.split_whitespace().collect();
            if f.len() >= 6 && (f[0].starts_with("/dev/") || f[5] == "/") {
                if let (Ok(total), Ok(used)) = (f[1].parse::<u64>(), f[2].parse::<u64>()) {
                    snap.disks.push(DiskMountStat {
                        mount: clean(&f[5..].join(" ")),
                        total_bytes: total.saturating_mul(1024),
                        used_bytes: used.saturating_mul(1024),
                    });
                }
            }
        }
        for line in sections.get("macps").into_iter().flatten().take(100_000) {
            let mut f = line.split_whitespace();
            let (Some(pid), Some(user), Some(cpu), Some(rss)) =
                (f.next(), f.next(), f.next(), f.next())
            else {
                continue;
            };
            let (Ok(pid), Ok(cpu), Ok(rss)) =
                (pid.parse::<u32>(), cpu.parse::<f32>(), rss.parse::<u64>())
            else {
                continue;
            };
            if pid == 0 || !cpu.is_finite() || cpu < 0.0 {
                continue;
            }
            let name = f.collect::<Vec<_>>().join(" ");
            let name = name.rsplit('/').next().unwrap_or(&name);
            snap.top_processes.push(ProcessEntry {
                pid,
                start_ticks: 0,
                name: clean(name),
                user: clean(user),
                state: '?',
                cpu_percent: cpu,
                rss_bytes: rss.saturating_mul(1024),
            });
        }
        if !sections.contains_key("macps") {
            return Err("Missing macOS process list".into());
        }
        if snap.top_processes.is_empty() {
            return Err("No readable macOS processes".into());
        }
        snap.process_count = snap.top_processes.len();
        snap.cpu_percent = (snap
            .top_processes
            .iter()
            .map(|p| p.cpu_percent as f64)
            .sum::<f64>()
            / count as f64)
            .clamp(0.0, 100.0) as f32;
        crate::domain::sort_processes(&mut snap.top_processes);
        self.previous_rates = Some((now, rx, tx, 0, 0));
        self.previous_cpu = None;
        self.previous_cores.clear();
        self.previous_processes.clear();
        self.history.push_snapshot(&snap);
        self.latest = snap;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn darwin_sample_is_read_only_and_metrics_are_bounded() {
        let text = "@sys\nDarwin\n23.1\nmac-host\n@boot\n{ sec = 100, usec = 0 }\n200\n@load\n{ 1.25 2.00 3.50 }\n@ncpu\n4\n@memsize\n1000000\n@vmstat\nMach Virtual Memory Statistics: (page size of 4096 bytes)\nAnonymous pages: 100.\nPages wired down: 20.\nPages occupied by compressor: 10.\nPages purgeable: 5.\n@swap\ntotal = 2.00M  used = 1.00M\n@netstat\nName Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes Coll\nen0 1500 <Link#4> 00:00 10 0 123 12 0 456 0\n@df\nFilesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk 1000 200 800 20% /My Disk\n@macps\n42 alice 50.0 4 /usr/bin/Example App\n@end\n";
        let mut s = RemoteMonitorSampler::default();
        s.ingest(text).unwrap();
        let x = &s.latest;
        assert_eq!(x.hostname, "mac-host");
        assert_eq!(x.uptime_secs, 100);
        assert_eq!(x.mem_used_bytes, 125 * 4096);
        assert_eq!(x.swap_total_bytes, 2 * 1048576);
        assert_eq!(x.cpu_percent, 12.5);
        assert_eq!(x.cpu_core_count, 4);
        assert!(x.cpu_estimated && !x.process_actions_available && !x.disk_io_available);
        assert_eq!(x.rx_total_bytes, 123);
        assert_eq!(x.tx_total_bytes, 456);
        assert_eq!(x.disks[0].mount, "/My Disk");
        assert_eq!(x.top_processes[0].name, "Example App");
        assert!(s.ingest(&text.replace("@macps", "@bogus")).is_err());
    }
}
