//! Batch Command Sender (`footer panel`) domain logic.
//!
//! Reference: `MetroTerm/src/components/sender/SenderPanel.tsx`
//! Supports:
//! - Granularity: `Line` (each line + `\r`) or `Char` (character-by-character pacing, min `20ms`)
//! - Repeat count (`1..=9999`) & configurable interval
//! - Broadcast targets: `Current` active tab, `Select` checked tabs, or `All` open tabs
//! - Safe shell path quoting for drag-and-drop / Filer path insertion

use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use thiserror::Error;

pub const CHAR_INTERVAL_MIN_MS: u64 = 20;
/// Limits keep a repeated or character-paced plan from exhausting memory.
pub const MAX_SENDER_BUFFER_BYTES: usize = 1024 * 1024;
pub const MAX_SENDER_CHUNKS: usize = 100_000;
pub const MAX_SENDER_TOTAL_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SENDER_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SendGranularity {
    #[default]
    Line,
    Char,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SenderTargetMode {
    #[default]
    Current,
    Select,
    All,
}

impl SenderTargetMode {
    pub const ALL: [Self; 3] = [Self::Current, Self::Select, Self::All];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Current => "Current Session",
            Self::Select => "Select Sessions",
            Self::All => "All Open Sessions",
        }
    }

    #[must_use]
    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Current => "当前会话",
            Self::Select => "选择会话",
            Self::All => "所有会话",
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Current => Self::All,
            Self::All => Self::Select,
            Self::Select => Self::Current,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SenderError {
    #[error("Sender buffer is empty")]
    EmptyPayload,
    #[error("No target terminal sessions selected")]
    NoTargetSessions,
    #[error("Sender plan is too large; reduce the text or repeat count")]
    PlanTooLarge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledChunk {
    pub delay_ms: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendPlan {
    pub target_tab_ids: Vec<String>,
    pub chunks: Vec<ScheduledChunk>,
    pub total_bytes_per_target: usize,
    pub summary: String,
}

/// Stateful model for the Footer Sender panel spanning the Middle + Right columns.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SenderPanelState {
    pub buffer: String,
    pub granularity: SendGranularity,
    pub repeat_count: u32,
    pub line_interval_ms: u64,
    pub char_interval_ms: u64,
    pub target_mode: SenderTargetMode,
    pub selected_tab_ids: Vec<String>,
    pub is_running: bool,
    #[serde(skip)]
    run_token: Option<Arc<AtomicBool>>,
}

impl Default for SenderPanelState {
    fn default() -> Self {
        Self {
            buffer: String::new(),
            granularity: SendGranularity::Line,
            repeat_count: 1,
            line_interval_ms: 1000,
            char_interval_ms: 50,
            target_mode: SenderTargetMode::Current,
            selected_tab_ids: Vec::new(),
            is_running: false,
            run_token: None,
        }
    }
}

impl SenderPanelState {
    /// Starting again cancels the previous schedule without affecting a new run.
    pub fn start_run(&mut self) -> Arc<AtomicBool> {
        self.stop_run();
        let token = Arc::new(AtomicBool::new(true));
        self.run_token = Some(token.clone());
        self.is_running = true;
        token
    }

    pub fn stop_run(&mut self) {
        if let Some(token) = self.run_token.take() {
            token.store(false, Ordering::Release);
        }
        self.is_running = false;
    }

    #[must_use]
    pub fn owns_run(&self, token: &Arc<AtomicBool>) -> bool {
        self.is_running
            && token.load(Ordering::Acquire)
            && self
                .run_token
                .as_ref()
                .is_some_and(|own| Arc::ptr_eq(own, token))
    }

    pub fn finish_run(&mut self, token: &Arc<AtomicBool>) -> bool {
        if !self.owns_run(token) {
            return false;
        }
        self.stop_run();
        true
    }

    pub const REPEAT_MIN: u32 = 1;
    pub const REPEAT_MAX: u32 = 9999;
    /// Bounds of the editable Sender interval controls (the scheduler also accepts
    /// smaller programmatic intervals for existing internal callers).
    pub const LINE_INTERVAL_MIN_MS: u64 = 1_000;
    pub const CHAR_INPUT_INTERVAL_MIN_MS: u64 = 50;
    pub const LINE_INTERVAL_MAX_MS: u64 = 3_600_000;
    pub const CHAR_INTERVAL_MAX_MS: u64 = 60_000;

    pub fn step_repeat(&mut self, delta: i32) {
        let next = (self.repeat_count as i64 + i64::from(delta))
            .clamp(Self::REPEAT_MIN as i64, Self::REPEAT_MAX as i64);
        self.repeat_count = next as u32;
    }

    #[must_use]
    pub const fn is_repeat_at_min(&self) -> bool {
        self.repeat_count <= Self::REPEAT_MIN
    }

    #[must_use]
    pub const fn is_repeat_at_max(&self) -> bool {
        self.repeat_count >= Self::REPEAT_MAX
    }

    #[must_use]
    pub fn interval_value_and_unit(&self) -> (String, &'static str) {
        match self.granularity {
            SendGranularity::Line => {
                let secs = (self.line_interval_ms as f64) / 1000.0;
                (format!("{secs:.2}"), "s")
            }
            SendGranularity::Char => (self.char_interval_ms.to_string(), "ms"),
        }
    }

    #[must_use]
    pub const fn is_interval_at_min(&self) -> bool {
        match self.granularity {
            SendGranularity::Line => self.line_interval_ms <= Self::LINE_INTERVAL_MIN_MS,
            SendGranularity::Char => self.char_interval_ms <= Self::CHAR_INPUT_INTERVAL_MIN_MS,
        }
    }

    #[must_use]
    pub const fn is_interval_at_max(&self) -> bool {
        match self.granularity {
            SendGranularity::Line => self.line_interval_ms >= Self::LINE_INTERVAL_MAX_MS,
            SendGranularity::Char => self.char_interval_ms >= Self::CHAR_INTERVAL_MAX_MS,
        }
    }

    #[must_use]
    pub fn interval_label(&self) -> String {
        match self.granularity {
            SendGranularity::Line => {
                let secs = (self.line_interval_ms as f64) / 1000.0;
                format!("{secs:.2} s")
            }
            SendGranularity::Char => format!("{} ms", self.char_interval_ms),
        }
    }

    pub fn step_interval(&mut self, delta: i32) {
        match self.granularity {
            SendGranularity::Line => {
                let next = (self.line_interval_ms.min(Self::LINE_INTERVAL_MAX_MS) as i64
                    + i64::from(delta) * 100)
                    .clamp(
                        Self::LINE_INTERVAL_MIN_MS as i64,
                        Self::LINE_INTERVAL_MAX_MS as i64,
                    );
                self.line_interval_ms = next as u64;
            }
            SendGranularity::Char => {
                let next = (self.char_interval_ms.min(Self::CHAR_INTERVAL_MAX_MS) as i64
                    + i64::from(delta) * 10)
                    .clamp(
                        Self::CHAR_INPUT_INTERVAL_MIN_MS as i64,
                        Self::CHAR_INTERVAL_MAX_MS as i64,
                    );
                self.char_interval_ms = next as u64;
            }
        }
    }

    /// Commit a value entered into the interval field, in seconds for lines or
    /// milliseconds for characters. Invalid values leave the current value intact.
    pub fn set_interval_input(&mut self, value: f64) {
        if !value.is_finite() || value < 0.0 {
            return;
        }
        match self.granularity {
            SendGranularity::Line => {
                self.line_interval_ms = ((value * 100.0).round() * 10.0).clamp(
                    Self::LINE_INTERVAL_MIN_MS as f64,
                    Self::LINE_INTERVAL_MAX_MS as f64,
                ) as u64;
            }
            SendGranularity::Char => {
                self.char_interval_ms = value.floor().clamp(
                    Self::CHAR_INPUT_INTERVAL_MIN_MS as f64,
                    Self::CHAR_INTERVAL_MAX_MS as f64,
                ) as u64;
            }
        }
    }

    /// Appends selected text or a quick command into the Sender buffer (`Send Selection to Sender`).
    pub fn append_line(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if !self.buffer.is_empty() && !self.buffer.ends_with('\n') {
            self.buffer.push('\n');
        }
        self.buffer.push_str(text);
    }

    pub fn toggle_selected_tab(&mut self, tab_id: &str) {
        if let Some(pos) = self.selected_tab_ids.iter().position(|id| id == tab_id) {
            self.selected_tab_ids.remove(pos);
        } else {
            self.selected_tab_ids.push(tab_id.to_owned());
        }
    }

    #[must_use]
    pub fn line_count(&self) -> usize {
        self.buffer.split('\n').count().max(1)
    }

    /// Compiles the current Sender buffer and controls into an executable `SendPlan`.
    pub fn build_plan(
        &self,
        active_tab_id: Option<&str>,
        open_tab_ids: &[String],
    ) -> Result<SendPlan, SenderError> {
        if self.buffer.is_empty() {
            return Err(SenderError::EmptyPayload);
        }
        if self.buffer.len() > MAX_SENDER_BUFFER_BYTES {
            return Err(SenderError::PlanTooLarge);
        }

        let targets: Vec<String> = match self.target_mode {
            SenderTargetMode::Current => active_tab_id
                .filter(|id| open_tab_ids.iter().any(|open| open == id))
                .map(|s| vec![s.to_owned()])
                .unwrap_or_default(),
            SenderTargetMode::Select => self
                .selected_tab_ids
                .iter()
                .filter(|id| open_tab_ids.contains(id))
                .cloned()
                .collect(),
            SenderTargetMode::All => open_tab_ids.to_vec(),
        };

        if targets.is_empty() {
            return Err(SenderError::NoTargetSessions);
        }
        let mut seen = std::collections::HashSet::new();
        let targets: Vec<String> = targets
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .collect();

        let normalized = self.buffer.replace("\r\n", "\r").replace('\n', "\r");
        let rounds = self.repeat_count.clamp(1, 9999) as usize;
        let units = match self.granularity {
            SendGranularity::Char => normalized.chars().count(),
            SendGranularity::Line => {
                normalized.split('\r').count() - usize::from(normalized.ends_with('\r'))
            }
        };
        if units
            .checked_mul(rounds)
            .is_none_or(|n| n > MAX_SENDER_CHUNKS)
        {
            return Err(SenderError::PlanTooLarge);
        }
        let raw_units: Vec<Vec<u8>> = match self.granularity {
            SendGranularity::Char => normalized
                .chars()
                .map(|c| c.to_string().into_bytes())
                .collect(),
            SendGranularity::Line => {
                let mut lines: Vec<&str> = normalized.split('\r').collect();
                if lines.last() == Some(&"") {
                    lines.pop();
                }
                lines
                    .into_iter()
                    .map(|line| format!("{line}\r").into_bytes())
                    .collect()
            }
        };

        if raw_units.is_empty() {
            return Err(SenderError::EmptyPayload);
        }

        if raw_units
            .iter()
            .any(|unit| unit.len() > MAX_SENDER_CHUNK_BYTES)
            || raw_units
                .iter()
                .map(Vec::len)
                .sum::<usize>()
                .checked_mul(rounds)
                .is_none_or(|n| n > MAX_SENDER_TOTAL_BYTES)
        {
            return Err(SenderError::PlanTooLarge);
        }
        let char_gap = self
            .char_interval_ms
            .clamp(CHAR_INTERVAL_MIN_MS, Self::CHAR_INTERVAL_MAX_MS);
        let line_interval = self.line_interval_ms.min(Self::LINE_INTERVAL_MAX_MS);
        let mut chunks = Vec::with_capacity(rounds * raw_units.len());
        let mut total_bytes_per_target = 0usize;

        for round in 0..rounds {
            for (idx, payload) in raw_units.iter().enumerate() {
                let delay_ms = match self.granularity {
                    SendGranularity::Char => ((round * raw_units.len() + idx) as u64) * char_gap,
                    SendGranularity::Line => (round as u64) * line_interval + (idx as u64) * 20,
                };
                total_bytes_per_target += payload.len();
                chunks.push(ScheduledChunk {
                    delay_ms,
                    bytes: payload.clone(),
                });
            }
        }

        // Line rounds can overlap when the repeat interval is shorter than the line gaps.
        // Match the upstream timer ordering, preserving insertion order for equal deadlines.
        chunks.sort_by_key(|chunk| chunk.delay_ms);
        let summary = format!(
            "Sent {} B ×{} to {} terminal(s)",
            total_bytes_per_target / rounds,
            rounds,
            targets.len()
        );

        Ok(SendPlan {
            target_tab_ids: targets,
            chunks,
            total_bytes_per_target,
            summary,
        })
    }
}

/// POSIX / Windows shell path quoting matching `MetroTerm/src/lib/ui/fileDrop.ts`.
#[must_use]
pub fn shell_quote_path(path: &str, windows_target: bool) -> String {
    if path.is_empty() {
        return "''".to_owned();
    }
    let safe = path.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '/' | '.' | '_' | '-' | ':')
            || windows_target && c == '\\'
    });
    if safe {
        return path.to_owned();
    }
    if windows_target {
        format!("\"{}\"", path.replace('"', "\"\""))
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_line_and_char_dispatch_schedules_accurately() {
        let mut sender = SenderPanelState {
            buffer: "echo one\necho two\n".into(),
            granularity: SendGranularity::Line,
            repeat_count: 2,
            line_interval_ms: 1000,
            char_interval_ms: 10,
            target_mode: SenderTargetMode::All,
            selected_tab_ids: vec![],
            is_running: false,
            run_token: None,
        };
        let open = vec!["tab-1".to_owned(), "tab-2".to_owned()];
        let plan = sender.build_plan(Some("tab-1"), &open).expect("plan");
        assert_eq!(plan.target_tab_ids.len(), 2);
        assert_eq!(plan.chunks.len(), 4);
        assert_eq!(plan.chunks[0].bytes, b"echo one\r");
        assert_eq!(plan.chunks[1].delay_ms, 20);
        assert_eq!(plan.chunks[2].delay_ms, 1000);

        sender.granularity = SendGranularity::Char;
        sender.buffer = "ab".into();
        sender.repeat_count = 1;
        let char_plan = sender.build_plan(Some("tab-1"), &open).expect("char plan");
        assert_eq!(char_plan.chunks.len(), 2);
        // Enforces CHAR_INTERVAL_MIN_MS = 20ms
        assert_eq!(char_plan.chunks[1].delay_ms, 20);
    }

    #[test]
    fn interval_controls_enforce_mode_specific_minima() {
        let mut sender = SenderPanelState::default();
        assert_eq!(sender.interval_value_and_unit(), ("1.00".into(), "s"));
        assert!(sender.is_interval_at_min());
        sender.step_interval(-1);
        assert_eq!(sender.line_interval_ms, 1_000);
        sender.set_interval_input(0.25);
        assert_eq!(sender.line_interval_ms, 1_000);
        sender.step_interval(1);
        assert_eq!(sender.line_interval_ms, 1_100);
        sender.set_interval_input(2.345);
        assert_eq!(sender.line_interval_ms, 2_350);
        sender.set_interval_input(f64::NAN);
        assert_eq!(sender.line_interval_ms, 2_350);
        sender.granularity = SendGranularity::Char;
        assert_eq!(sender.interval_value_and_unit(), ("50".into(), "ms"));
        assert!(sender.is_interval_at_min());
        sender.step_interval(-1);
        sender.set_interval_input(0.0);
        assert_eq!(sender.char_interval_ms, 50);
        sender.step_interval(1);
        assert_eq!(sender.char_interval_ms, 60);
        sender.set_interval_input(100.9);
        assert_eq!(sender.char_interval_ms, 100);
        sender.set_interval_input(100_000.0);
        assert_eq!(
            sender.char_interval_ms,
            SenderPanelState::CHAR_INTERVAL_MAX_MS
        );
    }

    #[test]
    fn restarting_sender_cancels_only_the_prior_run() {
        let mut sender = SenderPanelState::default();
        let first = sender.start_run();
        let second = sender.start_run();
        assert!(!sender.owns_run(&first));
        assert!(!sender.finish_run(&first));
        assert!(sender.owns_run(&second));
        sender.stop_run();
        assert!(!second.load(Ordering::Acquire));
    }

    #[test]
    fn schedules_overlapping_rounds_in_deadline_order_and_rejects_unbounded_plans() {
        let mut sender = SenderPanelState {
            buffer: "a\nb\nc".into(),
            repeat_count: 2,
            line_interval_ms: 0,
            ..Default::default()
        };
        let ids = vec!["a".to_owned()];
        let plan = sender.build_plan(Some("a"), &ids).unwrap();
        assert_eq!(
            plan.chunks.iter().map(|c| c.delay_ms).collect::<Vec<_>>(),
            vec![0, 0, 20, 20, 40, 40]
        );
        assert!(matches!(
            sender.build_plan(Some("stale"), &ids),
            Err(SenderError::NoTargetSessions)
        ));
        sender.granularity = SendGranularity::Char;
        sender.buffer = "x".repeat(100_001);
        assert!(matches!(
            sender.build_plan(Some("a"), &ids),
            Err(SenderError::PlanTooLarge)
        ));
        sender.granularity = SendGranularity::Line;
        sender.repeat_count = 1;
        sender.buffer = "x".repeat(MAX_SENDER_CHUNK_BYTES);
        assert!(matches!(
            sender.build_plan(Some("a"), &ids),
            Err(SenderError::PlanTooLarge)
        ));
        sender.buffer = "x".into();
        sender.granularity = SendGranularity::Char;
        sender.repeat_count = 2;
        sender.char_interval_ms = u64::MAX;
        let plan = sender.build_plan(Some("a"), &ids).unwrap();
        assert_eq!(
            plan.chunks[1].delay_ms,
            SenderPanelState::CHAR_INTERVAL_MAX_MS
        );
    }

    #[test]
    fn quotes_paths_with_spaces_safely() {
        assert_eq!(
            shell_quote_path("/tmp/my file.txt", false),
            "'/tmp/my file.txt'"
        );
        assert_eq!(shell_quote_path("/usr/bin/env", false), "/usr/bin/env");
        assert_eq!(shell_quote_path(r"/tmp/a\b", false), r"'/tmp/a\b'");
        assert_eq!(shell_quote_path("/tmp/it's", false), "'/tmp/it'\\''s'");
    }
}
