//! Per-request approval queue. This is not wired to any UI or desktop operation yet.
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

const MAX_PENDING: usize = 16;

#[derive(Clone)]
pub struct Approvals {
    queue: mpsc::Sender<ApprovalPrompt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalError {
    Invalid,
    Busy,
    Denied,
    TimedOut,
    Unavailable,
}
impl Approvals {
    #[must_use]
    pub fn new() -> (Self, mpsc::Receiver<ApprovalPrompt>) {
        let (queue, receiver) = mpsc::channel(MAX_PENDING);
        (Self { queue }, receiver)
    }
    /// Fail closed for a full queue, missing UI, explicit denial or timeout. This does not by
    /// itself authorize a write: the caller must first apply the policy and then recheck target
    /// identity, caller identity, configuration and connection generation before execution.
    pub async fn request(
        &self,
        action: &str,
        target: &str,
        timeout: Duration,
    ) -> Result<(), ApprovalError> {
        if action.is_empty()
            || action.len() > 128
            || target.is_empty()
            || target.len() > 512
            || action.chars().any(char::is_control)
            || target.chars().any(char::is_control)
            || timeout.is_zero()
            || timeout > Duration::from_secs(crate::CONFIRM_TIMEOUT_SECS)
        {
            return Err(ApprovalError::Invalid);
        }
        let (answer, rx) = oneshot::channel();
        let prompt = ApprovalPrompt {
            action: action.to_owned(),
            target: target.to_owned(),
            deadline: Instant::now() + timeout,
            answer,
        };
        self.queue.try_send(prompt).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => ApprovalError::Busy,
            mpsc::error::TrySendError::Closed(_) => ApprovalError::Unavailable,
        })?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(ApprovalError::Denied),
            Ok(Err(_)) => Err(ApprovalError::Unavailable),
            Err(_) => Err(ApprovalError::TimedOut),
        }
    }
}

/// Metadata shown to the user must describe the exact action and target. The actual immutable
/// operation remains with the requester and must be revalidated after approval.
pub struct ApprovalPrompt {
    pub action: String,
    pub target: String,
    deadline: Instant,
    answer: oneshot::Sender<bool>,
}


impl ApprovalPrompt {
    #[must_use]
    pub fn is_live(&self) -> bool {
        Instant::now() < self.deadline && !self.answer.is_closed()
    }
    /// Reject stale prompts; the one-shot capability is consumed for either decision.
    pub fn decide(self, accepted: bool) -> bool {
        if !self.is_live() {
            return false;
        }
        self.answer.send(accepted).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn confirm_or_deny_once() {
        let (broker, mut rx) = Approvals::new();
        let b = broker.clone();
        let t = tokio::spawn(async move {
            b.request("send text", "tab-1", Duration::from_secs(1))
                .await
        });
        let prompt = rx.recv().await.unwrap();
        assert!(prompt.is_live());
        assert!(prompt.decide(true));
        assert_eq!(t.await.unwrap(), Ok(()));
        let t = tokio::spawn(async move {
            broker
                .request("close", "tab-2", Duration::from_secs(1))
                .await
        });
        assert!(rx.recv().await.unwrap().decide(false));
        assert_eq!(t.await.unwrap(), Err(ApprovalError::Denied));
    }
    #[tokio::test]
    async fn timed_out_or_cancelled_prompts_cannot_be_approved() {
        let (broker, mut rx) = Approvals::new();
        let b = broker.clone();
        let t = tokio::spawn(
            async move { b.request("send", "tab-1", Duration::from_millis(10)).await },
        );
        let prompt = rx.recv().await.unwrap();
        assert_eq!(t.await.unwrap(), Err(ApprovalError::TimedOut));
        assert!(!prompt.is_live());
        assert!(!prompt.decide(true));
        let t = tokio::spawn(async move {
            broker
                .request("send", "tab-1", Duration::from_secs(1))
                .await
        });
        let prompt = rx.recv().await.unwrap();
        t.abort();
        let _ = t.await;
        assert!(!prompt.is_live());
        assert!(!prompt.decide(true));
    }
    #[tokio::test]
    async fn invalid_prompts_or_closed_ui_fail_closed() {
        let (broker, rx) = Approvals::new();
        assert_eq!(
            broker
                .request("send\nnot safe", "tab-1", Duration::from_secs(1))
                .await,
            Err(ApprovalError::Invalid)
        );
        drop(rx);
        assert_eq!(
            broker
                .request("send", "tab-1", Duration::from_secs(1))
                .await,
            Err(ApprovalError::Unavailable)
        );
    }
}
