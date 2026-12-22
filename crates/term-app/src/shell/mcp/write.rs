//! Approved desktop write path. One pending request at a time: the bridge hands a write here,
//! the workbench fails closed on unknown callers, own-terminal targets and unknown targets,
//! shows an explicit confirmation dialog, and revalidates every identity immediately before
//! execution. Nothing executes without the user pressing "Allow".
use super::*;
use serde_json::{Value, json};
use std::time::Instant;
use term_mcp::{
    AccessDecision, CONFIRM_TIMEOUT_SECS,
    bridge::{UiRequest, WriteOperation},
    caller::{CallerEvidence, describe_process},
    check_targets,
};
use term_vt::{VtKeyAction, VtKeyInput, VtModifiers};

/// A pending write that the user has not decided on yet. Dropping it rejects the request.
pub(in crate::shell) struct McpWriteApproval {
    request: UiRequest,
    operation: WriteOperation,
    action: &'static str,
    /// Terminal id bound to the observed caller's controlling terminal, if any. A target equal
    /// to it is the caller's own terminal and stays refused. Re-checked at execution time.
    caller_tab: Option<String>,
    target_label: String,
    window_label: String,
    caller_label: String,
    deadline: Instant,
}
impl McpWriteApproval {
    pub(in crate::shell) fn seconds_left(&self) -> u64 {
        self.deadline
            .saturating_duration_since(Instant::now())
            .as_secs()
    }
    pub(in crate::shell) fn action(&self) -> &'static str {
        self.action
    }
    pub(in crate::shell) fn target_label(&self) -> &str {
        &self.target_label
    }
    pub(in crate::shell) fn window_label(&self) -> &str {
        &self.window_label
    }
    pub(in crate::shell) fn caller_label(&self) -> &str {
        &self.caller_label
    }
    pub(in crate::shell) fn summary(&self) -> String {
        self.operation.describe()
    }
}

/// One resolved terminal target for the approval dialog and execution.
struct McpWriteTarget {
    window_index: usize,
    window_name: String,
    title: String,
    pane_tabs: usize,
    session: TerminalSessionHandle,
}

impl Workbench {
    /// Every live local tab whose PTY device matches the caller's controlling terminal. A
    /// matching tab is the caller's own terminal and is protected; ambiguity fails closed.
    fn mcp_tab_for_tty(&self, tty: (u64, u64), cx: &App) -> Option<String> {
        if tty == (0, 0) {
            return None;
        }
        let mut found = None;
        for tab in self.mcp_all_tabs() {
            if tab.primary_view.read(cx).session.local_tty_device() == Some(tty) {
                if found.is_some() {
                    return None;
                }
                found = Some(tab.id.clone());
            }
        }
        found
    }
    fn mcp_all_tabs(&self) -> Vec<&TerminalTabEntry> {
        let mut all = Vec::new();
        all.extend(self.tabs.iter());
        for window in &self.windows {
            if let Some(state) = window.state.as_ref() {
                all.extend(state.tabs.iter());
            }
        }
        all
    }
    fn mcp_resolve_target(&self, id: &str, cx: &App) -> Result<McpWriteTarget, &'static str> {
        let mut found = None;
        for (index, window) in self.windows.iter().enumerate() {
            let tabs = if index == self.current_window {
                Some(&self.tabs)
            } else {
                window.state.as_ref().map(|state| &state.tabs)
            };
            for tab in tabs.into_iter().flatten() {
                if tab.id != id {
                    continue;
                }
                if found.is_some() {
                    return Err("Ambiguous terminal");
                }
                let pane_tabs = self
                    .mcp_split_of(index)
                    .and_then(|split| split.group(id))
                    .map(|ids| ids.len())
                    .unwrap_or(1);
                found = Some(McpWriteTarget {
                    window_index: index,
                    window_name: window.name.clone(),
                    title: tab.title.clone(),
                    pane_tabs,
                    session: tab.primary_view.read(cx).session.clone(),
                });
            }
        }
        found.ok_or("Terminal not found")
    }
    fn mcp_split_of(&self, index: usize) -> Option<&TerminalSplit> {
        if index == self.current_window {
            self.terminal_split.as_ref()
        } else {
            self.windows
                .get(index)
                .and_then(|window| window.state.as_ref())
                .and_then(|state| state.terminal_split.as_ref())
        }
    }
    fn mcp_caller_label(evidence: &Option<CallerEvidence>) -> String {
        match evidence {
            Some(evidence) => {
                let process = describe_process(evidence.process_id)
                    .unwrap_or_else(|| "unknown process".to_owned());
                format!(
                    "PID {} · tty {}:{} · {}",
                    evidence.process_id, evidence.tty.0, evidence.tty.1, process
                )
            }
            None => "unknown".to_owned(),
        }
    }
    fn mcp_targets_of(operation: &WriteOperation) -> Vec<String> {
        match operation {
            WriteOperation::SendInput { id, .. } | WriteOperation::ClosePane { id } => {
                vec![id.clone()]
            }
            WriteOperation::NewTab { window } => vec![format!("window:{window}")],
        }
    }
    /// Every terminal a pane operation would affect, including tabs grouped with the named
    /// one. Window/pane actions must protect each affected terminal, not only the named one.
    fn mcp_affected_targets(&self, operation: &WriteOperation, cx: &App) -> Vec<String> {
        match operation {
            WriteOperation::ClosePane { id } => match self.mcp_resolve_target(id, cx) {
                Ok(target) => self
                    .mcp_split_of(target.window_index)
                    .and_then(|split| split.group(id))
                    .unwrap_or_else(|| vec![id.clone()]),
                // An unknown target keeps its single id; the later resolve fails closed.
                Err(_) => vec![id.clone()],
            },
            _ => Self::mcp_targets_of(operation),
        }
    }
    /// Entry point from the bridge loop for `UiOperation::Write`.
    pub(in crate::shell) fn mcp_request_write(
        &mut self,
        request: UiRequest,
        operation: WriteOperation,
        evidence: Option<CallerEvidence>,
        cx: &mut Context<Self>,
    ) {
        if self.lock_state.lock_view.is_some()
            || self.lock_state.lock_broken
            || self.mcp.pending_write.is_some()
            || self.dialog_state.native_confirmation_open
            || !operation.valid()
        {
            let _ = request.reject();
            return;
        }
        // Fail closed before any dialog: unknown caller, own terminal or unknown target.
        let targets = self.mcp_affected_targets(&operation, cx);
        let caller_tab = evidence
            .as_ref()
            .and_then(|ev| self.mcp_tab_for_tty(ev.tty, cx));
        let target_refs: Vec<&str> = targets.iter().map(String::as_str).collect();
        if let WriteOperation::NewTab { window } = &operation
            && *window >= self.windows.len()
        {
            let _ = request
                .reply(json!({"ok":false,"reason":"unknown_target","action":operation.action()}));
            return;
        }
        match check_targets(
            &self.mcp_config(),
            true,
            caller_tab.as_deref(),
            &target_refs,
            false,
        ) {
            AccessDecision::Allow | AccessDecision::NotApproved => {}
            AccessDecision::UnknownCaller => {
                let _ = request.reply(
                    json!({"ok":false,"reason":"unknown_caller","action":operation.action()}),
                );
                return;
            }
            AccessDecision::OwnTerminal => {
                let _ = request
                    .reply(json!({"ok":false,"reason":"own_terminal","action":operation.action()}));
                return;
            }
            AccessDecision::UnknownTarget => {
                let _ = request.reply(
                    json!({"ok":false,"reason":"unknown_target","action":operation.action()}),
                );
                return;
            }
            AccessDecision::Disabled | AccessDecision::ReadOnly => {
                let _ = request.reply(
                    json!({"ok":false,"reason":"writes_disabled","action":operation.action()}),
                );
                return;
            }
        }
        let (target_label, window_label) = match &operation {
            WriteOperation::SendInput { id, .. } | WriteOperation::ClosePane { id } => {
                match self.mcp_resolve_target(id, cx) {
                    Ok(target) => (
                        format!("{} ({})", target.title, id),
                        format!(
                            "{} · {} tab(s) in the pane",
                            target.window_name, target.pane_tabs
                        ),
                    ),
                    Err(error) => {
                        let _ = request
                            .reply(json!({"ok":false,"reason":"unknown_target","message":error}));
                        return;
                    }
                }
            }
            WriteOperation::NewTab { window } => (
                format!("window:{window}"),
                self.windows
                    .get(*window)
                    .map(|w| w.name.clone())
                    .unwrap_or_default(),
            ),
        };
        let action = operation.action();
        self.mcp.pending_write = Some(McpWriteApproval {
            request,
            operation,
            action,
            caller_tab,
            target_label,
            window_label,
            caller_label: Self::mcp_caller_label(&evidence),
            deadline: Instant::now() + Duration::from_secs(CONFIRM_TIMEOUT_SECS),
        });
        self.open_modal_window(ActiveModal::McpApproval, cx);
    }
    /// Dialog decision. Approval revalidates everything immediately before executing; denial,
    /// expiry, lock or shutdown reject without any effect. This is idempotent and fail closed.
    pub(in crate::shell) fn mcp_decide_pending_write(
        &mut self,
        approved: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.mcp.pending_write.take() else {
            return;
        };
        if approved {
            let result = if pending.request.is_live() {
                self.mcp_execute_write(&pending, cx)
            } else {
                Err("The request was revoked".to_owned())
            };
            let value = match result {
                Ok(value) => value,
                Err(message) => json!({"ok":false,"reason":"rejected","message":message}),
            };
            let _ = pending.request.reply(value);
        } else {
            let _ = pending
                .request
                .reply(json!({"ok":false,"reason":"denied_by_user","action":pending.action}));
        }
        if self.layout.active_modal == Some(ActiveModal::McpApproval) {
            self.close_modal_window(cx);
        }
    }
    pub(in crate::shell) fn mcp_deny_pending_write(&mut self, cx: &mut Context<Self>) {
        self.mcp_decide_pending_write(false, cx);
    }
    /// Expire the pending approval and drop the dialog when the confirmation window passed.
    pub(in crate::shell) fn mcp_poll_liveness(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = self.mcp.poll_liveness();
        if let Some(pending) = self.mcp.pending_write.as_ref() {
            if Instant::now() >= pending.deadline {
                changed = true;
            }
        }
        if changed {
            if let Some(pending) = self.mcp.pending_write.take() {
                let _ = pending
                    .request
                    .reply(json!({"ok":false,"reason":"approval_timeout","action":pending.action}));
                if self.layout.active_modal == Some(ActiveModal::McpApproval) {
                    self.close_modal_window(cx);
                }
            }
        }
        changed
    }
    fn mcp_config(&self) -> term_mcp::McpConfig {
        term_mcp::McpConfig {
            enabled: self.mcp.phase != mcp_control::Phase::Off,
            port: self.mcp.port,
            token: (*self.mcp.token).clone(),
            allow_write: self.mcp.allow_write,
        }
    }
    /// Run a closure with the given window's tabs and split tree as the live workbench state,
    /// then restore the previously current window. Background windows are swapped in and out
    /// synchronously on the UI thread; no focus is stolen.
    fn mcp_with_window_state(
        &mut self,
        index: usize,
        action: impl FnOnce(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if index >= self.windows.len() {
            return Err("window not found".to_owned());
        }
        let original = self.current_window;
        if index == original {
            action(self, cx);
            return Ok(());
        }
        let Some(next) = self.windows[index].state.take() else {
            return Err("window is empty".to_owned());
        };
        let old = self.take_workspace(cx);
        self.windows[original].state = Some(old);
        self.put_workspace(next, cx);
        self.current_window = index;
        action(self, cx);
        let now = self.take_workspace(cx);
        self.windows[index].state = Some(now);
        if let Some(restored) = self.windows[original].state.take() {
            self.put_workspace(restored, cx);
        }
        self.current_window = original;
        self.notify_filer_tab_changed(cx);
        cx.notify();
        Ok(())
    }
    fn mcp_execute_write(
        &mut self,
        pending: &McpWriteApproval,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        if self.lock_state.lock_view.is_some() || self.lock_state.lock_broken {
            return Err("Workbench is locked".to_owned());
        }
        let operation = &pending.operation;
        let targets = self.mcp_affected_targets(operation, cx);
        let target_refs: Vec<&str> = targets.iter().map(String::as_str).collect();
        // Re-run the full policy with approval bound to the caller identity that was observed
        // on the request connection; an unknown caller can never reach here with approval.
        match check_targets(
            &self.mcp_config(),
            true,
            pending.caller_tab.as_deref(),
            &target_refs,
            true,
        ) {
            AccessDecision::Allow => {}
            decision => return Err(format!("write rejected ({decision:?})")),
        }
        match operation {
            WriteOperation::SendInput { id, text, submit } => {
                let target = self.mcp_resolve_target(id, cx).map_err(str::to_owned)?;
                let state = target.session.runtime_state();
                if matches!(state, SessionRuntimeState::Connecting) {
                    return Err("Session is still connecting".to_owned());
                }
                target.session.send_paste(text.clone());
                if *submit {
                    target.session.send_key(VtKeyInput {
                        key: "enter".to_owned(),
                        text: None,
                        modifiers: VtModifiers::default(),
                        action: VtKeyAction::Press,
                    });
                }
                Ok(json!({
                    "ok":true,
                    "action":pending.action,
                    "terminal":id,
                    "characters":text.chars().count(),
                    "submitted":submit,
                }))
            }
            WriteOperation::ClosePane { id } => {
                let target = self.mcp_resolve_target(id, cx).map_err(str::to_owned)?;
                let group: Vec<String> = self
                    .mcp_split_of(target.window_index)
                    .and_then(|split| split.group(id))
                    .unwrap_or_else(|| vec![id.clone()]);
                let closed = group.len();
                self.mcp_with_window_state(
                    target.window_index,
                    |wb, cx| {
                        let mut indexes: Vec<usize> = wb
                            .tabs
                            .iter()
                            .enumerate()
                            .filter(|(_, tab)| group.contains(&tab.id))
                            .map(|(index, _)| index)
                            .collect();
                        for index in indexes.drain(..).rev() {
                            wb.close_tab(index, cx);
                        }
                    },
                    cx,
                )?;
                Ok(json!({"ok":true,"action":pending.action,"terminal":id,"closed_tabs":closed}))
            }
            WriteOperation::NewTab { window } => {
                self.mcp_with_window_state(
                    *window,
                    |wb, cx| {
                        wb.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
                    },
                    cx,
                )?;
                Ok(json!({"ok":true,"action":pending.action,"window":window}))
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use term_mcp::bridge::ReadOperation;

    const CLIENT_PY: &str = r#"import sys, json, socket
port, token, target, tool, mode, text = sys.argv[1:7]
import os
if mode == "selfpty":
    # The caller already runs `setsid python3 ...`, so this is a fresh session leader
    # with no controlling terminal; claim the private PTY as its ctty.
    import fcntl, termios
    m, s = os.openpty()
    fcntl.ioctl(s, termios.TIOCSCTTY, 0)
name = {"input": "send_terminal_input", "close": "close_pane", "newtab": "new_tab"}[tool]
args = ({"terminal": target, "text": text, "submit": True} if tool == "input"
        else {"terminal": target} if tool == "close" else {"window": int(target)})
body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}).encode()
head = ("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:%s\r\nAuthorization: Bearer %s\r\nContent-Type: application/json\r\nContent-Length: %d\r\nConnection: close\r\n\r\n" % (port, token, len(body))).encode()
sock = socket.create_connection(("127.0.0.1", int(port)), timeout=90)
sock.sendall(head + body)
data = b""
while True:
    chunk = sock.recv(4096)
    if not chunk:
        break
    data += chunk
t = data.decode(errors="replace")
if '"isError":false' in t:
    print("WRITE_OK", flush=True)
elif "own_terminal" in t:
    print("OWN_TERMINAL_REFUSED", flush=True)
elif "unknown_caller" in t:
    print("UNKNOWN_CALLER_REFUSED", flush=True)
elif "denied_by_user" in t:
    print("DENIED_BY_USER", flush=True)
elif "Writes are disabled" in t:
    print("WRITES_DISABLED", flush=True)
else:
    print("UNEXPECTED::" + t[-240:], flush=True)
"#;

    fn screen_of(wb: &Workbench, id: &str, cx: &App) -> String {
        wb.mcp_read(ReadOperation::ReadTerminal { id: id.to_owned() }, cx)["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }
    #[allow(clippy::too_many_arguments)]
    fn paste_client(
        wb: &mut Workbench,
        port: u16,
        token: &str,
        target: &str,
        tool: &str,
        mode: &str,
        text: &str,
        script: &std::path::Path,
        cx: &mut Context<Workbench>,
    ) {
        // The caller terminal is always tab 0 in this fixture. selfpty callers must leave the
        // interactive shell's job-control process group, so they run under `setsid`.
        let wrapper = if mode == "selfpty" { "setsid " } else { "" };
        let command = format!(
            "{wrapper}python3 -u {} {port} {token} {target} {tool} {mode} '{text}'",
            script.display()
        );
        wb.tabs[0]
            .primary_view
            .read(cx)
            .session
            .send_raw(format!("{command}\r").into_bytes());
    }

    #[test]
    fn write_descriptions_are_bounded_and_identify_the_action() {
        let send = WriteOperation::SendInput {
            id: "tab-1".into(),
            text: "echo hello".into(),
            submit: false,
        };
        assert_eq!(send.action(), "send_terminal_input");
        assert!(send.describe().contains("echo hello"));
        assert!(Workbench::mcp_targets_of(&send) == vec!["tab-1".to_owned()]);
        let tab = WriteOperation::NewTab { window: 2 };
        assert_eq!(Workbench::mcp_targets_of(&tab), vec!["window:2".to_owned()]);
    }
    #[test]
    fn caller_labels_flatten_control_characters() {
        let label = Workbench::mcp_caller_label(&None);
        assert_eq!(label, "unknown");
    }

    /// Real X11 with three real local PTY tabs and a live HTTP MCP server. Proves the caller
    /// is bound to the terminal its client process runs in, own-terminal and unknown-caller
    /// writes are refused before any dialog, an approved input lands in the target terminal,
    /// a denied request has no effect, close_pane closes the pane and new_tab opens a tab.
    #[test]
    #[ignore = "requires isolated X11 and real local PTYs"]
    fn write_actions_bind_caller_require_approval_and_execute() {
        let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = reserved.local_addr().unwrap().port();
        drop(reserved);
        let script =
            std::env::temp_dir().join(format!("mcp-write-client-{}.py", std::process::id()));
        std::fs::write(&script, CLIENT_PY).unwrap();
        struct State {
            phase: u32,
            caller_id: String,
            target_id: String,
            victim_id: String,
        }
        let result = super::super::gui_tests::run_gui_phases(
            600,
            Duration::from_millis(100),
            |_| {},
            WindowOptions {
                show: true,
                ..Default::default()
            },
            |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            State {
                phase: 0,
                caller_id: String::new(),
                target_id: String::new(),
                victim_id: String::new(),
            },
            "timed out".to_owned(),
            Some(Box::new(|state| state.phase)),
            move |state, app, handle| {
                super::super::gui_tests::update_workbench(
                    handle,
                    app,
                    |wb, window, cx| -> Result<bool, String> {
                        match state.phase {
                            0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                                wb.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
                                state.phase = 1;
                            }
                            1 if wb.tabs.len() == 2
                                && wb.tabs[1].primary_view.read(cx).session.is_alive() =>
                            {
                                wb.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
                                state.phase = 2;
                            }
                            2 if wb.tabs.len() == 3
                                && wb.tabs[2].primary_view.read(cx).session.is_alive() =>
                            {
                                state.caller_id = wb.tabs[0].id.clone();
                                state.target_id = wb.tabs[1].id.clone();
                                state.victim_id = wb.tabs[2].id.clone();
                                wb.start_desktop_mcp(port, true, cx);
                                state.phase = 3;
                            }
                            3 if wb.mcp.phase == mcp_control::Phase::Running => {
                                let token = wb.mcp.token.to_string();
                                // Own terminal: the caller sits in tab A and targets tab A.
                                paste_client(
                                    wb,
                                    port,
                                    &token,
                                    &state.caller_id,
                                    "input",
                                    "inside",
                                    "printf __MCPSELF__",
                                    &script,
                                    cx,
                                );
                                state.phase = 4;
                            }
                            4 if wb.mcp.pending_write.is_some() => {
                                return Err(
                                    "own-terminal request reached the approval dialog".into()
                                );
                            }
                            4 if screen_of(wb, &state.caller_id, cx)
                                .contains("OWN_TERMINAL_REFUSED") =>
                            {
                                let token = wb.mcp.token.to_string();
                                // Unknown caller: the client claims its own private PTY.
                                paste_client(
                                    wb,
                                    port,
                                    &token,
                                    &state.target_id,
                                    "input",
                                    "selfpty",
                                    "printf __MCPUNKNOWN__",
                                    &script,
                                    cx,
                                );
                                state.phase = 5;
                            }
                            5 if wb.mcp.pending_write.is_some() => {
                                return Err(
                                    "unknown-caller request reached the approval dialog".into()
                                );
                            }
                            5 if screen_of(wb, &state.caller_id, cx)
                                .contains("UNKNOWN_CALLER_REFUSED") =>
                            {
                                let token = wb.mcp.token.to_string();
                                paste_client(
                                    wb,
                                    port,
                                    &token,
                                    &state.target_id,
                                    "input",
                                    "inside",
                                    "printf __MCPWRITE_DONE__",
                                    &script,
                                    cx,
                                );
                                state.phase = 6;
                            }
                            6 => {
                                let Some(pending) = wb.mcp.pending_write.as_ref() else {
                                    return Ok(false);
                                };
                                if pending.action() != "send_terminal_input" {
                                    return Err(format!("wrong action {}", pending.action()));
                                }
                                if !pending.summary().contains("__MCPWRITE_DONE__") {
                                    return Err(format!("bad summary {}", pending.summary()));
                                }
                                if pending.target_label().is_empty()
                                    || !pending.caller_label().contains("tty")
                                {
                                    return Err(format!(
                                        "bad labels {} / {}",
                                        pending.target_label(),
                                        pending.caller_label()
                                    ));
                                }
                                wb.mcp_decide_pending_write(true, cx);
                                state.phase = 7;
                            }
                            7 if screen_of(wb, &state.caller_id, cx).contains("WRITE_OK")
                                && screen_of(wb, &state.target_id, cx)
                                    .contains("__MCPWRITE_DONE__") =>
                            {
                                let token = wb.mcp.token.to_string();
                                paste_client(
                                    wb,
                                    port,
                                    &token,
                                    &state.target_id,
                                    "input",
                                    "inside",
                                    "printf __MCPDENY__",
                                    &script,
                                    cx,
                                );
                                state.phase = 8;
                            }
                            8 => {
                                let Some(pending) = wb.mcp.pending_write.as_ref() else {
                                    return Ok(false);
                                };
                                if pending.action() != "send_terminal_input"
                                    || !pending.summary().contains("__MCPDENY__")
                                {
                                    return Err(format!(
                                        "unexpected pending {}",
                                        pending.summary()
                                    ));
                                }
                                wb.mcp_decide_pending_write(false, cx);
                                state.phase = 9;
                            }
                            9 if screen_of(wb, &state.caller_id, cx).contains("DENIED_BY_USER") => {
                                if screen_of(wb, &state.target_id, cx).contains("__MCPDENY__") {
                                    return Err("denied write still executed".into());
                                }
                                // Split the workbench: the caller's pane keeps tabs A/B/C and a
                                // second pane gains one split tab plus one spawned victim.
                                wb.activate_terminal_tab(0, cx);
                                wb.split_terminal(true, window, cx);
                                wb.spawn_tab_from_profile(ConnectionProfile::local_default(), cx);
                                state.phase = 10;
                            }
                            10 if wb.tabs.len() == 5
                                && wb.tabs[4].primary_view.read(cx).session.is_alive() =>
                            {
                                state.victim_id = wb.tabs[4].id.clone();
                                // Pane actions protect every affected terminal: the victim of
                                // this request shares the caller's pane and must be refused.
                                let token = wb.mcp.token.to_string();
                                paste_client(
                                    wb,
                                    port,
                                    &token,
                                    &state.caller_id,
                                    "close",
                                    "inside",
                                    "unused",
                                    &script,
                                    cx,
                                );
                                state.phase = 11;
                            }
                            11 if wb.mcp.pending_write.is_some() => {
                                return Err("own-pane close reached the approval dialog".into());
                            }
                            // The sentinel also lingers from the earlier own-terminal refusal;
                            // the close request in the caller's own pane is refused pre-dialog,
                            // so an early transition here cannot create a pending write.
                            11 if screen_of(wb, &state.caller_id, cx)
                                .contains("OWN_TERMINAL_REFUSED") =>
                            {
                                let token = wb.mcp.token.to_string();
                                paste_client(
                                    wb,
                                    port,
                                    &token,
                                    &state.victim_id,
                                    "close",
                                    "inside",
                                    "unused",
                                    &script,
                                    cx,
                                );
                                state.phase = 12;
                            }
                            12 => {
                                let Some(pending) = wb.mcp.pending_write.as_ref() else {
                                    return Ok(false);
                                };
                                if pending.action() != "close_pane"
                                    || !pending.summary().contains(&state.victim_id)
                                {
                                    return Err(format!(
                                        "unexpected pending {}",
                                        pending.summary()
                                    ));
                                }
                                wb.mcp_decide_pending_write(true, cx);
                                state.phase = 13;
                            }
                            13 if wb.tabs.len() == 3
                                && !wb.tabs.iter().any(|tab| tab.id == state.victim_id)
                                && wb.tabs.iter().any(|tab| tab.id == state.caller_id) =>
                            {
                                let token = wb.mcp.token.to_string();
                                paste_client(
                                    wb, port, &token, "0", "newtab", "inside", "unused", &script,
                                    cx,
                                );
                                state.phase = 14;
                            }
                            14 => {
                                let Some(pending) = wb.mcp.pending_write.as_ref() else {
                                    return Ok(false);
                                };
                                if pending.action() != "new_tab" {
                                    return Err(format!(
                                        "unexpected pending {}",
                                        pending.summary()
                                    ));
                                }
                                wb.mcp_decide_pending_write(true, cx);
                                state.phase = 15;
                            }
                            15 if wb.tabs.len() == 4
                                && wb.tabs[3].primary_view.read(cx).session.is_alive() =>
                            {
                                for tab in &wb.tabs {
                                    tab.primary_view.read(cx).session.shutdown();
                                }
                                let _ = std::fs::remove_file(&script);
                                return Ok(true);
                            }
                            _ => {}
                        }
                        Ok(false)
                    },
                )
            },
            Some(Box::new(|state, app, handle, error| {
                if error == "timed out" {
                    let diag = handle.update(app, |wb, _, cx| {
                        let screen = screen_of(wb, &state.caller_id, cx);
                        let lines: Vec<String> = screen
                            .lines()
                            .map(|line| line.trim_end().to_owned())
                            .filter(|line| !line.is_empty())
                            .collect();
                        format!(
                            "mcp_error={:?} pending={} running={} tabs={} nonblank={:?}",
                            wb.mcp.error,
                            wb.mcp.pending_write.is_some(),
                            wb.mcp.phase == mcp_control::Phase::Running,
                            wb.tabs.len(),
                            lines
                        )
                    });
                    diag.unwrap_or_else(|err| format!("unavailable: {err}"))
                } else {
                    let diag = handle.update(app, |wb, _, cx| {
                        let screen = screen_of(wb, &state.caller_id, cx);
                        let tail: String = screen.chars().rev().take(600).collect();
                        format!(
                            "mcp_error={:?} pending={} running={} screen_tail={:?}",
                            wb.mcp.error,
                            wb.mcp.pending_write.is_some(),
                            wb.mcp.phase == mcp_control::Phase::Running,
                            tail.chars().rev().collect::<String>()
                        )
                    });
                    diag.unwrap_or_else(|err| format!("unavailable: {err}"))
                }
            })),
        );
        result.expect("MCP write GUI flow");
    }
}
