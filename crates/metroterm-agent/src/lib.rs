//! Agent rules adapted from MetroTerm (Apache-2.0), commit 06454921c2efa7c8eb786ff3ff18de32e38d7d5b.
//! Output is held only in the bounded visible screen model, never logged or retained as raw history.
mod catalog;
mod manifest;
mod process;
#[cfg(test)]
mod tests;
mod watch;
use catalog::*;
use manifest::{Detection, Gate, GateFile, Input, Manifest, Region, State};
use process::Foreground;
pub use process::Probe;
use serde::Deserialize;
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};
use watch::*;
/// A known agent CLI: manifest id, display name, bundled manifest, process names.
pub(crate) struct AgentInfo {
    pub id: &'static str,
    pub name: &'static str,
    file: &'static str,
    manifest: &'static str,
    /// Executable names besides `id` (aliases).
    pub processes: &'static [&'static str],
}

macro_rules! agent {
    ($id:literal, $name:literal, $file:literal, [$($process:literal),*]) => {
        AgentInfo {
            id: $id,
            name: $name,
            file: $file,
            manifest: include_str!(concat!("manifests/", $file)),
            processes: &[$($process),*],
        }
    };
}

pub(crate) static AGENTS: &[AgentInfo] = &[
    agent!("claude", "Claude Code", "claude.toml", ["claude-code"]),
    agent!("codex", "Codex", "codex.toml", []),
    agent!(
        "opencode",
        "opencode",
        "opencode.toml",
        ["opencode2", "open-code", "opencode-ai"]
    ),
    agent!("gemini", "Gemini CLI", "gemini.toml", ["gemini-cli"]),
    agent!(
        "copilot",
        "Copilot CLI",
        "github-copilot.toml",
        ["github-copilot", "ghcs"]
    ),
    agent!("cursor", "Cursor Agent", "cursor.toml", ["cursor-agent"]),
    agent!("qwen", "Qwen Code", "qwen.toml", ["qwen-code"]),
    agent!("kimi", "Kimi Code", "kimi.toml", ["kimi-code"]),
    agent!("amp", "Amp", "amp.toml", ["amp-local"]),
    agent!(
        "agy",
        "Antigravity",
        "antigravity.toml",
        ["antigravity", "antigravity-cli"]
    ),
    agent!("cline", "Cline", "cline.toml", [".cline"]),
    agent!("devin", "Devin", "devin.toml", ["devin-cli"]),
    agent!("droid", "Droid", "droid.toml", []),
    agent!("grok", "Grok", "grok.toml", ["grok-build"]),
    agent!("hermes", "Hermes", "hermes.toml", ["hermes-agent"]),
    agent!("kilo", "Kilo Code", "kilo.toml", ["kilo-code"]),
    agent!("kiro", "Kiro", "kiro.toml", ["kiro-cli"]),
    agent!("letta", "Letta Code", "letta.toml", ["letta-code"]),
    agent!("maki", "Maki", "maki.toml", []),
    agent!("muse", "Muse", "muse.toml", ["muse-code", "muse-cli"]),
    agent!("pi", "Pi", "pi.toml", []),
    agent!(
        "qodercli",
        "Qoder CLI",
        "qodercli.toml",
        ["qoderclicn", "qoder", "qodercn"]
    ),
];

const IDENTIFY: &str = include_str!("identify.toml");
const PROBE_EVERY: Duration = Duration::from_millis(500);
const IDLE_CONFIRMATIONS: u8 = 3;
const IDLE_HOLD_MAX: Duration = Duration::from_millis(700);
const SCREEN_EVIDENCE_GRACE: Duration = Duration::from_secs(3);
const OSC_MAX_CHARS: usize = 256;

/// A session-local detector. Recreate on disconnect/reconnect to avoid stale state.
pub struct Detector {
    watch: Watch,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub state: &'static str,
}
impl Detector {
    #[must_use]
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            watch: Watch::new(cols.clamp(2, 1000), rows.clamp(1, 500)),
        }
    }
    pub fn feed(&mut self, bytes: &[u8]) {
        self.watch.feed(bytes);
    }
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.watch
            .parser
            .screen_mut()
            .set_size(rows.clamp(1, 500), cols.clamp(2, 1000));
        self.watch.dirty = true;
    }
    pub fn set_probe(&mut self, probe: Probe) {
        self.watch.probe = Some(probe);
    }
    /// Returns the current public status, with no terminal content or command lines.
    pub fn tick(&mut self, viewed: bool) -> Option<AgentStatus> {
        self.watch.tick(Instant::now(), viewed, catalog());
        self.watch.shown().map(|(i, s)| AgentStatus {
            id: AGENTS[i].id,
            name: AGENTS[i].name,
            state: s.label(),
        })
    }
}

/// Tracks only metadata needed to alert on newly blocked agents and submitted turn completion.
#[derive(Default)]
pub struct TurnNotifier {
    previous: Option<AgentStatus>,
    prompted: bool,
}
impl TurnNotifier {
    /// Inspect input in memory only; do not retain or log its contents.
    pub fn input(&mut self, bytes: &[u8]) {
        if self.previous.is_some() && bytes.contains(&b'\r') {
            self.prompted = true;
        }
    }
    /// Alert once when an agent enters blocked (including first detection), and once
    /// when a submitted turn transitions from working to idle/done. Repeated
    /// observations of the same blocked state are silent.
    pub fn observe(&mut self, next: Option<AgentStatus>) -> bool {
        let newly_blocked = next.is_some_and(|new| {
            new.state == "blocked"
                && !self
                    .previous
                    .is_some_and(|old| old.id == new.id && old.state == "blocked")
        });
        let finished = self.previous.zip(next).is_some_and(|(old, new)| {
            old.id == new.id && old.state == "working" && matches!(new.state, "idle" | "done")
        });
        let alert = newly_blocked || (finished && self.prompted);
        if finished || next.is_none() || self.previous.zip(next).is_some_and(|(a, b)| a.id != b.id)
        {
            self.prompted = false;
        }
        self.previous = next;
        alert
    }
}

#[cfg(test)]
mod notification_tests {
    use super::*;
    fn s(state: &'static str) -> AgentStatus {
        AgentStatus {
            id: "codex",
            name: "Codex",
            state,
        }
    }
    #[test]
    fn newly_blocked_alerts_once_and_does_not_consume_completion() {
        let mut n = TurnNotifier::default();
        assert!(
            n.observe(Some(s("blocked"))),
            "first detection of waiting needs attention"
        );
        assert!(
            !n.observe(Some(s("blocked"))),
            "no repeated alerts while waiting"
        );
        n.input(b"answer\r");
        assert!(!n.observe(Some(s("working"))));
        assert!(n.observe(Some(s("blocked"))), "another wait should alert");
        assert!(!n.observe(Some(s("blocked"))));
        n.input(b"answer again\r");
        assert!(!n.observe(Some(s("working"))));
        assert!(
            n.observe(Some(s("done"))),
            "completion after blocked still alerts"
        );
        assert!(!n.observe(Some(s("done"))));
        assert!(!n.observe(None));
        assert!(
            n.observe(Some(s("blocked"))),
            "reconnected wait is a new event"
        );
        let other = AgentStatus {
            id: "claude",
            name: "Claude",
            state: "blocked",
        };
        assert!(
            n.observe(Some(other)),
            "a different waiting agent is a new event"
        );
        assert!(!n.observe(Some(other)));
    }

    #[test]
    fn only_submitted_turns_alert_once_and_reset_on_disconnect() {
        let mut n = TurnNotifier::default();
        assert!(!n.observe(Some(s("working"))));
        assert!(!n.observe(Some(s("idle")))); // startup
        n.input(b"secret text");
        assert!(!n.observe(Some(s("working"))));
        assert!(!n.observe(Some(s("idle")))); // no enter
        n.input(b"secret\r");
        assert!(!n.observe(Some(s("working"))));
        assert!(n.observe(Some(s("done"))));
        assert!(!n.observe(Some(s("idle"))));
        n.input(b"another\r");
        assert!(!n.observe(None)); // disconnected
        assert!(!n.observe(Some(s("working"))));
        assert!(!n.observe(Some(s("done"))));
    }
}
