//! Bounded read adapter for the explicitly enabled MCP preview. Approved writes are routed to
//! the confirmation dialog and executor in `mcp_write`.
use super::*;
use serde_json::{Value, json};
use term_mcp::bridge::{ReadOperation, UiOperation, UiReceiver, UiRequest};

const MAX_ITEMS: usize = 256;
const MAX_LABEL_CHARS: usize = 256;
const MAX_SCREEN_BYTES: usize = 48 * 1024;

fn label(value: &str) -> String {
    value.chars().take(MAX_LABEL_CHARS).collect()
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

/// Window indexes and tree paths describe one snapshot only, not durable action identifiers.
fn split_layout(
    split: &TerminalSplit,
    budget: &mut usize,
    depth: usize,
    truncated: &mut bool,
) -> Value {
    if *budget == 0 || depth > 32 {
        *truncated = true;
        return Value::Null;
    }
    *budget -= 1;
    match split {
        TerminalSplit::Leaf { tab, tabs } => {
            let tab_ids: Vec<_> = tabs.iter().take(64).filter(|id| valid_id(id)).collect();
            if tabs.len() > 64 || tab_ids.len() < tabs.len().min(64) || !valid_id(tab) {
                *truncated = true;
            }
            let selected = valid_id(tab).then_some(tab.as_str());
            json!({"kind":"pane","selected":selected,"tabs":tab_ids})
        }
        TerminalSplit::Branch {
            vertical,
            ratio,
            first,
            second,
        } => json!({
            "kind":"split", "vertical":vertical, "ratio":ratio,
            "first":split_layout(first, budget, depth + 1, truncated),
            "second":split_layout(second, budget, depth + 1, truncated)
        }),
    }
}

impl Workbench {
    /// The owner must stop the network listener before dropping this receiver. No listener is
    /// started here. UI requests are checked for cancellation immediately before data access.
    #[cfg(test)]
    pub(in crate::shell) fn mcp_attach_read_bridge(receiver: UiReceiver, cx: &mut Context<Self>) {
        Self::mcp_attach_guarded_bridge(
            receiver,
            std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            0,
            cx,
        );
    }
    pub(in crate::shell) fn mcp_attach_guarded_bridge(
        mut receiver: UiReceiver,
        epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        use std::sync::atomic::Ordering;
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            while let Some(request) = receiver.recv().await {
                if !request.is_live() || epoch.load(Ordering::Acquire) != generation {
                    continue;
                }
                let updated = weak.update(cx, |wb, cx| {
                    if request.is_live() && epoch.load(Ordering::Acquire) == generation {
                        match request.operation.clone() {
                            UiOperation::Read(ReadOperation::ReadRecent { id, lines }) => {
                                wb.mcp_start_recent(
                                    request,
                                    id,
                                    lines,
                                    epoch.clone(),
                                    generation,
                                    cx,
                                );
                            }
                            UiOperation::Read(operation) => {
                                let value = wb.mcp_read(operation, cx);
                                if value.get("error").is_some() {
                                    let _ = request.reject();
                                } else {
                                    let _ = request.reply(value);
                                }
                            }
                            UiOperation::Write(operation, evidence) => {
                                wb.mcp_request_write(request, operation, evidence, cx);
                            }
                        }
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Resolve a unique live tab on any workspace. An ambiguous or closed tab is never usable.
    fn mcp_find_session(&self, id: &str, cx: &App) -> Result<TerminalSessionHandle, &'static str> {
        let mut found = None;
        for (index, window) in self.windows.iter().enumerate() {
            let tabs = if index == self.current_window {
                Some(&self.tabs)
            } else {
                window.state.as_ref().map(|state| &state.tabs)
            };
            for tab in tabs.into_iter().flatten().filter(|tab| tab.id == id) {
                if found.is_some() {
                    return Err("Ambiguous terminal");
                }
                found = Some(tab.primary_view.read(cx).session.clone());
            }
        }
        found.ok_or("Terminal not found")
    }
    /// Queue the bounded capture off the UI thread, then revalidate lock, server epoch, tab
    /// identity and session generation on the UI thread before delivering any terminal content.
    fn mcp_start_recent(
        &self,
        mut request: UiRequest,
        id: String,
        lines: usize,
        epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
        server_generation: u64,
        cx: &mut Context<Self>,
    ) {
        use std::sync::atomic::Ordering;
        if self.lock_state.lock_view.is_some()
            || self.lock_state.lock_broken
            || !request.is_live()
            || epoch.load(Ordering::Acquire) != server_generation
        {
            let _ = request.reject();
            return;
        }
        let Some(lease) = self
            .mcp_find_session(&id, cx)
            .ok()
            .and_then(|session| session.input_lease())
        else {
            let _ = request.reject();
            return;
        };
        let access_epoch = self.mcp.read_epoch.clone();
        let access_generation = access_epoch.load(Ordering::Acquire);
        let pending = lease.capture_recent(lines);
        cx.spawn(async move |weak: gpui::WeakEntity<Self>, cx| {
            let Some(result) = request.until_cancelled(pending.recv()).await else { return; };
            let _ = weak.update(cx, |wb, cx| {
                if !request.is_live() || epoch.load(Ordering::Acquire) != server_generation
                    || access_epoch.load(Ordering::Acquire) != access_generation
                    || wb.lock_state.lock_view.is_some() || wb.lock_state.lock_broken || !lease.is_current()
                    || !wb.mcp_find_session(&id, cx).is_ok_and(|session| lease.belongs_to(&session)) {
                    let _ = request.reject();
                    return;
                }
                match result {
                    Ok(Ok(value)) => { let _ = request.reply(json!({"id":id,"text":value.text,"scope":"recent","lines":value.rows,"truncated":value.truncated,"generation":lease.generation(),"access_generation":access_generation})); },
                    _ => { let _ = request.reject(); },
                }
            });
        }).detach();
    }

    /// Called only on the GPUI thread. Lock screen and ambiguous terminal identities fail closed.
    pub(in crate::shell) fn mcp_read(&self, op: ReadOperation, cx: &App) -> Value {
        if self.lock_state.lock_view.is_some() || self.lock_state.lock_broken {
            return json!({"error":"Workbench locked"});
        }
        match op {
            ReadOperation::ReadRecent { .. } => {
                json!({"error":"Recent capture requires async bridge"})
            }
            ReadOperation::ListWindows => {
                let mut budget = 256;
                let mut truncated = self.windows.len() > MAX_ITEMS;
                let windows: Vec<_> = self.windows.iter().take(MAX_ITEMS).enumerate().map(|(index, window)| {
                    let split = if index == self.current_window { self.terminal_split.as_ref() } else { window.state.as_ref().and_then(|s| s.terminal_split.as_ref()) };
                    let layout = split.map(|s| split_layout(s, &mut budget, 0, &mut truncated));
                    json!({"index":index,"name":label(&window.name),"active":index == self.current_window,"layout":layout})
                }).collect();
                json!({"windows":windows,"truncated":truncated,"identifiers":"snapshot-only"})
            }
            ReadOperation::ListTerminals => {
                let mut terminals = Vec::new();
                let mut truncated = false;
                'windows: for (index, window) in self.windows.iter().enumerate() {
                    let tabs = if index == self.current_window {
                        Some(&self.tabs)
                    } else {
                        window.state.as_ref().map(|s| &s.tabs)
                    };
                    for tab in tabs.into_iter().flatten() {
                        if !valid_id(&tab.id) {
                            truncated = true;
                            continue;
                        }
                        if terminals.len() == MAX_ITEMS {
                            truncated = true;
                            break 'windows;
                        }
                        let session = &tab.primary_view.read(cx).session;
                        terminals.push(json!({"id":tab.id,"title":label(&tab.title),"workspace":index,"online":session.is_alive()}));
                    }
                }
                json!({"terminals":terminals,"truncated":truncated})
            }
            operation @ (ReadOperation::ReadTerminal { .. }
            | ReadOperation::ReadVisibleRows { .. }
            | ReadOperation::AgentStatus { .. }) => {
                let (id, is_agent_status, visible_rows) = match operation {
                    ReadOperation::ReadTerminal { id } => (id, false, None),
                    ReadOperation::ReadVisibleRows { id, lines } => (id, false, Some(lines)),
                    ReadOperation::AgentStatus { id } => (id, true, None),
                    _ => unreachable!(),
                };
                let session = match self.mcp_find_session(&id, cx) {
                    Ok(session) => session,
                    Err(error) => return json!({"error":error}),
                };
                let lease = session.input_lease();
                if is_agent_status {
                    let Some(lease) = lease else {
                        return json!({"error":"Session unavailable"});
                    };
                    let agent = session
                        .agent_status()
                        .map(|agent| json!({"id":agent.id,"name":agent.name,"state":agent.state}));
                    if !lease.is_current() {
                        return json!({"error":"Session changed"});
                    }
                    return json!({"id":id,"generation":lease.generation(),"access_generation":self.mcp.read_epoch.load(std::sync::atomic::Ordering::Acquire),"agent":agent});
                }
                let snapshot = session.snapshot();
                if lease.as_ref().is_some_and(|lease| !lease.is_current()) {
                    return json!({"error":"Session changed"});
                }
                let generation = lease.as_ref().map(|lease| lease.generation());
                let mut text = String::new();
                let mut truncated = false;
                let skip =
                    visible_rows.map_or(0, |count| snapshot.rows.len().saturating_sub(count));
                for row in snapshot.rows.iter().skip(skip) {
                    for ch in row.text.chars().chain(std::iter::once('\n')) {
                        if text.len() + ch.len_utf8() > MAX_SCREEN_BYTES {
                            truncated = true;
                            break;
                        }
                        text.push(ch);
                    }
                    if truncated {
                        break;
                    }
                }
                if lease.as_ref().is_some_and(|lease| !lease.is_current()) {
                    return json!({"error":"Session changed"});
                }
                json!({"id":id,"text":text,"scope":"viewport","truncated":truncated,"generation":generation,"access_generation":self.mcp.read_epoch.load(std::sync::atomic::Ordering::Acquire)})
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn layout_is_bounded_and_contains_pane_tabs() {
        let tree = TerminalSplit::Branch {
            vertical: true,
            ratio: 0.5,
            first: Box::new(TerminalSplit::leaf("first".into())),
            second: Box::new(TerminalSplit::leaf("second".into())),
        };
        let mut budget = 3;
        let mut truncated = false;
        let value = split_layout(&tree, &mut budget, 0, &mut truncated);
        assert_eq!(value["first"]["selected"], "first");
        assert_eq!(value["second"]["tabs"][0], "second");
        assert!(!truncated);
        let mut budget = 1;
        split_layout(&tree, &mut budget, 0, &mut truncated);
        assert!(truncated);
    }

    #[test]
    #[ignore = "requires isolated X11 and a real local PTY"]
    fn real_http_reaches_workbench_and_respects_lock() {
        use std::io::{Read, Write};
        use std::sync::mpsc;
        use term_mcp::{McpConfig, bridge::UiBridge, runtime::McpRuntime};
        const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEF";
        let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = reserved.local_addr().unwrap().port();
        drop(reserved);
        let config = McpConfig {
            enabled: true,
            port,
            token: TOKEN.into(),
            allow_write: false,
        };
        let (bridge, receiver) = UiBridge::new();
        let mut runtime = McpRuntime::start(config, bridge).unwrap();
        let (tx, rx) = mpsc::channel();
        fn http(port: u16, body: String) -> Result<String, String> {
            let mut stream =
                std::net::TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
            stream
                .set_read_timeout(Some(Duration::from_secs(8)))
                .map_err(|e| e.to_string())?;
            write!(stream, "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string())?;
            let mut response = String::new();
            stream
                .read_to_string(&mut response)
                .map_err(|e| e.to_string())?;
            Ok(response)
        }
        let result = super::super::gui_tests::run_gui_phases(
            200,
            Duration::from_millis(100),
            |_| {},
            WindowOptions {
                show: true,
                ..Default::default()
            },
            |_, cx| {
                let wb = cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx));
                wb.update(cx, |_, cx| Workbench::mcp_attach_read_bridge(receiver, cx));
                wb
            },
            (0u32, String::new(), tx, rx),
            "timed out".to_owned(),
            Some(Box::new(|(phase, _, _, _)| *phase)),
            move |(phase, id, tx, rx), app, handle| {
                super::super::gui_tests::update_workbench(
                    handle,
                    app,
                    |wb, _, cx| -> Result<bool, String> {
                        match *phase {
                            0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                                *id = wb.tabs[0].id.clone();
                                wb.tabs[0]
                                    .primary_view
                                    .read(cx)
                                    .session
                                    .send_raw(b"printf 'MCP_%s\\n' 'HTTP_FIXTURE_9728'\r".to_vec());
                                *phase = 1;
                            }
                            1
                                if wb.mcp_read(
                                    ReadOperation::ReadTerminal { id: id.clone() },
                                    cx,
                                )["text"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .contains("MCP_HTTP_FIXTURE_9728") =>
                            {
                                let id = id.clone();
                                let tx = tx.clone();
                                std::thread::spawn(move || {
                                    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_terminal","arguments":{"terminal":id}}}).to_string();
                                    let _ = tx.send(http(port, body));
                                });
                                *phase = 2;
                            }
                            2 => {
                                if let Ok(response) = rx.try_recv() {
                                    let response = response?;
                                    if !response.contains("200 OK")
                                        || !response.contains("MCP_HTTP_FIXTURE_9728")
                                    {
                                        return Err(format!("bad response: {response}"));
                                    }
                                    let id = id.clone();
                                    let tx = tx.clone();
                                    std::thread::spawn(move || {
                                        let body = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"wait_for_output","arguments":{"terminal":id,"regex":"MCP_HTTP_FIXTURE_[0-9]+","timeout_ms":1000}}}).to_string();
                                        let _ = tx.send(http(port, body));
                                    });
                                    *phase = 3;
                                }
                            }
                            3 => {
                                if let Ok(response) = rx.try_recv() {
                                    let response = response?;
                                    if !response.contains("MCP_HTTP_FIXTURE_9728")
                                        || !response.contains("\"isError\":false")
                                    {
                                        return Err(format!("wait failed: {response}"));
                                    }
                                    wb.tabs[0].primary_view.read(cx).session.send_raw(b"i=1; while [ $i -le 90 ]; do printf 'REC_%03d\\n' \"$i\"; i=$((i+1)); done\r".to_vec());
                                    *phase = 30;
                                }
                            }
                            30 => {
                                let visible =
                                    wb.mcp_read(ReadOperation::ReadTerminal { id: id.clone() }, cx);
                                let text = visible["text"].as_str().unwrap_or_default();
                                if text.contains("REC_090")
                                    && !text.contains("MCP_HTTP_FIXTURE_9728")
                                {
                                    let limited = wb.mcp_read(
                                        ReadOperation::ReadVisibleRows {
                                            id: id.clone(),
                                            lines: 3,
                                        },
                                        cx,
                                    );
                                    let tail = limited["text"].as_str().unwrap_or_default();
                                    if !tail.contains("REC_090")
                                        || tail.contains("REC_001")
                                        || tail.lines().count() > 3
                                    {
                                        return Err(format!("wrong visible row limit: {limited}"));
                                    }
                                    let id = id.clone();
                                    let tx = tx.clone();
                                    std::thread::spawn(move || {
                                        let body = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_terminal","arguments":{"terminal":id,"source":"recent","lines":150}}}).to_string();
                                        let _ = tx.send(http(port, body));
                                    });
                                    *phase = 31;
                                }
                            }
                            31 => {
                                if let Ok(response) = rx.try_recv() {
                                    let response = response?;
                                    if !response.contains("MCP_HTTP_FIXTURE_9728")
                                        || !response.contains("REC_090")
                                        || !response.contains("\"isError\":false")
                                    {
                                        return Err(format!("recent history failed: {response}"));
                                    }
                                    let id = id.clone();
                                    let tx = tx.clone();
                                    std::thread::spawn(move || {
                                        let body = json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"wait_for_output","arguments":{"terminal":id,"source":"recent","lines":150,"match":"MCP_HTTP_FIXTURE_9728","timeout_ms":1000}}}).to_string();
                                        let _ = tx.send(http(port, body));
                                    });
                                    *phase = 32;
                                }
                            }
                            32 => {
                                if let Ok(response) = rx.try_recv() {
                                    let response = response?;
                                    if !response.contains("MCP_HTTP_FIXTURE_9728")
                                        || !response.contains("\"isError\":false")
                                    {
                                        return Err(format!("recent wait failed: {response}"));
                                    }
                                    let id = id.clone();
                                    let tx = tx.clone();
                                    std::thread::spawn(move || {
                                        let body = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"wait_for_output","arguments":{"terminal":id,"match":"NEVER_MATCH_9972","timeout_ms":3000}}}).to_string();
                                        let _ = tx.send(http(port, body));
                                    });
                                    *phase = 4;
                                }
                            }
                            4 => {
                                wb.lock_state.lock_view = Some(LockView::Locked);
                                *phase = 5;
                            }
                            5 => {
                                if let Ok(response) = rx.try_recv() {
                                    let response = response?;
                                    if !response.contains("Terminal unavailable or access denied")
                                        || !response.contains("\"isError\":true")
                                        || response.contains("MCP_HTTP_FIXTURE_9728")
                                    {
                                        return Err(format!("locked HTTP leaked data: {response}"));
                                    }
                                    let id = id.clone();
                                    let tx = tx.clone();
                                    std::thread::spawn(move || {
                                        let body = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"read_terminal","arguments":{"terminal":id,"source":"recent","lines":150}}}).to_string();
                                        let _ = tx.send(http(port, body));
                                    });
                                    *phase = 6;
                                }
                            }
                            6 => {
                                if let Ok(response) = rx.try_recv() {
                                    let response = response?;
                                    if !response.contains("Desktop request failed")
                                        || !response.contains("\"isError\":true")
                                        || response.contains("MCP_HTTP_FIXTURE_9728")
                                    {
                                        return Err(format!(
                                            "locked recent leaked data: {response}"
                                        ));
                                    }
                                    wb.lock_state.lock_view = None;
                                    for tab in &wb.tabs {
                                        tab.primary_view.read(cx).session.shutdown();
                                    }
                                    return Ok(true);
                                }
                            }
                            _ => {}
                        }
                        Ok(false)
                    },
                )
            },
            None,
        );
        runtime.shutdown().unwrap();
        result.expect("MCP HTTP GUI integration");
    }

    #[test]
    #[ignore = "requires isolated X11 and a real local PTY"]
    fn recent_capture_is_revoked_by_lock_even_after_unlock() {
        use std::io::{Read, Write};
        use std::sync::{atomic::AtomicU64, mpsc};
        use term_mcp::{
            McpConfig,
            bridge::{UiBridge, UiOperation},
            runtime::McpRuntime,
        };
        const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEF";
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        drop(socket);
        let (bridge, mut requests) = UiBridge::new();
        let mut runtime = McpRuntime::start(
            McpConfig {
                enabled: true,
                port,
                token: TOKEN.into(),
                allow_write: false,
            },
            bridge,
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let server_epoch = Arc::new(AtomicU64::new(0));
        let result = super::super::gui_tests::run_gui_phases(
            200,
            Duration::from_millis(50),
            |_| {},
            WindowOptions {
                show: true,
                ..Default::default()
            },
            |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            (0u32, String::new()),
            "timed out".to_owned(),
            Some(Box::new(|(phase, _)| *phase)),
            move |(phase, id), app, handle| {
                super::super::gui_tests::update_workbench(
                    handle,
                    app,
                    |wb, window, cx| -> Result<bool, String> {
                        match *phase {
                            0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                                *id = wb.tabs[0].id.clone();
                                wb.tabs[0].primary_view.read(cx).session.send_raw(
                                    b"printf 'MCP_%s\\n' 'REVOCATION_SECRET_991'\r".to_vec(),
                                );
                                *phase = 1;
                            }
                            1
                                if wb.mcp_read(
                                    ReadOperation::ReadTerminal { id: id.clone() },
                                    cx,
                                )["text"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .contains("MCP_REVOCATION_SECRET_991") =>
                            {
                                let tx = tx.clone();
                                let id = id.clone();
                                std::thread::spawn(move || {
                                    let response = (|| -> Result<String, String> {
                                        let mut socket =
                                            std::net::TcpStream::connect(("127.0.0.1", port))
                                                .map_err(|e| e.to_string())?;
                                        socket
                                            .set_read_timeout(Some(Duration::from_secs(8)))
                                            .map_err(|e| e.to_string())?;
                                        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_terminal","arguments":{"terminal":id,"source":"recent","lines":100}}}).to_string();
                                        write!(socket, "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).map_err(|e| e.to_string())?;
                                        let mut result = String::new();
                                        socket
                                            .read_to_string(&mut result)
                                            .map_err(|e| e.to_string())?;
                                        Ok(result)
                                    })();
                                    let _ = tx.send(response);
                                });
                                *phase = 2;
                            }
                            2 => {
                                if let Ok(request) = requests.try_recv() {
                                    let UiOperation::Read(ReadOperation::ReadRecent {
                                        id: request_id,
                                        lines,
                                    }) = request.operation.clone()
                                    else {
                                        return Err("wrong operation".into());
                                    };
                                    wb.mcp_start_recent(
                                        request,
                                        request_id,
                                        lines,
                                        server_epoch.clone(),
                                        0,
                                        cx,
                                    );
                                    // The async completion cannot run until this update ends. Trigger a real
                                    // lock transition and unlock before it resumes, testing the epoch guard.
                                    wb.request_lock(window, cx);
                                    if wb.lock_state.lock_view.is_none() {
                                        return Err("lock did not activate".into());
                                    }
                                    wb.lock_state.lock_view = None;
                                    *phase = 3;
                                }
                            }
                            3 => {
                                if let Ok(response) = rx.try_recv() {
                                    let response = response?;
                                    if !response.contains("\"isError\":true")
                                        || response.contains("MCP_REVOCATION_SECRET_991")
                                    {
                                        return Err(format!(
                                            "revoked recent response leaked: {response}"
                                        ));
                                    }
                                    for tab in &wb.tabs {
                                        tab.primary_view.read(cx).session.shutdown();
                                    }
                                    return Ok(true);
                                }
                            }
                            _ => {}
                        }
                        Ok(false)
                    },
                )
            },
            None,
        );
        runtime.shutdown().unwrap();
        result.expect("recent lock revocation");
    }

    #[test]
    #[ignore = "requires isolated X11 and a real local PTY"]
    fn reads_real_viewport_across_workspaces_and_refuses_locked_access() {
        let result = super::super::gui_tests::run_gui_phases(
            150,
            Duration::from_millis(100),
            |_| {},
            WindowOptions {
                show: true,
                ..Default::default()
            },
            |_, cx| cx.new(|cx| Workbench::new(MetroThemeMode::Dark, true, cx)),
            (0u32, String::new()),
            "timed out".to_owned(),
            Some(Box::new(|(phase, _)| *phase)),
            move |(phase, first_id), app, handle| {
                super::super::gui_tests::update_workbench(
                    handle,
                    app,
                    |wb, window, cx| -> Result<bool, String> {
                        match *phase {
                            0 if wb.tabs[0].primary_view.read(cx).session.is_alive() => {
                                *first_id = wb.tabs[0].id.clone();
                                wb.tabs[0].primary_view.read(cx).session.send_raw(
                                    b"printf 'MCP_%s\\n' 'VIEWPORT_FIXTURE_1483'\r".to_vec(),
                                );
                                *phase = 1;
                            }
                            1 => {
                                let read = wb.mcp_read(
                                    ReadOperation::ReadTerminal {
                                        id: first_id.clone(),
                                    },
                                    cx,
                                );
                                if !read["text"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .contains("MCP_VIEWPORT_FIXTURE_1483")
                                {
                                    return Ok(false);
                                }
                                wb.new_window(window, cx);
                                *phase = 2;
                            }
                            2 => {
                                let listing = wb.mcp_read(ReadOperation::ListTerminals, cx);
                                if listing["terminals"].as_array().map_or(0, Vec::len) != 2 {
                                    return Err(format!("bad listing: {listing}"));
                                }
                                let windows = wb.mcp_read(ReadOperation::ListWindows, cx);
                                if windows["windows"].as_array().map_or(0, Vec::len) != 2 {
                                    return Err(format!("bad windows: {windows}"));
                                }
                                let read = wb.mcp_read(
                                    ReadOperation::ReadTerminal {
                                        id: first_id.clone(),
                                    },
                                    cx,
                                );
                                if !read["text"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .contains("MCP_VIEWPORT_FIXTURE_1483")
                                {
                                    return Err("inactive workspace lost viewport".into());
                                }
                                if wb.mcp_read(
                                    ReadOperation::ReadTerminal {
                                        id: "missing".into(),
                                    },
                                    cx,
                                )["error"]
                                    != "Terminal not found"
                                {
                                    return Err("missing target not rejected".into());
                                }
                                wb.lock_state.lock_view = Some(LockView::Locked);
                                if wb.mcp_read(ReadOperation::ListTerminals, cx)["error"]
                                    != "Workbench locked"
                                    || wb.mcp_read(
                                        ReadOperation::ReadTerminal {
                                            id: first_id.clone(),
                                        },
                                        cx,
                                    )["error"]
                                        != "Workbench locked"
                                {
                                    return Err("locked access permitted".into());
                                }
                                wb.lock_state.lock_view = None;
                                for w in &wb.windows {
                                    if let Some(state) = &w.state {
                                        for t in &state.tabs {
                                            t.primary_view.read(cx).session.shutdown();
                                        }
                                    }
                                }
                                for t in &wb.tabs {
                                    t.primary_view.read(cx).session.shutdown();
                                }
                                return Ok(true);
                            }
                            _ => {}
                        }
                        Ok(false)
                    },
                )
            },
            None,
        );
        result.expect("MCP workbench read");
    }
}
