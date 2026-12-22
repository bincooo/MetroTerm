//! Application event logging; terminal input/output and credentials are never logged here.
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Off,
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}
impl LogLevel {
    pub const ALL: [Self; 6] = [
        Self::Off,
        Self::Error,
        Self::Warn,
        Self::Info,
        Self::Debug,
        Self::Trace,
    ];
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Error => "Error",
            Self::Warn => "Warn",
            Self::Info => "Info",
            Self::Debug => "Debug",
            Self::Trace => "Trace",
        }
    }
    #[must_use]
    pub const fn allows(self, event: Self) -> bool {
        !matches!(self, Self::Off) && !matches!(event, Self::Off) && (event as u8) <= (self as u8)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    #[default]
    Text,
    Json,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogSettings {
    pub level: LogLevel,
    pub path: String,
    pub format: LogFormat,
    pub max_size_mb: u32,
    pub keep: u32,
}
impl Default for LogSettings {
    fn default() -> Self {
        Self {
            level: LogLevel::Info,
            path: String::new(),
            format: LogFormat::Text,
            max_size_mb: 10,
            keep: 3,
        }
    }
}
impl LogSettings {
    pub fn validate(&self) -> io::Result<()> {
        if self.max_size_mb > 1024 || self.keep > 20 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Log size must be 0-1024 MB and retained files 0-20",
            ));
        }
        if self.path.contains('\0') || self.path.contains('\n') || self.path.contains('\r') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Log path contains invalid characters",
            ));
        }
        Ok(())
    }
}

pub struct AppLogger {
    config_dir: PathBuf,
    pub settings: LogSettings,
}
impl AppLogger {
    /// Load existing settings. Invalid settings are reported instead of silently overwritten.
    pub fn load(config_dir: PathBuf) -> io::Result<Self> {
        let settings = match fs::read(config_dir.join("log-settings.json")) {
            Ok(bytes) => serde_json::from_slice::<LogSettings>(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => LogSettings::default(),
            Err(e) => return Err(e),
        };
        settings.validate()?;
        Ok(Self {
            config_dir,
            settings,
        })
    }
    /// Load settings, preferring an already-migrated `settings.json` `log` section
    /// over the legacy standalone `log-settings.json` file.
    pub fn load_preferred(config_dir: PathBuf, preferred: Option<LogSettings>) -> io::Result<Self> {
        let Some(settings) = preferred else {
            return Self::load(config_dir);
        };
        settings.validate()?;
        Ok(Self {
            config_dir,
            settings,
        })
    }
    #[must_use]
    pub fn default_for(config_dir: PathBuf) -> Self {
        Self {
            config_dir,
            settings: LogSettings::default(),
        }
    }
    #[must_use]
    pub fn default_log_path(&self) -> PathBuf {
        self.config_dir.join("logs/metroterm.log")
    }
    pub fn resolve_path(&self, settings: &LogSettings) -> io::Result<PathBuf> {
        settings.validate()?;
        let path = settings.path.trim();
        if path.is_empty() {
            return Ok(self.default_log_path());
        }
        let p = if path == "~" || path.starts_with("~/") {
            let home = std::env::var_os("HOME").ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Could not determine the user directory",
                )
            })?;
            PathBuf::from(home).join(path.strip_prefix("~/").unwrap_or(""))
        } else {
            PathBuf::from(path)
        };
        if !p.is_absolute() || p.file_name().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Log file must be an absolute file path",
            ));
        }
        Ok(p)
    }
    /// Build a log file path in a user-selected directory, retaining the draft filename.
    pub fn path_in_selected_directory(
        &self,
        settings: &LogSettings,
        directory: &Path,
    ) -> io::Result<String> {
        if !directory.is_absolute() || !directory.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Please choose a valid absolute directory",
            ));
        }
        let filename = Path::new(settings.path.trim())
            .file_name()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| std::ffi::OsStr::new("metroterm.log"));
        let path = directory.join(filename);
        path.to_str().map(str::to_owned).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Directory name cannot be represented as text",
            )
        })
    }
    /// Validate the destination before atomically replacing the on-disk settings.
    /// Validate the destination before atomically replacing the on-disk settings
    /// (legacy `log-settings.json`; apps that migrated to `settings.json` should
    /// use [`Self::configure_with`]).
    pub fn configure(&mut self, next: LogSettings) -> io::Result<()> {
        let dir = self.config_dir.clone();
        self.configure_with(next, move |settings| {
            Self::write_legacy_settings(&dir, settings)
        })
    }
    /// Validate the destination, create the log file, then persist through `persist`
    /// (the app writes the `settings.json` `log` section) and apply `next`.
    pub fn configure_with<F>(&mut self, mut next: LogSettings, persist: F) -> io::Result<()>
    where
        F: FnOnce(&LogSettings) -> io::Result<()>,
    {
        next.path = next.path.trim().to_owned();
        let path = self.resolve_path(&next)?;
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Log file path is invalid")
        })?;
        fs::create_dir_all(parent)?;
        let _ = open_append(&path)?;
        persist(&next)?;
        self.settings = next;
        Ok(())
    }
    fn write_legacy_settings(config_dir: &Path, next: &LogSettings) -> io::Result<()> {
        fs::create_dir_all(config_dir)?;
        let temp = config_dir.join(format!(".log-settings-{}.tmp", std::process::id()));
        let result: io::Result<()> = (|| {
            let mut f = create_private(&temp, true)?;
            serde_json::to_writer_pretty(&mut f, next).map_err(io::Error::other)?;
            f.write_all(b"\n")?;
            f.sync_all()?;
            fs::rename(&temp, config_dir.join("log-settings.json"))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }
    pub fn record(&self, level: LogLevel, target: &str, message: &str) -> io::Result<()> {
        if !self.settings.level.allows(level) {
            return Ok(());
        }
        let path = self.resolve_path(&self.settings)?;
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("invalid log path"))?;
        fs::create_dir_all(parent)?;
        let now = Local::now();
        let level_name = level.label().to_ascii_uppercase();
        let clean = |v: &str| v.replace('\r', "\\r").replace('\n', "\\n");
        let line = match self.settings.format {
            LogFormat::Text => format!(
                "{} {:5} [{}] {}\n",
                now.format("%Y-%m-%d %H:%M:%S%.3f"),
                level_name,
                clean(target),
                clean(message)
            ),
            LogFormat::Json => format!(
                "{}\n",
                serde_json::json!({"time": now.to_rfc3339(), "level": level_name, "target": target, "message": message})
            ),
        };
        let current = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let cap = u64::from(self.settings.max_size_mb) * 1024 * 1024;
        if cap > 0 && current > 0 && current.saturating_add(line.len() as u64) > cap {
            rotate(&path, self.settings.keep)?;
        }
        let mut file = open_append(&path)?;
        file.write_all(line.as_bytes())
    }
}
fn suffix(path: &Path, n: u32) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(format!(".{n}"));
    PathBuf::from(s)
}
fn rotate(path: &Path, keep: u32) -> io::Result<()> {
    if keep == 0 {
        let _ = create_private(path, true)?;
        return Ok(());
    }
    for n in (1..keep).rev() {
        let source = suffix(path, n);
        if source.exists() {
            fs::rename(source, suffix(path, n + 1))?;
        }
    }
    if path.exists() {
        fs::rename(path, suffix(path, 1))?;
    }
    Ok(())
}
fn open_append(path: &Path) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}
fn create_private(path: &Path, truncate: bool) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.create(true).write(true).truncate(truncate);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Install a best-effort panic report, independent of the configurable event logger.
///
/// Reports omit panic payloads, which can contain terminal data or credentials. Rust panics
/// are reported before unwinding or aborting; signals and process termination cannot generally
/// be reported here. The previous hook is retained for normal stderr diagnostics.
pub fn install_panic_reporter(config_dir: PathBuf) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RECORDING: AtomicBool = AtomicBool::new(false);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !RECORDING.swap(true, Ordering::AcqRel) {
            if let Err(error) = write_panic_report(&config_dir, info) {
                let _ = writeln!(
                    io::stderr().lock(),
                    "MetroTerm could not write its panic report: {error}"
                );
            }
            RECORDING.store(false, Ordering::Release);
        }
        previous(info);
    }));
}

fn write_panic_report(config_dir: &Path, info: &std::panic::PanicHookInfo<'_>) -> io::Result<()> {
    let dir = config_dir.join("logs");
    fs::create_dir_all(&dir)?;
    let path = dir.join("crash.log");
    // A small independent bound even if ordinary event logging is disabled or configured elsewhere.
    if fs::metadata(&path)
        .map(|m| m.len() >= 2 * 1024 * 1024)
        .unwrap_or(false)
    {
        rotate(&path, 3)?;
    }
    let mut file = open_append(&path)?;
    writeln!(
        file,
        "{} ERROR [panic] process={} thread={:?}",
        Local::now().to_rfc3339(),
        std::process::id(),
        std::thread::current().id()
    )?;
    if let Some(location) = info.location() {
        writeln!(
            file,
            "location: {}:{}:{}",
            location.file(),
            location.line(),
            location.column()
        )?;
    }
    writeln!(
        file,
        "panic payload omitted to protect terminal data and credentials"
    )?;
    writeln!(
        file,
        "backtrace:\n{}",
        std::backtrace::Backtrace::force_capture()
    )?;
    writeln!(file, "--- end panic report ---")?;
    file.sync_data()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "metroterm-log-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn panic_report_is_written_without_the_panic_payload() {
        const FLAG: &str = "METROTERM_PANIC_REPORT_TEST";
        if let Some(dir) = std::env::var_os(FLAG) {
            install_panic_reporter(PathBuf::from(dir));
            panic!("PRIVATE_PANIC_PAYLOAD_MUST_NOT_BE_LOGGED");
        }
        let dir = temp();
        let mut event_logger = AppLogger::load(dir.clone()).unwrap();
        event_logger
            .configure(LogSettings {
                level: LogLevel::Off,
                path: dir.join("elsewhere.log").display().to_string(),
                ..LogSettings::default()
            })
            .unwrap();
        let crash_path = dir.join("logs/crash.log");
        fs::create_dir_all(crash_path.parent().unwrap()).unwrap();
        fs::write(&crash_path, vec![b'x'; 2 * 1024 * 1024]).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::panic_report_is_written_without_the_panic_payload",
                "--nocapture",
            ])
            .env(FLAG, &dir)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let path = dir.join("logs/crash.log");
        let report = fs::read_to_string(&path).unwrap();
        assert_eq!(
            fs::metadata(dir.join("logs/crash.log.1")).unwrap().len(),
            2 * 1024 * 1024
        );
        assert!(report.contains("ERROR [panic]"));
        assert!(report.contains("location:"));
        assert!(report.contains("backtrace:"));
        assert!(report.contains("end panic report"));
        assert!(!report.contains("PRIVATE_PANIC_PAYLOAD_MUST_NOT_BE_LOGGED"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o077, 0);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn levels_formats_and_persistence() {
        let dir = temp();
        let mut log = AppLogger::load(dir.clone()).unwrap();
        let mut s = LogSettings {
            level: LogLevel::Warn,
            format: LogFormat::Json,
            ..LogSettings::default()
        };
        log.configure(s.clone()).unwrap();
        log.record(LogLevel::Info, "app", "no").unwrap();
        log.record(LogLevel::Error, "app", "err\nline").unwrap();
        let content = fs::read_to_string(log.default_log_path()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(content.trim()).unwrap();
        assert_eq!(parsed["message"], "err\nline");
        assert_eq!(parsed["level"], "ERROR");
        assert_eq!(AppLogger::load(dir.clone()).unwrap().settings, s);
        s.level = LogLevel::Off;
        log.configure(s).unwrap();
        log.record(LogLevel::Error, "app", "not logged").unwrap();
        assert_eq!(fs::read_to_string(log.default_log_path()).unwrap(), content);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn rotation_and_bad_path() {
        let dir = temp();
        let mut log = AppLogger::load(dir.clone()).unwrap();
        let s = LogSettings {
            max_size_mb: 1,
            keep: 2,
            ..Default::default()
        };
        log.configure(s.clone()).unwrap();
        fs::write(log.default_log_path(), vec![b'x'; 1024 * 1024]).unwrap();
        log.record(LogLevel::Info, "app", "first").unwrap();
        assert!(suffix(&log.default_log_path(), 1).exists());
        fs::write(log.default_log_path(), vec![b'y'; 1024 * 1024]).unwrap();
        log.record(LogLevel::Info, "app", "second").unwrap();
        assert!(suffix(&log.default_log_path(), 2).exists());
        let invalid = LogSettings {
            path: "relative.log".into(),
            ..s
        };
        assert!(log.configure(invalid).is_err());
        assert_eq!(log.settings.path, "");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn selected_directory_preserves_filename_or_uses_default() {
        let dir = temp();
        let log = AppLogger::default_for(dir.clone());
        let settings = LogSettings::default();
        assert_eq!(
            log.path_in_selected_directory(&settings, &dir).unwrap(),
            dir.join("metroterm.log").to_str().unwrap()
        );
        let custom = LogSettings {
            path: "/other/custom.log".into(),
            ..settings
        };
        assert_eq!(
            log.path_in_selected_directory(&custom, &dir).unwrap(),
            dir.join("custom.log").to_str().unwrap()
        );
        assert!(
            log.path_in_selected_directory(&custom, Path::new("relative"))
                .is_err()
        );
        assert!(
            log.path_in_selected_directory(&custom, &dir.join("missing"))
                .is_err()
        );
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn zero_size_and_zero_retention() {
        let dir = temp();
        let mut log = AppLogger::load(dir.clone()).unwrap();
        let p = log.default_log_path();
        log.configure(LogSettings {
            max_size_mb: 1,
            keep: 0,
            ..Default::default()
        })
        .unwrap();
        fs::write(&p, vec![b'x'; 1024 * 1024]).unwrap();
        log.record(LogLevel::Info, "app", "new").unwrap();
        assert!(!suffix(&p, 1).exists());
        assert!(fs::metadata(&p).unwrap().len() < 1000);
        log.configure(LogSettings {
            max_size_mb: 0,
            ..Default::default()
        })
        .unwrap();
        fs::write(&p, vec![b'x'; 1024 * 1024]).unwrap();
        log.record(LogLevel::Info, "app", "append").unwrap();
        assert!(fs::metadata(&p).unwrap().len() > 1024 * 1024);
        fs::remove_dir_all(dir).unwrap();
    }
}
