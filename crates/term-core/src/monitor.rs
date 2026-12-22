//! Bounded, cancellable telemetry over an existing SSH lease. No shell input is user-controlled.
use crate::SharedSshLease;
use async_channel::Receiver;
use russh::ChannelMsg;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::Semaphore;

const MAX_OUTPUT: usize = 2 * 1024 * 1024;
static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
// A fixed script on stdin avoids interpolating server- or user-provided text into a shell.
const SCRIPT: &str = r#"LC_ALL=C; export LC_ALL
printf '@sys\n'; uname -s; uname -r; hostname 2>/dev/null || uname -n
case "$(uname -s)" in
Linux)
printf '@uptime\n'; cat /proc/uptime
printf '@load\n'; cat /proc/loadavg
printf '@cpu\n'; grep '^cpu' /proc/stat
printf '@mem\n'; cat /proc/meminfo
printf '@net\n'; cat /proc/net/dev
printf '@blocks\n'; for f in /sys/block/*; do [ -e "$f/device" ] && printf '%s\n' "${f##*/}"; done
printf '@io\n'; cat /proc/diskstats
printf '@df\n'; df -kP 2>/dev/null
printf '@hz\n'; getconf CLK_TCK
printf '@pagesize\n'; getconf PAGESIZE
printf '@ps\n'; ps -eo pid=,user= 2>/dev/null
printf '@pstat\n'; cat /proc/[0-9]*/stat 2>/dev/null
;;
Darwin)
printf '@boot\n'; sysctl -n kern.boottime; date +%s
printf '@load\n'; sysctl -n vm.loadavg
printf '@ncpu\n'; sysctl -n hw.ncpu
printf '@memsize\n'; sysctl -n hw.memsize
printf '@vmstat\n'; vm_stat
printf '@swap\n'; sysctl -n vm.swapusage
printf '@netstat\n'; netstat -ibn
printf '@df\n'; df -kP 2>/dev/null
printf '@macps\n'; ps -A -o pid=,user=,%cpu=,rss=,comm= 2>/dev/null
;;
*) exit 7 ;;
esac
printf '@end\n'
"#;

// pidfd prevents PID-reuse between identity check and signal. Never fall back to kill(pid).
const ACTION_SCRIPT: &str = r#"import os, sys, signal, select, shlex
pid, expected, action = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
try:
    fd = os.pidfd_open(pid, 0)
    def alive():
        p = select.poll(); p.register(fd, select.POLLIN)
        return not p.poll(0)
    def verify():
        with open('/proc/%d/stat' % pid, 'r', encoding='utf-8', errors='strict') as f:
            stat = f.read(65536)
        end = stat.rfind(')')
        fields = stat[end+1:].split()
        if end < 0 or len(fields) < 20 or int(fields[19]) != expected or not alive():
            raise RuntimeError('process identity changed')
    verify()
    if action == 'command':
        with open('/proc/%d/cmdline' % pid, 'rb') as f: data = f.read(65537)
        if not data or len(data) > 65536: raise RuntimeError('command line unavailable or too large')
        verify()
        args = [x.decode('utf-8', 'strict') for x in (data[:-1] if data.endswith(b'\0') else data).split(b'\0')]
        print(shlex.join(args))
    elif action in ('term', 'kill'):
        signal.pidfd_send_signal(fd, signal.SIGTERM if action == 'term' else signal.SIGKILL)
        print('ok')
    else: raise RuntimeError('invalid action')
    os.close(fd)
except Exception as e:
    print('safe process action failed: ' + str(e), file=sys.stderr)
    sys.exit(1)
"#;

#[derive(Clone, Copy)]
pub enum RemoteProcessAction {
    Terminate,
    Kill,
    CopyCommand,
}

#[must_use]
pub fn process_action(
    lease: SharedSshLease,
    pid: u32,
    start_ticks: u64,
    action: RemoteProcessAction,
) -> MonitorRequest {
    let name = match action {
        RemoteProcessAction::Terminate => "term",
        RemoteProcessAction::Kill => "kill",
        RemoteProcessAction::CopyCommand => "command",
    };
    if pid == 0 || start_ticks == 0 {
        let (tx, result) = async_channel::bounded(1);
        let _ = tx.try_send(Err("Invalid remote process identity".into()));
        return MonitorRequest {
            result,
            cancel: Arc::new(AtomicBool::new(false)),
        };
    }
    spawn(
        lease,
        format!("python3 - {pid} {start_ticks} {name}"),
        ACTION_SCRIPT,
    )
}

pub struct MonitorRequest {
    pub result: Receiver<Result<String, String>>,
    cancel: Arc<AtomicBool>,
}
impl MonitorRequest {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}
impl Drop for MonitorRequest {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[must_use]
pub fn sample(lease: SharedSshLease) -> MonitorRequest {
    spawn(lease, "sh -s".into(), SCRIPT)
}
fn spawn(lease: SharedSshLease, command: String, script: &'static str) -> MonitorRequest {
    let (tx, result) = async_channel::bounded(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    match crate::ssh_pool::runtime() {
        Err(e) => {
            let _ = tx.try_send(Err(e.to_string()));
        }
        Ok(runtime) => {
            runtime.spawn(async move {
                let slots = SLOTS.get_or_init(|| Arc::new(Semaphore::new(4))).clone();
                let outcome = match slots.try_acquire_owned() {
                    Err(_) => Err("Too many remote monitor requests".to_owned()),
                    Ok(_permit) => tokio::time::timeout(
                        Duration::from_secs(12),
                        run(&lease, &flag, &command, script),
                    )
                    .await
                    .unwrap_or_else(|_| Err("Remote monitor timed out".into())),
                };
                let _ = tx.send(outcome).await;
            });
        }
    }
    MonitorRequest { result, cancel }
}

async fn run(
    lease: &SharedSshLease,
    cancel: &AtomicBool,
    command: &str,
    script: &str,
) -> Result<String, String> {
    let cancelled = || cancel.load(Ordering::Acquire) || !lease.is_current();
    if cancelled() {
        return Err("Remote monitor cancelled or SSH disconnected".into());
    }
    let mut channel = lease.open_session().await.map_err(|e| e.to_string())?;
    if cancelled() {
        return Err("Remote monitor cancelled or SSH disconnected".into());
    }
    channel
        .exec(true, command)
        .await
        .map_err(|e| e.to_string())?;
    if cancelled() {
        return Err("Remote monitor cancelled or SSH disconnected".into());
    }
    channel
        .data(script.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    channel.eof().await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut status = None;
    let mut stderr = Vec::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            _ = tick.tick() => if cancelled() {
                let _ = tokio::time::timeout(Duration::from_millis(200), channel.close()).await;
                return Err("Remote monitor cancelled or SSH disconnected".into());
            },
            msg = channel.wait() => match msg {
                Some(ChannelMsg::Data { data }) => {
                    if out.len().saturating_add(data.len()) > MAX_OUTPUT {
                        let _ = channel.close().await;
                        return Err("Remote monitor output exceeds 2 MiB".into());
                    }
                    out.extend_from_slice(&data);
                }
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    if stderr.len().saturating_add(data.len()) <= 4096 { stderr.extend_from_slice(&data); }
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => status=Some(exit_status),
                Some(ChannelMsg::Close) | None => break,
                _ => {}
            }
        }
    }
    if cancelled() {
        return Err("Remote monitor cancelled or SSH disconnected".into());
    }
    if status != Some(0) {
        let detail = String::from_utf8_lossy(&stderr)
            .chars()
            .filter(|c| !c.is_control())
            .take(400)
            .collect::<String>();
        return Err(format!(
            "Remote operation failed (exit status {status:?}): {detail}"
        ));
    }
    String::from_utf8(out).map_err(|_| "Remote monitor output is not UTF-8".into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::SCRIPT;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    #[test]
    fn fixed_script_collects_the_darwin_protocol_without_unsafe_actions() {
        let dir = tempfile::tempdir().unwrap();
        let fixtures = [
            (
                "uname",
                "if [ \"$1\" = -s ]; then echo Darwin; else echo 23.0; fi",
            ),
            ("hostname", "echo fixture-mac"),
            (
                "sysctl",
                "case \"$2\" in kern.boottime) echo '{ sec = 100, usec = 0 }';; vm.loadavg) echo '{ 1.0 2.0 3.0 }';; hw.ncpu) echo 4;; hw.memsize) echo 1000000;; vm.swapusage) echo 'total = 2M used = 1M';; *) exit 1;; esac",
            ),
            ("date", "echo 200"),
            (
                "vm_stat",
                "echo 'Mach Virtual Memory Statistics: (page size of 4096 bytes)'; echo 'Anonymous pages: 100.'; echo 'Pages wired down: 20.'; echo 'Pages occupied by compressor: 10.'",
            ),
            (
                "netstat",
                "echo 'Name Mtu Network Address Ipkts Ierrs Ibytes Opkts Oerrs Obytes Coll'; echo 'en0 1500 <Link#4> addr 10 0 123 12 0 456 0'",
            ),
            (
                "df",
                "echo 'Filesystem 1024-blocks Used Available Capacity Mounted'; echo '/dev/disk 1000 200 800 20% /'",
            ),
            ("ps", "echo '42 alice 50.0 4 /usr/bin/Example'"),
        ];
        for (name, body) in fixtures {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut child = Command::new("/bin/sh")
            .arg("-s")
            .env("PATH", dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(SCRIPT.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let mut sampler = term_monitor::remote_domain::RemoteMonitorSampler::default();
        sampler
            .ingest(std::str::from_utf8(&output.stdout).unwrap())
            .unwrap();
        assert_eq!(sampler.latest.hostname, "fixture-mac");
        assert_eq!(sampler.latest.cpu_core_count, 4);
        assert!(!sampler.latest.process_actions_available);
    }
}
