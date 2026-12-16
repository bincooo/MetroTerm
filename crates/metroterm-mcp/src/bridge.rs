//! Bounded asynchronous bridge for desktop reads and approved writes.
use crate::caller::CallerEvidence;
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::sync::{Semaphore, mpsc, oneshot};

pub const MAX_UI_REQUESTS: usize = 16;
/// Expensive retained-buffer requests are more tightly limited than viewport reads.
pub const MAX_RECENT_REQUESTS: usize = 2;
pub const UI_TIMEOUT: Duration = Duration::from_secs(5);
/// A write stays pending for the full confirmation window plus a small reply margin.
pub const MAX_INPUT_CHARS: usize = 4096;

#[must_use]
pub fn write_ui_timeout() -> Duration {
    #[cfg(test)]
    {
        Duration::from_millis(600)
    }
    #[cfg(not(test))]
    {
        Duration::from_secs(crate::CONFIRM_TIMEOUT_SECS) + Duration::from_secs(1)
    }
}

/// Single consumer bound to the GPUI thread by the application owner.
pub type UiReceiver = mpsc::Receiver<UiRequest>;

/// Read operations are answered directly. Write operations carry the transport-side caller
/// observation; they additionally require per-action user approval and target revalidation in
/// the UI before any effect, and remain absent entirely when writes are disabled.
#[derive(Debug, Clone)]
pub enum UiOperation {
    Read(ReadOperation),
    Write(WriteOperation, Option<CallerEvidence>),
}

/// Desktop mutations. Every operation is fail-closed: without a current caller observation, an
/// explicit per-action approval and a revalidated target identity nothing executes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOperation {
    /// Paste literal text into a terminal's input, optionally followed by one Enter key press.
    SendInput {
        id: String,
        text: String,
        submit: bool,
    },
    /// Close the pane (leaf group of tabs) containing the identified terminal.
    ClosePane { id: String },
    /// Open a new local-shell tab in the identified workspace window index.
    NewTab { window: usize },
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}
impl WriteOperation {
    pub fn action(&self) -> &'static str {
        match self {
            Self::SendInput { .. } => "send_terminal_input",
            Self::ClosePane { .. } => "close_pane",
            Self::NewTab { .. } => "new_tab",
        }
    }
    pub fn valid(&self) -> bool {
        match self {
            Self::SendInput { id, text, .. } => {
                valid_id(id)
                    && !text.is_empty()
                    && text.chars().count() <= MAX_INPUT_CHARS
                    && !text.contains('\0')
            }
            Self::ClosePane { id } => valid_id(id),
            Self::NewTab { window } => *window < 64,
        }
    }
    /// Bounded single-line summary for the confirmation dialog.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::SendInput { text, submit, .. } => {
                let chars = text.chars().count();
                let mut preview: String = text
                    .chars()
                    .take(48)
                    .map(|c| if c.is_control() { ' ' } else { c })
                    .collect();
                if chars > 48 {
                    preview.push('…');
                }
                if *submit {
                    format!("paste {chars} characters and press Enter: {preview}")
                } else {
                    format!("paste {chars} characters: {preview}")
                }
            }
            Self::ClosePane { id } => {
                format!("close the pane containing terminal {id}")
            }
            Self::NewTab { window } => {
                format!("open a new tab in window {window}")
            }
        }
    }
}

/// Read-only operations only. Write operations are intentionally absent until caller identity,
/// confirmation, connection generation, and every affected terminal are safely bound together.
#[derive(Debug, Clone)]
pub enum ReadOperation {
    ListTerminals,
    ListWindows,
    ReadTerminal { id: String },
    ReadVisibleRows { id: String, lines: usize },
    AgentStatus { id: String },
    ReadRecent { id: String, lines: usize },
}
impl ReadOperation {
    fn valid(&self) -> bool {
        match self {
            Self::ListTerminals | Self::ListWindows => true,
            Self::ReadTerminal { id } | Self::AgentStatus { id } => valid_id(id),
            Self::ReadRecent { id, lines } | Self::ReadVisibleRows { id, lines } => {
                valid_id(id) && (1..=2000).contains(lines)
            }
        }
    }
}
/// UI code must check `is_live()` immediately before collecting data; dropping a request never
/// supplies a response. Responses are bounded before transport serialization.
#[derive(Debug)]
pub struct UiRequest {
    pub operation: UiOperation,
    reply: oneshot::Sender<Result<Value, BridgeError>>,
}
impl UiRequest {
    #[must_use]
    pub fn is_live(&self) -> bool {
        !self.reply.is_closed()
    }
    /// Resolve work or cancel it as soon as the network-side receiver is dropped.
    /// Cancellation cannot interrupt work that a separate worker has already begun.
    pub async fn until_cancelled<F: std::future::Future>(&mut self, work: F) -> Option<F::Output> {
        tokio::select! {
            biased;
            () = self.reply.closed() => None,
            value = work => Some(value),
        }
    }
    pub fn reply(self, value: Value) -> bool {
        self.reply.send(Ok(value)).is_ok()
    }
    /// Report a denied desktop read without exposing workbench data.
    pub fn reject(self) -> bool {
        self.reply.send(Err(BridgeError::Rejected)).is_ok()
    }
}
#[derive(Clone)]
pub struct UiBridge {
    sender: mpsc::Sender<UiRequest>,
    recent_slots: Arc<Semaphore>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeError {
    Invalid,
    Busy,
    TimedOut,
    Unavailable,
    Rejected,
    TooLarge,
}
impl UiBridge {
    #[must_use]
    pub fn new() -> (Self, UiReceiver) {
        let (sender, receiver) = mpsc::channel(MAX_UI_REQUESTS);
        (
            Self {
                sender,
                recent_slots: Arc::new(Semaphore::new(MAX_RECENT_REQUESTS)),
            },
            receiver,
        )
    }
    /// Whether a desktop consumer is still attached. This is a momentary check only.
    #[must_use]
    pub fn is_available(&self) -> bool {
        !self.sender.is_closed()
    }
    /// Resolves when the single desktop consumer has been dropped.
    pub async fn closed(&self) {
        self.sender.closed().await;
    }
    pub async fn request(&self, operation: ReadOperation) -> Result<Value, BridgeError> {
        self.request_inner(UiOperation::Read(operation), UI_TIMEOUT)
            .await
    }
    /// Submit an approved write for UI execution. The caller evidence is what the transport
    /// observed on this exact connection; the UI revalidates it against its own records and
    /// must show an explicit confirmation dialog before acting. Timeout is the confirmation
    /// window, so an unanswered dialog fails closed without hanging the request forever.
    pub async fn request_write(
        &self,
        operation: WriteOperation,
        caller: Option<CallerEvidence>,
    ) -> Result<Value, BridgeError> {
        self.request_inner(UiOperation::Write(operation, caller), write_ui_timeout())
            .await
    }
    async fn request_inner(
        &self,
        operation: UiOperation,
        timeout: Duration,
    ) -> Result<Value, BridgeError> {
        if match &operation {
            UiOperation::Read(read) => !read.valid(),
            UiOperation::Write(write, _) => !write.valid(),
        } {
            return Err(BridgeError::Invalid);
        }
        let _recent_permit = if matches!(
            &operation,
            UiOperation::Read(ReadOperation::ReadRecent { .. })
        ) {
            Some(
                self.recent_slots
                    .try_acquire()
                    .map_err(|_| BridgeError::Busy)?,
            )
        } else {
            None
        };
        let (reply, rx) = oneshot::channel();
        self.sender
            .try_send(UiRequest { operation, reply })
            .map_err(|err| match err {
                mpsc::error::TrySendError::Full(_) => BridgeError::Busy,
                mpsc::error::TrySendError::Closed(_) => BridgeError::Unavailable,
            })?;
        let value = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(value))) => value,
            Ok(Ok(Err(err))) => return Err(err),
            Ok(Err(_)) => return Err(BridgeError::Unavailable),
            Err(_) => return Err(BridgeError::TimedOut),
        };
        struct Counter(usize);
        impl std::io::Write for Counter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0 = self.0.saturating_add(bytes.len());
                if self.0 > crate::MAX_DESKTOP_PAYLOAD {
                    return Err(std::io::Error::other("response too large"));
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        serde_json::to_writer(Counter(0), &value).map_err(|_| BridgeError::TooLarge)?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[tokio::test]
    async fn delivers_read_reply_and_rejects_bad_target() {
        let (bridge, mut rx) = UiBridge::new();
        assert_eq!(
            bridge
                .request(ReadOperation::ReadTerminal {
                    id: "bad\nname".into()
                })
                .await,
            Err(BridgeError::Invalid)
        );
        let t = tokio::spawn(async move { bridge.request(ReadOperation::ListTerminals).await });
        let req = rx.recv().await.unwrap();
        assert!(req.is_live());
        assert!(matches!(
            req.operation,
            UiOperation::Read(ReadOperation::ListTerminals)
        ));
        assert!(req.reply(json!({"terminals":[]})));
        assert_eq!(t.await.unwrap(), Ok(json!({"terminals":[]})));
    }
    #[tokio::test]
    async fn cancelled_request_is_not_live() {
        let (bridge, mut rx) = UiBridge::new();
        let t = tokio::spawn(async move { bridge.request(ReadOperation::ListWindows).await });
        let req = rx.recv().await.unwrap();
        t.abort();
        let _ = t.await;
        assert!(!req.is_live());
        assert!(!req.reply(json!({})));
    }
    #[tokio::test]
    async fn cancelled_request_cancels_attached_async_work() {
        let (bridge, mut rx) = UiBridge::new();
        let task = tokio::spawn(async move { bridge.request(ReadOperation::ListWindows).await });
        let mut request = rx.recv().await.unwrap();
        task.abort();
        let _ = task.await;
        assert_eq!(
            request.until_cancelled(std::future::pending::<()>()).await,
            None
        );
        assert!(!request.is_live());
    }
    #[tokio::test]
    async fn denied_desktop_read_is_an_error() {
        let (bridge, mut rx) = UiBridge::new();
        let task = tokio::spawn(async move { bridge.request(ReadOperation::ListWindows).await });
        assert!(rx.recv().await.unwrap().reject());
        assert_eq!(task.await.unwrap(), Err(BridgeError::Rejected));
    }
    #[tokio::test]
    async fn recent_requests_have_a_separate_shared_limit() {
        let (bridge, mut rx) = UiBridge::new();
        let mut tasks = Vec::new();
        for _ in 0..MAX_RECENT_REQUESTS {
            let bridge = bridge.clone();
            tasks.push(tokio::spawn(async move {
                bridge
                    .request(ReadOperation::ReadRecent {
                        id: "tab".into(),
                        lines: 200,
                    })
                    .await
            }));
        }
        let first = rx.recv().await.unwrap();
        let second = rx.recv().await.unwrap();
        assert_eq!(
            bridge
                .request(ReadOperation::ReadRecent {
                    id: "tab".into(),
                    lines: 200
                })
                .await,
            Err(BridgeError::Busy)
        );
        // Ordinary reads stay available while retained-history slots are full.
        let other = bridge.clone();
        let visible = tokio::spawn(async move {
            other
                .request(ReadOperation::ReadTerminal { id: "tab".into() })
                .await
        });
        assert!(rx.recv().await.unwrap().reply(json!({"text":"visible"})));
        assert!(visible.await.unwrap().is_ok());
        assert!(first.reply(json!({"text":"one"})));
        assert!(second.reply(json!({"text":"two"})));
        for task in tasks {
            assert!(task.await.unwrap().is_ok());
        }
        let next = bridge.clone();
        let next = tokio::spawn(async move {
            next.request(ReadOperation::ReadRecent {
                id: "tab".into(),
                lines: 1,
            })
            .await
        });
        assert!(rx.recv().await.unwrap().reply(json!({"text":"three"})));
        assert!(next.await.unwrap().is_ok());
    }
    #[tokio::test]
    async fn large_output_is_rejected() {
        let (bridge, mut rx) = UiBridge::new();
        let t = tokio::spawn(async move { bridge.request(ReadOperation::ListWindows).await });
        assert!(
            rx.recv()
                .await
                .unwrap()
                .reply(json!("x".repeat(crate::MAX_DESKTOP_PAYLOAD)))
        );
        assert_eq!(t.await.unwrap(), Err(BridgeError::TooLarge));
    }
    #[tokio::test]
    async fn write_requests_carry_operation_and_evidence() {
        let (bridge, mut rx) = UiBridge::new();
        let write = WriteOperation::SendInput {
            id: "tab-1".into(),
            text: "echo hi".into(),
            submit: true,
        };
        assert_eq!(write.action(), "send_terminal_input");
        assert!(
            !WriteOperation::SendInput {
                id: "tab-1".into(),
                text: "\0".into(),
                submit: false
            }
            .valid()
        );
        assert!(
            !WriteOperation::SendInput {
                id: "tab-1".into(),
                text: "x".repeat(MAX_INPUT_CHARS + 1),
                submit: false
            }
            .valid()
        );
        let task = {
            let bridge = bridge.clone();
            let write = write.clone();
            tokio::spawn(async move { bridge.request_write(write, None).await })
        };
        let request = rx.recv().await.unwrap();
        match &request.operation {
            UiOperation::Write(WriteOperation::SendInput { text, submit, .. }, None) => {
                assert_eq!(text, "echo hi");
                assert!(*submit);
            }
            other => panic!("unexpected operation {other:?}"),
        }
        assert!(request.reply(json!({"ok":true})));
        assert_eq!(task.await.unwrap(), Ok(json!({"ok":true})));
        assert!(
            WriteOperation::ClosePane { id: "tab-9".into() }
                .describe()
                .contains("tab-9")
        );
        assert!(
            WriteOperation::NewTab { window: 3 }
                .describe()
                .contains("window 3")
        );
        assert!(write.describe().contains("echo hi"));
    }
    #[tokio::test]
    async fn unanswered_write_fails_closed_before_the_dialog_deadline() {
        let (bridge, mut rx) = UiBridge::new();
        let task = tokio::spawn(async move {
            bridge
                .request_write(WriteOperation::NewTab { window: 0 }, None)
                .await
        });
        let request = rx.recv().await.unwrap();
        assert!(request.is_live());
        assert_eq!(task.await.unwrap(), Err(BridgeError::TimedOut));
        assert!(!request.is_live());
    }
}
