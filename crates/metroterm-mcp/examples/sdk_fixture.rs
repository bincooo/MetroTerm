//! Test-only isolated server for `scripts/tests/test-mcp-sdk.py`; never starts in the desktop app.
use metroterm_mcp::{
    McpConfig,
    bridge::{ReadOperation, UiBridge, UiOperation},
    transport::McpServer,
};
use serde_json::json;
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let port = std::env::var("MCP_FIXTURE_PORT").unwrap().parse().unwrap();
    let token = std::env::var("MCP_FIXTURE_TOKEN").unwrap();
    let config = McpConfig {
        enabled: true,
        port,
        token,
        allow_write: false,
    };
    let (bridge, mut receiver) = UiBridge::new();
    let mut server = McpServer::start_with_bridge(config, bridge).await.unwrap();
    tokio::spawn(async move {
        while let Some(request) = receiver.recv().await {
            if !request.is_live() {
                continue;
            }
            let result = match &request.operation {
                UiOperation::Read(ReadOperation::ListTerminals) => {
                    json!({"terminals":[{"id":"fixture-1"}]})
                }
                UiOperation::Read(ReadOperation::ListWindows) => json!({"windows":[]}),
                UiOperation::Read(ReadOperation::ReadTerminal { id }) => {
                    json!({"id":id,"text":"fixture output","generation":1,"access_generation":1})
                }
                UiOperation::Read(ReadOperation::ReadVisibleRows { id, .. }) => {
                    json!({"id":id,"text":"fixture output","generation":1,"access_generation":1})
                }
                UiOperation::Read(ReadOperation::AgentStatus { id }) => {
                    json!({"id":id,"generation":1,"access_generation":1,"agent":{"id":"fixture","name":"Fixture","state":"idle"}})
                }
                UiOperation::Read(ReadOperation::ReadRecent { id, .. }) => {
                    json!({"id":id,"text":"fixture recent history","scope":"recent","generation":1,"access_generation":1,"truncated":false})
                }
                // Writes are disabled in the fixture; the transport refuses them before here.
                UiOperation::Write(..) => json!({"ok":false,"reason":"unreachable"}),
            };
            let _ = request.reply(result);
        }
    });
    println!("READY");
    tokio::time::sleep(Duration::from_secs(60)).await;
    server.shutdown();
}
