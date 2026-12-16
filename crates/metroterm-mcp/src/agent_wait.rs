//! Short bounded polling of heuristic agent state, without copying terminal content.
use crate::bridge::{ReadOperation, UiBridge};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::time::{Instant, timeout, timeout_at};

const STATES: &[&str] = &["idle", "working", "blocked", "done", "unknown"];
const DEFAULT_STATES: &[&str] = &["idle", "blocked", "done"];
const INTERVAL: Duration = Duration::from_millis(150);

pub(crate) struct AgentWait {
    terminal: String,
    until: Vec<String>,
    wait: Duration,
}
impl AgentWait {
    pub fn parse(args: &Map<String, Value>) -> Option<Self> {
        if args
            .keys()
            .any(|key| !matches!(key.as_str(), "terminal" | "until" | "timeout_ms"))
        {
            return None;
        }
        let terminal = args.get("terminal")?.as_str()?;
        if terminal.is_empty() || terminal.len() > 256 || terminal.chars().any(char::is_control) {
            return None;
        }
        let until = match args.get("until") {
            None => DEFAULT_STATES.iter().map(|s| (*s).to_owned()).collect(),
            Some(value) => {
                let states = value.as_array()?;
                if states.is_empty() || states.len() > STATES.len() {
                    return None;
                }
                let mut result = Vec::new();
                for state in states {
                    let state = state.as_str()?;
                    if !STATES.contains(&state) || result.iter().any(|item| item == state) {
                        return None;
                    }
                    result.push(state.to_owned());
                }
                result
            }
        };
        let ms = match args.get("timeout_ms") {
            Some(value) => value.as_u64()?,
            None => 3_000,
        };
        if ms > 5_000 {
            return None;
        }
        Some(Self {
            terminal: terminal.to_owned(),
            until,
            wait: Duration::from_millis(ms),
        })
    }
    async fn sample(&self, bridge: &UiBridge) -> Result<Value, &'static str> {
        bridge
            .request(ReadOperation::AgentStatus {
                id: self.terminal.clone(),
            })
            .await
            .map_err(|_| "Terminal unavailable or access denied")
    }
    fn fields(value: &Value) -> Result<(u64, u64, &str, &str), &'static str> {
        let generation = value
            .get("generation")
            .and_then(Value::as_u64)
            .ok_or("Terminal unavailable or access denied")?;
        let access_generation = value
            .get("access_generation")
            .and_then(Value::as_u64)
            .ok_or("Terminal unavailable or access denied")?;
        let agent = value
            .get("agent")
            .and_then(Value::as_object)
            .ok_or("No agent detected")?;
        let id = agent
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("No agent detected")?;
        let state = agent
            .get("state")
            .and_then(Value::as_str)
            .filter(|s| STATES.contains(s))
            .ok_or("Agent state unavailable")?;
        Ok((generation, access_generation, id, state))
    }
    pub async fn execute(&self, bridge: &UiBridge) -> Result<Value, &'static str> {
        let first = timeout(Duration::from_secs(2), self.sample(bridge))
            .await
            .map_err(|_| "Terminal unavailable or access denied")??;
        let (generation, access_generation, agent_id, state) = Self::fields(&first)?;
        if self.until.iter().any(|s| s == state) {
            return Ok(json!({"terminal":self.terminal,"agent":first["agent"]}));
        }
        let agent_id = agent_id.to_owned();
        let deadline = Instant::now() + self.wait;
        while Instant::now() < deadline {
            tokio::time::sleep_until((Instant::now() + INTERVAL).min(deadline)).await;
            if Instant::now() >= deadline {
                break;
            }
            let current = timeout_at(deadline, self.sample(bridge))
                .await
                .map_err(|_| "Agent wait timed out")??;
            let (next_generation, next_access_generation, next_id, state) = Self::fields(&current)?;
            if generation != next_generation
                || access_generation != next_access_generation
                || agent_id != next_id
            {
                return Err("Terminal or agent changed");
            }
            if self.until.iter().any(|s| s == state) {
                return Ok(json!({"terminal":self.terminal,"agent":current["agent"]}));
            }
        }
        Err("Agent wait timed out")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(v: Value) -> Option<AgentWait> {
        AgentWait::parse(v.as_object().unwrap())
    }
    #[test]
    fn arguments_are_strict_and_bounded() {
        assert!(parse(json!({"terminal":"t"})).is_some());
        for value in [
            json!({"terminal":"t","until":[]}),
            json!({"terminal":"t","until":["bogus"]}),
            json!({"terminal":"t","until":["idle","idle"]}),
            json!({"terminal":"t","timeout_ms":5001}),
            json!({"terminal":"t","extra":true}),
        ] {
            assert!(parse(value).is_none());
        }
    }
    #[tokio::test]
    async fn observes_settlement_and_rejects_changed_generation() {
        let (bridge, mut receiver) = UiBridge::new();
        let worker = tokio::spawn(async move {
            let mut n = 0;
            while let Some(req) = receiver.recv().await {
                n += 1;
                let state = if n == 2 { "idle" } else { "working" };
                let generation = if n >= 4 { 2 } else { 1 };
                let _ = req.reply(json!({"generation":generation,"access_generation":1,"agent":{"id":"a","name":"Agent","state":state}}));
            }
        });
        let query = parse(json!({"terminal":"t","timeout_ms":1000})).unwrap();
        assert_eq!(
            query.execute(&bridge).await.unwrap()["agent"]["state"],
            "idle"
        );
        assert_eq!(
            query.execute(&bridge).await,
            Err("Terminal or agent changed")
        );
        worker.abort();
    }
    #[tokio::test]
    async fn lock_transition_revokes_agent_poll_even_if_already_unlocked() {
        let (bridge, mut receiver) = UiBridge::new();
        let worker = tokio::spawn(async move {
            for access in [1, 2] {
                let _ = receiver.recv().await.unwrap().reply(json!({"generation":1,"access_generation":access,"agent":{"id":"a","state":"working"}}));
            }
        });
        let query = parse(json!({"terminal":"t","timeout_ms":1000})).unwrap();
        assert_eq!(
            query.execute(&bridge).await,
            Err("Terminal or agent changed")
        );
        worker.await.unwrap();
    }
    #[tokio::test]
    async fn absent_agent_and_zero_timeout_fail_closed() {
        let (bridge, mut receiver) = UiBridge::new();
        let worker = tokio::spawn(async move {
            let _ = receiver
                .recv()
                .await
                .unwrap()
                .reply(json!({"generation":1,"access_generation":1,"agent":null}));
            let _ = receiver.recv().await.unwrap().reply(
                json!({"generation":1,"access_generation":1,"agent":{"id":"a","state":"working"}}),
            );
        });
        let query = parse(json!({"terminal":"t","timeout_ms":0})).unwrap();
        assert_eq!(query.execute(&bridge).await, Err("No agent detected"));
        assert_eq!(query.execute(&bridge).await, Err("Agent wait timed out"));
        worker.await.unwrap();
    }
}
