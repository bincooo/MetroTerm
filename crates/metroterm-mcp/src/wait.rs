//! Bounded read-only polling of the terminal viewport or retained recent rows.
use crate::bridge::{ReadOperation, UiBridge};
use regex::{Regex, RegexBuilder};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::{Instant, timeout, timeout_at};

const MAX_PATTERN_BYTES: usize = 256;
const MAX_WAIT_MS: u64 = 5_000;
const DEFAULT_WAIT_MS: u64 = 3_000;
const INTERVAL: Duration = Duration::from_millis(150);
const RECENT_INTERVAL: Duration = Duration::from_millis(500);
const FIRST_READ_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_MATCH_BYTES: usize = 4_096;

enum Matcher {
    Literal(String),
    Regex(Regex),
}
pub(crate) struct WaitQuery {
    terminal: String,
    matcher: Matcher,
    recent_lines: Option<usize>,
    visible_lines: Option<usize>,
    wait: Duration,
}

impl WaitQuery {
    pub fn parse(args: &Map<String, Value>) -> Option<Self> {
        if args.keys().any(|k| {
            !matches!(
                k.as_str(),
                "terminal" | "match" | "regex" | "timeout_ms" | "source" | "lines"
            )
        }) {
            return None;
        }
        let terminal = args.get("terminal")?.as_str()?;
        if terminal.is_empty() || terminal.len() > 256 || terminal.chars().any(char::is_control) {
            return None;
        }
        let source = match args.get("source") {
            None => "visible",
            Some(value) => value.as_str()?,
        };
        let lines = match args.get("lines") {
            None => None,
            Some(value) => Some(usize::try_from(value.as_u64()?).ok()?),
        };
        if lines.is_some_and(|lines| !(1..=2_000).contains(&lines)) {
            return None;
        }
        let (recent_lines, visible_lines) = match source {
            "visible" => (None, lines),
            "recent" => (Some(lines.unwrap_or(200)), None),
            _ => return None,
        };
        let matcher = match (args.get("match"), args.get("regex")) {
            (Some(literal), None) => {
                let value = literal.as_str()?;
                if value.is_empty()
                    || value.len() > MAX_PATTERN_BYTES
                    || value.contains('\n')
                    || value.contains('\r')
                {
                    return None;
                }
                Matcher::Literal(value.to_owned())
            }
            (None, Some(pattern)) => {
                let pattern = pattern.as_str()?;
                if pattern.is_empty()
                    || pattern.len() > MAX_PATTERN_BYTES
                    || pattern.contains('\n')
                    || pattern.contains('\r')
                {
                    return None;
                }
                Matcher::Regex(
                    RegexBuilder::new(pattern)
                        .size_limit(256 * 1024)
                        .dfa_size_limit(256 * 1024)
                        .build()
                        .ok()?,
                )
            }
            _ => return None,
        };
        let ms = match args.get("timeout_ms") {
            Some(value) => value.as_u64()?,
            None => DEFAULT_WAIT_MS,
        };
        if ms > MAX_WAIT_MS {
            return None;
        }
        Some(Self {
            terminal: terminal.to_owned(),
            matcher,
            recent_lines,
            visible_lines,
            wait: Duration::from_millis(ms),
        })
    }
    fn matched_line(&self, text: &str) -> Option<(String, bool)> {
        text.lines()
            .find(|line| match &self.matcher {
                Matcher::Literal(value) => line.contains(value),
                Matcher::Regex(regex) => regex.is_match(line),
            })
            .map(|line| {
                let mut end = line.len().min(MAX_MATCH_BYTES);
                while !line.is_char_boundary(end) {
                    end -= 1;
                }
                (line[..end].to_owned(), end < line.len())
            })
    }
    fn matched_response(&self, line: String, truncated: bool) -> Value {
        json!({
            "matched": true,
            "line": line,
            "line_truncated": truncated,
            "source": if self.recent_lines.is_some() { "recent" } else { "visible" }
        })
    }
    async fn sample(&self, bridge: &UiBridge) -> Result<Value, WaitError> {
        let operation = match self.recent_lines {
            Some(lines) => ReadOperation::ReadRecent {
                id: self.terminal.clone(),
                lines,
            },
            None => match self.visible_lines {
                Some(lines) => ReadOperation::ReadVisibleRows {
                    id: self.terminal.clone(),
                    lines,
                },
                None => ReadOperation::ReadTerminal {
                    id: self.terminal.clone(),
                },
            },
        };
        bridge
            .request(operation)
            .await
            .map_err(|_| WaitError::Unavailable)
    }
    /// Initial UI lookup has a separate two-second cap. The requested wait begins after that
    /// initial snapshot. No raw screen history is stored; every lookup rechecks the lock.
    pub async fn execute(&self, bridge: &UiBridge) -> Result<Value, WaitError> {
        let first = timeout(FIRST_READ_TIMEOUT, self.sample(bridge))
            .await
            .map_err(|_| WaitError::Unavailable)??;
        let generation = first
            .get("generation")
            .and_then(Value::as_u64)
            .ok_or(WaitError::Unavailable)?;
        let access_generation = first
            .get("access_generation")
            .and_then(Value::as_u64)
            .ok_or(WaitError::Unavailable)?;
        let text = first
            .get("text")
            .and_then(Value::as_str)
            .ok_or(WaitError::Unavailable)?;
        if let Some((line, truncated)) = self.matched_line(text) {
            return Ok(self.matched_response(line, truncated));
        }
        let deadline = Instant::now() + self.wait;
        while Instant::now() < deadline {
            tokio::time::sleep_until(
                (Instant::now()
                    + if self.recent_lines.is_some() {
                        RECENT_INTERVAL
                    } else {
                        INTERVAL
                    })
                .min(deadline),
            )
            .await;
            if Instant::now() >= deadline {
                break;
            }
            let snapshot = timeout_at(deadline, self.sample(bridge))
                .await
                .map_err(|_| WaitError::TimedOut)??;
            if snapshot.get("generation").and_then(Value::as_u64) != Some(generation)
                || snapshot.get("access_generation").and_then(Value::as_u64)
                    != Some(access_generation)
            {
                return Err(WaitError::SessionChanged);
            }
            let text = snapshot
                .get("text")
                .and_then(Value::as_str)
                .ok_or(WaitError::Unavailable)?;
            if let Some((line, truncated)) = self.matched_line(text) {
                return Ok(self.matched_response(line, truncated));
            }
        }
        Err(WaitError::TimedOut)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WaitError {
    Unavailable,
    SessionChanged,
    TimedOut,
}
impl WaitError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Unavailable => "Terminal unavailable or access denied",
            Self::SessionChanged => "Terminal connection changed",
            Self::TimedOut => "Output wait timed out",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::UiOperation;
    use serde_json::json;
    fn parse(v: Value) -> Option<WaitQuery> {
        WaitQuery::parse(v.as_object().unwrap())
    }
    #[test]
    fn validates_limits_and_exactly_one_matcher() {
        assert!(parse(json!({"terminal":"t","match":"hello"})).is_some());
        assert!(parse(json!({"terminal":"t","regex":"^abc[0-9]+$"})).is_some());
        for v in [
            json!({"terminal":"t"}),
            json!({"terminal":"t","match":"x","regex":"x"}),
            json!({"terminal":"t","regex":"("}),
            json!({"terminal":"t","match":""}),
            json!({"terminal":"t","match":"x","source":"recent","lines":2001}),
            json!({"terminal":"t","match":"x","source":"visible","lines":0}),
            json!({"terminal":"t","match":"x","timeout_ms":5001}),
            json!({"terminal":"t","match":"x","extra":true}),
        ] {
            assert!(parse(v).is_none());
        }
    }
    #[tokio::test]
    async fn matches_later_and_stops_on_generation_change() {
        let (bridge, mut rx) = UiBridge::new();
        let worker = tokio::spawn(async move {
            let mut count = 0;
            while let Some(req) = rx.recv().await {
                count += 1;
                let text = if count >= 2 {
                    "a\nhello 123\nz"
                } else {
                    "waiting"
                };
                let generation = if count >= 4 { 2 } else { 1 };
                let _ =
                    req.reply(json!({"generation":generation,"access_generation":1,"text":text}));
            }
        });
        let query =
            parse(json!({"terminal":"t","regex":"hello [0-9]+","timeout_ms":1000})).unwrap();
        assert_eq!(query.execute(&bridge).await.unwrap()["line"], "hello 123");
        let query = parse(json!({"terminal":"t","match":"never","timeout_ms":1000})).unwrap();
        assert_eq!(query.execute(&bridge).await, Err(WaitError::SessionChanged));
        worker.abort();
    }
    #[tokio::test]
    async fn visible_line_limit_is_passed_to_desktop() {
        let (bridge, mut rx) = UiBridge::new();
        let worker = tokio::spawn(async move {
            let req = rx.recv().await.unwrap();
            assert!(matches!(
                req.operation,
                UiOperation::Read(ReadOperation::ReadVisibleRows { lines: 3, .. })
            ));
            let _ = req.reply(json!({"generation":1,"access_generation":1,"text":"found"}));
        });
        let query = parse(
            json!({"terminal":"t","match":"found","source":"visible","lines":3,"timeout_ms":0}),
        )
        .unwrap();
        assert_eq!(query.execute(&bridge).await.unwrap()["line"], "found");
        worker.await.unwrap();
    }
    #[tokio::test]
    async fn recent_poll_uses_bounded_history_and_rejects_lock_transition() {
        let (bridge, mut rx) = UiBridge::new();
        let worker = tokio::spawn(async move {
            for access in [1, 2] {
                let req = rx.recv().await.unwrap();
                assert!(matches!(
                    req.operation,
                    UiOperation::Read(ReadOperation::ReadRecent { lines: 12, .. })
                ));
                let _ =
                    req.reply(json!({"generation":1,"access_generation":access,"text":"nothing"}));
            }
        });
        let query = parse(
            json!({"terminal":"t","match":"never","source":"recent","lines":12,"timeout_ms":1500}),
        )
        .unwrap();
        assert_eq!(query.execute(&bridge).await, Err(WaitError::SessionChanged));
        worker.await.unwrap();
    }
    #[test]
    fn caps_returned_line_and_matches_unicode_safely() {
        let query = parse(json!({"terminal":"t", "match":"✅"})).unwrap();
        let line = format!("{}✅{}", "a".repeat(4095), "b".repeat(10));
        let (result, truncated) = query.matched_line(&line).unwrap();
        assert!(truncated);
        assert_eq!(result.len(), 4095);
    }
    #[tokio::test]
    async fn dropping_wait_cancels_queued_ui_request() {
        let (bridge, mut rx) = UiBridge::new();
        let query = parse(json!({"terminal":"t", "match":"x"})).unwrap();
        let task = tokio::spawn(async move { query.execute(&bridge).await });
        let request = rx.recv().await.unwrap();
        assert!(request.is_live());
        task.abort();
        let _ = task.await;
        assert!(!request.is_live());
    }
    #[tokio::test]
    async fn zero_timeout_checks_once_and_rejects_offline() {
        let (bridge, mut rx) = UiBridge::new();
        let worker = tokio::spawn(async move {
            let _ = rx
                .recv()
                .await
                .unwrap()
                .reply(json!({"generation":1,"access_generation":1,"text":"nothing"}));
            let _ = rx
                .recv()
                .await
                .unwrap()
                .reply(json!({"generation":null,"access_generation":1,"text":"nothing"}));
        });
        let query = parse(json!({"terminal":"t","match":"x","timeout_ms":0})).unwrap();
        assert_eq!(query.execute(&bridge).await, Err(WaitError::TimedOut));
        assert_eq!(query.execute(&bridge).await, Err(WaitError::Unavailable));
        worker.await.unwrap();
    }
}
