//! Opt-in, bounded JSON-RPC transport for the desktop preview. Reads answer directly;
//! writes require caller observation, per-action approval and UI-side revalidation.
use crate::{
    MAX_BODY_BYTES, McpConfig, authorize_request,
    bridge::{BridgeError, ReadOperation, UiBridge, WriteOperation},
};
use axum::{
    Router,
    body::Bytes,
    extract::Request,
    extract::{ConnectInfo, DefaultBodyLimit, Query, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    convert::Infallible,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio_stream::wrappers::ReceiverStream;

const MAX_CLIENTS: usize = 32;
const EVENT_QUEUE: usize = 4;
const MAX_CONCURRENT_REQUESTS: usize = 16;
const PROTOCOL: &str = "2025-06-18";
struct Shared {
    config: McpConfig,
    server_addr: SocketAddr,
    sessions: Mutex<HashMap<String, mpsc::Sender<String>>>,
    bridge: Option<UiBridge>,
    request_slots: Semaphore,
    stopped: watch::Sender<bool>,
}

/// Explicitly started server. No listener is started by default or on import.
pub struct McpServer {
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<()>,
    stopped: watch::Sender<bool>,
}
impl McpServer {
    pub async fn start(config: McpConfig) -> Result<Self, String> {
        Self::start_with_optional_bridge(config, None).await
    }
    /// The bridge is explicitly provided by an owner. Write tools exist only when
    /// `config.allow_write` is set by an explicit user action in the desktop settings.
    pub async fn start_with_bridge(config: McpConfig, bridge: UiBridge) -> Result<Self, String> {
        Self::start_with_optional_bridge(config, Some(bridge)).await
    }
    async fn start_with_optional_bridge(
        config: McpConfig,
        bridge: Option<UiBridge>,
    ) -> Result<Self, String> {
        config.validate().map_err(str::to_owned)?;
        if !config.enabled {
            return Err("MCP is disabled".into());
        }
        let listener = tokio::net::TcpListener::bind(config.bind_address())
            .await
            .map_err(|e| e.to_string())?;
        let server_addr = listener
            .local_addr()
            .map_err(|e| format!("listener address unavailable: {e}"))?;
        let (stopped, _) = watch::channel(false);
        let shared = Arc::new(Shared {
            config,
            server_addr,
            sessions: Mutex::new(HashMap::new()),
            bridge,
            request_slots: Semaphore::new(MAX_CONCURRENT_REQUESTS),
            stopped: stopped.clone(),
        });
        let app = Router::new()
            .route("/mcp", post(streamable))
            .route("/sse", get(sse))
            .route("/messages", post(message))
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .layer(middleware::from_fn_with_state(shared.clone(), gate))
            .with_state(shared);
        let (stop, rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
        });
        Ok(Self {
            stop: Some(stop),
            task,
            stopped,
        })
    }
    /// Resolves if the serving task exits unexpectedly, allowing an owner to update UI state.
    pub(crate) async fn terminated(&mut self) {
        let _ = (&mut self.task).await;
    }
    /// Disable existing requests, end SSE streams and stop accepting connections.
    pub fn shutdown(&mut self) {
        self.stopped.send_replace(true);
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}
impl Drop for McpServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn wait_stopped(mut stopped: watch::Receiver<bool>) {
    if !*stopped.borrow() {
        let _ = stopped.changed().await;
    }
}

async fn gate(State(shared): State<Arc<Shared>>, request: Request, next: Next) -> Response {
    if *shared.stopped.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    if !peer.is_some_and(|peer| permitted(&shared, peer, request.headers())) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(_permit) = shared.request_slots.try_acquire() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    tokio::select! {
        biased;
        () = wait_stopped(shared.stopped.subscribe()) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        result = tokio::time::timeout(Duration::from_secs(10), next.run(request)) => match result {
            Ok(response) => response,
            Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
        },
    }
}

fn permitted(shared: &Shared, peer: SocketAddr, headers: &HeaderMap) -> bool {
    authorize_request(&shared.config, peer, headers)
}
fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn tool_result(result: Result<Value, String>) -> Value {
    match result {
        Ok(value) => json!({"content":[{"type":"text","text":value.to_string()}],"isError":false}),
        Err(err) => json!({"content":[{"type":"text","text":err}],"isError":true}),
    }
}
async fn rpc(
    body: &[u8],
    bridge: Option<&UiBridge>,
    peer: Option<SocketAddr>,
    server: SocketAddr,
    allow_write: bool,
) -> Option<Value> {
    let value: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return Some(error(Value::Null, -32700, "Parse error")),
    };
    let Some(obj) = value.as_object() else {
        return Some(error(Value::Null, -32600, "Invalid Request"));
    };
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || !matches!(id, Value::Null | Value::String(_) | Value::Number(_))
        || id.as_str().is_some_and(|s| s.len() > 256)
    {
        return Some(error(Value::Null, -32600, "Invalid Request"));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // JSON-RPC responses to server requests have no method. This server currently sends none;
        // still accept well-formed response envelopes without generating a response to a response.
        if obj.contains_key("id") && (obj.contains_key("result") ^ obj.contains_key("error")) {
            return None;
        }
        return Some(error(id, -32600, "Invalid Request"));
    };
    if !obj.contains_key("id") {
        return None;
    }
    let result = match method {
        "initialize" => {
            let Some(params) = obj.get("params").and_then(Value::as_object) else {
                return Some(error(id, -32602, "Invalid initialize parameters"));
            };
            let valid = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .is_some_and(|v| !v.is_empty() && v.len() <= 64)
                && params.get("capabilities").is_some_and(Value::is_object)
                && params
                    .get("clientInfo")
                    .and_then(Value::as_object)
                    .is_some_and(|info| {
                        ["name", "version"].iter().all(|field| {
                            info.get(*field)
                                .and_then(Value::as_str)
                                .is_some_and(|v| !v.is_empty() && v.len() <= 256)
                        })
                    });
            if !valid {
                return Some(error(id, -32602, "Invalid initialize parameters"));
            }
            // This foundation advertises only one version and returns it when a client asks
            // for another version; the client decides whether it can continue.
            json!({"protocolVersion":PROTOCOL,"capabilities":{"tools":{}},"serverInfo":{"name":"metroterm-gpui","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => {
            if bridge.is_some() {
                let mut tools = vec![
                    json!({"name":"list_terminals","description":"List terminal sessions","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
                    json!({"name":"list_windows","description":"List workspaces and panes","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
                    json!({"name":"read_terminal","description":"Read bounded visible viewport rows (default) or newest retained physical rows with source=recent.","inputSchema":{"type":"object","properties":{"terminal":{"type":"string","minLength":1,"maxLength":256},"source":{"type":"string","enum":["visible","recent"],"default":"visible"},"lines":{"type":"integer","minimum":1,"maximum":2000,"default":120}},"required":["terminal"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
                    json!({"name":"wait_for_output","description":"Wait up to five seconds for a literal or regex match in the visible viewport (default) or explicitly selected bounded recent retained rows; requires an online session.","inputSchema":{"type":"object","properties":{"terminal":{"type":"string","minLength":1,"maxLength":256},"match":{"type":"string","minLength":1,"maxLength":256},"regex":{"type":"string","minLength":1,"maxLength":256},"timeout_ms":{"type":"integer","minimum":0,"maximum":5000,"default":3000},"source":{"type":"string","enum":["visible","recent"]},"lines":{"type":"integer","minimum":1,"maximum":2000}},"required":["terminal"],"oneOf":[{"required":["match"]},{"required":["regex"]}],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
                    json!({"name":"agent_wait","description":"Wait up to five seconds for the detected agent state. Detection is heuristic; an absent agent or changed connection fails.","inputSchema":{"type":"object","properties":{"terminal":{"type":"string","minLength":1,"maxLength":256},"until":{"type":"array","items":{"type":"string","enum":["idle","working","blocked","done","unknown"]},"minItems":1,"maxItems":5,"uniqueItems":true},"timeout_ms":{"type":"integer","minimum":0,"maximum":5000,"default":3000}},"required":["terminal"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
                ];
                if allow_write {
                    tools.push(json!({"name":"send_terminal_input","description":"Paste literal text into a terminal, optionally followed by Enter. Requires an identifiable caller and an explicit per-action approval in the desktop UI; writing to the caller's own terminal is always refused.","inputSchema":{"type":"object","properties":{"terminal":{"type":"string","minLength":1,"maxLength":256},"text":{"type":"string","minLength":1,"maxLength":4096},"submit":{"type":"boolean","default":false}},"required":["terminal","text"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true}}));
                    tools.push(json!({"name":"close_pane","description":"Close the pane containing the identified terminal after an explicit per-action approval in the desktop UI. All tabs of that pane are closed and their sessions end.","inputSchema":{"type":"object","properties":{"terminal":{"type":"string","minLength":1,"maxLength":256}},"required":["terminal"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true}}));
                    tools.push(json!({"name":"new_tab","description":"Open a new local-shell tab in the identified workspace window after an explicit per-action approval in the desktop UI. The window keeps its identity; existing tabs are untouched.","inputSchema":{"type":"object","properties":{"window":{"type":"integer","minimum":0,"maximum":63}},"required":["window"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true}}));
                }
                json!({"tools":tools})
            } else {
                json!({"tools":[]})
            }
        }
        "tools/call" if bridge.is_some() => {
            let params = obj.get("params").and_then(Value::as_object);
            let name = params.and_then(|p| p.get("name")).and_then(Value::as_str);
            let args = params
                .and_then(|p| p.get("arguments"))
                .and_then(Value::as_object);
            if name == Some("agent_wait") {
                let Some(query) = args.and_then(crate::agent_wait::AgentWait::parse) else {
                    return Some(error(id, -32602, "Invalid tool or arguments"));
                };
                let result =
                    tool_result(query.execute(bridge.unwrap()).await.map_err(str::to_owned));
                return Some(json!({"jsonrpc":"2.0","id":id,"result":result}));
            }
            if name == Some("wait_for_output") {
                let Some(query) = args.and_then(crate::wait::WaitQuery::parse) else {
                    return Some(error(id, -32602, "Invalid tool or arguments"));
                };
                let result = tool_result(
                    query
                        .execute(bridge.unwrap())
                        .await
                        .map_err(|err| err.message().to_owned()),
                );
                return Some(json!({"jsonrpc":"2.0","id":id,"result":result}));
            }
            if matches!(
                name,
                Some("send_terminal_input") | Some("close_pane") | Some("new_tab")
            ) {
                return Some(
                    write_dispatch(id, name, args, bridge.unwrap(), peer, server, allow_write)
                        .await,
                );
            }
            let operation = match (name, args) {
                (Some("list_terminals"), Some(a)) if a.is_empty() => {
                    Some(ReadOperation::ListTerminals)
                }
                (Some("list_windows"), Some(a)) if a.is_empty() => Some(ReadOperation::ListWindows),
                (Some("read_terminal"), Some(a))
                    if a.keys()
                        .all(|k| matches!(k.as_str(), "terminal" | "source" | "lines")) =>
                {
                    let target = a.get("terminal").and_then(Value::as_str);
                    let source = match a.get("source") {
                        None => Some("visible"),
                        Some(value) => value.as_str(),
                    };
                    match (target, source) {
                        (Some(id), Some("visible")) => match a.get("lines") {
                            None => Some(ReadOperation::ReadTerminal { id: id.to_owned() }),
                            Some(value) => value
                                .as_u64()
                                .and_then(|n| usize::try_from(n).ok())
                                .filter(|n| (1..=2000).contains(n))
                                .map(|lines| ReadOperation::ReadVisibleRows {
                                    id: id.to_owned(),
                                    lines,
                                }),
                        },
                        (Some(id), Some("recent")) => {
                            let lines = match a.get("lines") {
                                None => Some(120),
                                Some(value) => value.as_u64().and_then(|n| usize::try_from(n).ok()),
                            };
                            lines.filter(|n| (1..=2000).contains(n)).map(|lines| {
                                ReadOperation::ReadRecent {
                                    id: id.to_owned(),
                                    lines,
                                }
                            })
                        }
                        _ => None,
                    }
                }
                _ => None,
            };
            let Some(operation) = operation else {
                return Some(error(id, -32602, "Invalid tool or arguments"));
            };
            tool_result(
                bridge
                    .unwrap()
                    .request(operation)
                    .await
                    .map_err(|_| "Desktop request failed or timed out".to_owned()),
            )
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
/// Fail-closed desktop write path: parse, observe the caller on this exact connection, then hand
/// the request to the UI, which owns confirmation, target revalidation and execution.
async fn write_dispatch(
    id: Value,
    name: Option<&str>,
    args: Option<&serde_json::Map<String, Value>>,
    bridge: &UiBridge,
    peer: Option<SocketAddr>,
    server: SocketAddr,
    allow_write: bool,
) -> Value {
    if !allow_write {
        return error(id, -32602, "Writes are disabled");
    }
    let operation = match (name, args) {
        (Some("send_terminal_input"), Some(a))
            if a.keys()
                .all(|k| matches!(k.as_str(), "terminal" | "text" | "submit")) =>
        {
            let target = a.get("terminal").and_then(Value::as_str);
            let text = a.get("text").and_then(Value::as_str);
            let submit = match a.get("submit") {
                None | Some(Value::Bool(false)) => false,
                Some(Value::Bool(true)) => true,
                _ => return error(id, -32602, "Invalid tool or arguments"),
            };
            match (target, text) {
                (Some(id_field), Some(text)) => Some(WriteOperation::SendInput {
                    id: id_field.to_owned(),
                    text: text.to_owned(),
                    submit,
                }),
                _ => None,
            }
        }
        (Some("close_pane"), Some(a)) if a.keys().all(|k| k == "terminal") => a
            .get("terminal")
            .and_then(Value::as_str)
            .map(|id| WriteOperation::ClosePane { id: id.to_owned() }),
        (Some("new_tab"), Some(a)) if a.keys().all(|k| k == "window") => a
            .get("window")
            .and_then(Value::as_u64)
            .and_then(|w| usize::try_from(w).ok())
            .map(|window| WriteOperation::NewTab { window }),
        _ => None,
    };
    let Some(operation) = operation else {
        return error(id, -32602, "Invalid tool or arguments");
    };
    let Some(caller) = peer.and_then(|peer| crate::caller::observe_direct_caller(peer, server))
    else {
        return error(
            id,
            -32602,
            "Caller identity is unavailable on this connection; desktop writes are refused",
        );
    };
    let failure = |text: &str| json!({"content":[{"type":"text","text":text}],"isError":true});
    match bridge.request_write(operation, Some(caller.clone())).await {
        Ok(value) => {
            let failed = value.get("ok").and_then(Value::as_bool) != Some(true);
            if !crate::caller::evidence_still_matches(&caller) {
                return failure(
                    "The caller's connection or process changed during approval; the desktop reply is discarded and the action may already have been applied",
                );
            }
            json!({"content":[{"type":"text","text":value.to_string()}],"isError":failed})
        }
        Err(BridgeError::Invalid) => failure("Invalid write arguments"),
        Err(BridgeError::Busy) => failure("The desktop UI is busy; retry later"),
        Err(BridgeError::TimedOut) => failure("Approval timed out; nothing was written"),
        Err(BridgeError::Rejected) | Err(BridgeError::Unavailable) => {
            failure("The desktop refused or revoked the write request")
        }
        Err(BridgeError::TooLarge) => failure("The desktop reply was too large"),
    }
}
fn bounded_response(value: Value) -> Value {
    if value.to_string().len() <= crate::MAX_RESPONSE_BYTES {
        return value;
    }
    error(
        value.get("id").cloned().unwrap_or(Value::Null),
        -32000,
        "Response too large",
    )
}
async fn streamable(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !permitted(&shared, peer, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let server = shared.server_addr;
    match rpc(
        &body,
        shared.bridge.as_ref(),
        Some(peer),
        server,
        shared.config.allow_write,
    )
    .await
    {
        Some(value) => (StatusCode::OK, axum::Json(bounded_response(value))).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}
struct SessionCleanup {
    id: String,
    shared: Arc<Shared>,
}
impl Drop for SessionCleanup {
    fn drop(&mut self) {
        if let Ok(mut sessions) = self.shared.sessions.lock() {
            sessions.remove(&self.id);
        }
    }
}
async fn sse(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !permitted(&shared, peer, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let id = match McpConfig::generate_token() {
        Ok(id) => id,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let (tx, rx) = mpsc::channel(EVENT_QUEUE);
    {
        let Ok(mut sessions) = shared.sessions.lock() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        if sessions.len() >= MAX_CLIENTS {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        sessions.insert(id.clone(), tx.clone());
    }
    if tx
        .try_send(format!("endpoint\n/messages?sessionId={id}"))
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let stopped = shared.stopped.subscribe();
    let guard = SessionCleanup { id, shared };
    let stream = ReceiverStream::new(rx)
        .map(move |payload| {
            let _ = &guard;
            let (kind, data) = payload
                .split_once('\n')
                .unwrap_or(("message", payload.as_str()));
            Ok::<Event, Infallible>(Event::default().event(kind).data(data))
        })
        .take_until(wait_stopped(stopped));
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionQuery {
    session_id: String,
}
async fn message(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<SessionQuery>,
    body: Bytes,
) -> Response {
    if !permitted(&shared, peer, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let tx = shared
        .sessions
        .lock()
        .ok()
        .and_then(|sessions| sessions.get(&query.session_id).cloned());
    let Some(tx) = tx else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Some(response) = rpc(
        &body,
        shared.bridge.as_ref(),
        Some(peer),
        shared.server_addr,
        shared.config.allow_write,
    )
    .await
    {
        let response = bounded_response(response);
        if tx.try_send(format!("message\n{response}")).is_err() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    }
    StatusCode::ACCEPTED.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_PORT;
    fn test_server() -> SocketAddr {
        SocketAddr::new(
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            DEFAULT_PORT,
        )
    }
    #[tokio::test]
    async fn initialization_and_response_envelopes_are_validated() {
        assert_eq!(
            rpc(
                br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
                None,
                None,
                test_server(),
                false
            )
            .await
            .unwrap()["error"]["code"],
            -32602
        );
        let initialized = rpc(br#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"unsupported","capabilities":{},"clientInfo":{"name":"client","version":"1"}}}"#, None, None, test_server(), false).await.unwrap();
        assert_eq!(initialized["result"]["protocolVersion"], PROTOCOL);
        assert!(
            rpc(
                br#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
                None,
                None,
                test_server(),
                false
            )
            .await
            .is_none()
        );
        assert_eq!(
            rpc(
                br#"{"jsonrpc":"2.0","id":1,"result":{},"error":{}}"#,
                None,
                None,
                test_server(),
                false
            )
            .await
            .unwrap()["error"]["code"],
            -32600
        );
    }
    #[tokio::test]
    async fn rpc_is_bounded_to_readonly_protocol_methods() {
        assert_eq!(
            rpc(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                None,
                None,
                test_server(),
                false
            )
            .await
            .unwrap()["result"]["tools"],
            json!([])
        );
        assert!(
            rpc(
                br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                None,
                None,
                test_server(),
                false
            )
            .await
            .is_none()
        );
        assert_eq!(
            rpc(
                br#"{"jsonrpc":"2.0","id":2,"method":"tools/call"}"#,
                None,
                None,
                test_server(),
                false
            )
            .await
            .unwrap()["error"]["code"],
            -32601
        );
        assert_eq!(
            rpc(b"not json", None, None, test_server(), false)
                .await
                .unwrap()["error"]["code"],
            -32700
        );
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;
    use crate::bridge::UiOperation;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEF";
    fn config() -> McpConfig {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        drop(socket);
        McpConfig {
            enabled: true,
            port,
            token: TOKEN.into(),
            allow_write: false,
        }
    }
    async fn request(c: &McpConfig, method: &str, path: &str, body: &str, extra: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect(c.bind_address())
            .await
            .unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
            c.port,
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut data = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut data))
            .await
            .unwrap()
            .unwrap();
        String::from_utf8(data).unwrap()
    }
    #[tokio::test]
    async fn real_loopback_streamable_and_sse_enforce_security() {
        let c = config();
        let mut server = McpServer::start(c.clone()).await.unwrap();
        let initialized = request(
            &c,
            "POST",
            "/mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#,
            "",
        )
        .await;
        assert!(initialized.contains("200 OK") && initialized.contains(PROTOCOL));
        let forbidden = request(
            &c,
            "POST",
            "/mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            "Origin: null\r\n",
        )
        .await;
        assert!(forbidden.contains("403 Forbidden"));
        let duplicate = request(
            &c,
            "POST",
            "/mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            "Authorization: Bearer other\r\n",
        )
        .await;
        assert!(!duplicate.contains("200 OK"));
        let oversized = request(&c, "POST", "/mcp", &"x".repeat(MAX_BODY_BYTES + 1), "").await;
        assert!(oversized.contains("413 Payload Too Large"));
        let not_found = request(
            &c,
            "POST",
            "/messages?sessionId=unknown",
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
            "",
        )
        .await;
        assert!(not_found.contains("404 Not Found"));
        let mut stream = tokio::net::TcpStream::connect(c.bind_address())
            .await
            .unwrap();
        let get = format!(
            "GET /sse HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {TOKEN}\r\nAccept: text/event-stream\r\n\r\n",
            c.port
        );
        stream.write_all(get.as_bytes()).await.unwrap();
        let mut bytes = vec![0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        let mut chunk = String::from_utf8_lossy(&bytes[..n]).to_string();
        while !chunk.contains("sessionId=") || !chunk.contains("\n\n") {
            let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            assert!(n > 0);
            chunk.push_str(&String::from_utf8_lossy(&bytes[..n]));
        }
        assert!(chunk.contains("200 OK") && chunk.contains("event: endpoint"));
        let id = chunk
            .split("sessionId=")
            .nth(1)
            .unwrap()
            .split(|c: char| !c.is_ascii_hexdigit())
            .next()
            .unwrap();
        assert_eq!(id.len(), 64);
        let response = request(
            &c,
            "POST",
            &format!("/messages?sessionId={id}"),
            r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#,
            "",
        )
        .await;
        assert!(response.contains("202 Accepted"));
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        let event = String::from_utf8_lossy(&bytes[..n]);
        assert!(event.contains("event: message") && event.contains("\"id\":7"));
        drop(stream);
        server.shutdown();
    }
    #[tokio::test]
    async fn read_only_bridge_roundtrips_and_rejects_write_tools() {
        let c = config();
        let (bridge, mut rx) = UiBridge::new();
        let mut server = McpServer::start_with_bridge(c.clone(), bridge)
            .await
            .unwrap();
        let worker = tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                if req.is_live() {
                    let output = match &req.operation {
                        UiOperation::Read(ReadOperation::ListTerminals) => {
                            json!({"terminals":[{"id":"tab-1"}]})
                        }
                        UiOperation::Read(ReadOperation::ListWindows) => json!({"windows":[]}),
                        UiOperation::Read(ReadOperation::ReadTerminal { id }) => {
                            json!({"id":id,"text":"screen"})
                        }
                        UiOperation::Read(ReadOperation::ReadVisibleRows { id, .. }) => {
                            json!({"id":id,"text":"screen","generation":1,"access_generation":1})
                        }
                        UiOperation::Read(ReadOperation::AgentStatus { id }) => {
                            json!({"id":id,"generation":1,"access_generation":1,"agent":null})
                        }
                        UiOperation::Read(ReadOperation::ReadRecent { id, .. }) => {
                            json!({"id":id,"text":"recent history","generation":1,"access_generation":1})
                        }
                        UiOperation::Write(..) => panic!("writes must not reach the bridge"),
                    };
                    let _ = req.reply(output);
                }
            }
        });
        let list = request(&c,"POST","/mcp",r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_terminals","arguments":{}}}"#,"").await;
        assert!(list.contains("200 OK") && list.contains("tab-1"));
        let read = request(&c,"POST","/mcp",r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_terminal","arguments":{"terminal":"tab-1"}}}"#,"").await;
        assert!(read.contains("screen"));
        let unknown = request(&c,"POST","/mcp",r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"send_text","arguments":{"terminal":"tab-1","text":"rm"}}}"#,"").await;
        assert!(unknown.contains("Invalid tool or arguments"));
        let write = request(&c,"POST","/mcp",r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"send_terminal_input","arguments":{"terminal":"tab-1","text":"rm"}}}"#,"").await;
        assert!(write.contains("Writes are disabled"));
        let listed = request(
            &c,
            "POST",
            "/mcp",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/list","arguments":{}}"#,
            "",
        )
        .await;
        assert!(!listed.contains("send_terminal_input"));
        server.shutdown();
        worker.abort();
    }
    #[tokio::test]
    async fn enabled_writes_still_fail_closed_without_caller_identity() {
        let mut c = config();
        c.allow_write = true;
        let (bridge, mut rx) = UiBridge::new();
        let mut server = McpServer::start_with_bridge(c.clone(), bridge)
            .await
            .unwrap();
        let worker = tokio::spawn(async move {
            if let Some(req) = rx.recv().await {
                // No write may ever arrive: caller observation fails for a same-process client.
                panic!("unexpected bridge request {req:?}");
            }
        });
        let listed = request(
            &c,
            "POST",
            "/mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","arguments":{}}"#,
            "",
        )
        .await;
        assert!(
            listed.contains("send_terminal_input")
                && listed.contains("close_pane")
                && listed.contains("new_tab")
        );
        let write = request(&c,"POST","/mcp",r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"send_terminal_input","arguments":{"terminal":"tab-1","text":"ls"}}}"#,"").await;
        assert!(write.contains("Caller identity is unavailable"));
        let bad = request(&c,"POST","/mcp",r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"close_pane","arguments":{}}}"#,"").await;
        assert!(bad.contains("Invalid tool or arguments"));
        server.shutdown();
        worker.abort();
    }
    #[tokio::test]
    async fn unauthorized_request_is_rejected_before_body_arrives() {
        let c = config();
        let _server = McpServer::start(c.clone()).await.unwrap();
        let mut stream = tokio::net::TcpStream::connect(c.bind_address())
            .await
            .unwrap();
        let head = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer wrong\r\nContent-Length: 1000\r\n\r\n",
            c.port
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut bytes = [0; 1024];
        let n = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert!(String::from_utf8_lossy(&bytes[..n]).contains("403 Forbidden"));
    }
    #[tokio::test]
    async fn shutdown_cancels_pending_bridge_and_closes_sse() {
        let c = config();
        let (bridge, mut rx) = UiBridge::new();
        let mut server = McpServer::start_with_bridge(c.clone(), bridge)
            .await
            .unwrap();
        let mut stream = tokio::net::TcpStream::connect(c.bind_address())
            .await
            .unwrap();
        stream.write_all(format!("GET /sse HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n", c.port).as_bytes()).await.unwrap();
        let mut bytes = [0; 4096];
        let n = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert!(String::from_utf8_lossy(&bytes[..n]).contains("200 OK"));
        let request_config = c.clone();
        let pending = tokio::spawn(async move {
            request(&request_config, "POST", "/mcp", r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_terminals","arguments":{}}}"#, "").await
        });
        let req = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(req.is_live());
        server.shutdown();
        let response = tokio::time::timeout(Duration::from_secs(2), pending)
            .await
            .unwrap()
            .unwrap();
        assert!(response.contains("503 Service Unavailable"));
        assert!(!req.is_live());
        let mut remainder = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut remainder))
            .await
            .unwrap()
            .unwrap();
    }
    #[tokio::test]
    async fn shutdown_cancels_both_polling_tools_during_ui_read() {
        for tool in ["wait_for_output", "agent_wait"] {
            let c = config();
            let (bridge, mut rx) = UiBridge::new();
            let mut server = McpServer::start_with_bridge(c.clone(), bridge)
                .await
                .unwrap();
            let args = if tool == "wait_for_output" {
                json!({"terminal":"tab-1","match":"never","timeout_ms":5000})
            } else {
                json!({"terminal":"tab-1","until":["done"],"timeout_ms":5000})
            };
            let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}}).to_string();
            let client = c.clone();
            let pending =
                tokio::spawn(async move { request(&client, "POST", "/mcp", &body, "").await });
            let first = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(first.reply(
                json!({"generation":1,"access_generation":1,"text":"nothing","agent":{"id":"agent","state":"working"}})
            ));
            let second = tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(second.is_live());
            server.shutdown();
            let response = tokio::time::timeout(Duration::from_secs(2), pending)
                .await
                .unwrap()
                .unwrap();
            assert!(response.contains("503 Service Unavailable"));
            assert!(!second.is_live());
        }
    }
    #[tokio::test]
    async fn concurrent_bridge_requests_are_limited_and_cancelled_on_shutdown() {
        let c = config();
        let (bridge, mut rx) = UiBridge::new();
        let mut server = McpServer::start_with_bridge(c.clone(), bridge)
            .await
            .unwrap();
        let mut pending = Vec::new();
        for _ in 0..MAX_CONCURRENT_REQUESTS {
            let c = c.clone();
            pending.push(tokio::spawn(async move {
                request(&c, "POST", "/mcp", r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_terminals","arguments":{}}}"#, "").await
            }));
        }
        let mut received = Vec::new();
        for _ in 0..MAX_CONCURRENT_REQUESTS {
            received.push(
                tokio::time::timeout(Duration::from_secs(3), rx.recv())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        let extra = request(
            &c,
            "POST",
            "/mcp",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "",
        )
        .await;
        assert!(extra.contains("503 Service Unavailable"));
        server.shutdown();
        for task in pending {
            let result = tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap();
            assert!(result.contains("503 Service Unavailable"));
        }
        assert!(received.iter().all(|request| !request.is_live()));
    }
    #[tokio::test]
    async fn bounded_response_rejects_excessive_output() {
        let value =
            bounded_response(json!({"id": 7, "result": "x".repeat(crate::MAX_RESPONSE_BYTES)}));
        assert_eq!(value["id"], 7);
        assert_eq!(value["error"]["code"], -32000);
    }
    #[tokio::test]
    async fn terminated_task_can_be_observed() {
        let mut server = McpServer::start(config()).await.unwrap();
        server.shutdown();
        tokio::time::timeout(Duration::from_secs(2), server.terminated())
            .await
            .unwrap();
    }
    #[tokio::test]
    async fn disabled_server_does_not_bind() {
        assert!(McpServer::start(McpConfig::default()).await.is_err());
    }
}
