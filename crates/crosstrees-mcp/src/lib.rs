//! crosstrees-mcp — a minimal, read-only MCP (Model Context Protocol) server.
//!
//! Lets other tools (editors, CLI agents) query the Crosstrees control plane:
//! projects, the work board, blockers, notifications, fleet nodes, and
//! milestones — straight from the local store, no shell required.
//!
//! The protocol surface is hand-rolled JSON-RPC 2.0 over stdio (newline
//! delimited), the same posture as the fleet wire protocol (ADR 0020): no SDK
//! dependency, serde types only. The server is strictly read-only in v1 —
//! mutating anything stays in the app, behind the coordinator and its audit
//! log. Dependency boundary (ADR 0018): GUI-free, depends only on the store.

use crosstrees_store::Store;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// MCP protocol version this server speaks.
pub const PROTOCOL_VERSION: &str = "2024-11-05";

/// The tool catalog: name, description, and JSON-schema input (all tools take
/// no arguments in v1 — the server resolves the active project itself).
pub fn tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": "list_projects",
            "description": "All Crosstrees projects with their active flag.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "board",
            "description": "The active project's work board: every work order with status, kind, dependencies, and estimate.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "open_blockers",
            "description": "Open blockers gating work (clarifications, resource waits, review gates, budget halts).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "pending_notifications",
            "description": "Undelivered notification events — the operator's 'needs attention' feed.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "fleet_nodes",
            "description": "Paired fleet nodes (remote worker machines) with status and capabilities.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "milestones",
            "description": "The active project's milestones (sprints) in order.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
    ]
}

/// One MCP server bound to a store. Handles single JSON-RPC lines; the stdio
/// loop (and every test) drives it line by line.
pub struct McpServer {
    store: Store,
}

impl McpServer {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    /// Handle one request line. Returns the response line to write, or `None`
    /// for notifications (no `id` — nothing may be written back).
    pub async fn handle_line(&self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(
                    error_response(Value::Null, -32700, &format!("parse error: {e}")).to_string(),
                )
            }
        };
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let result = match method {
            "initialize" => json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "crosstrees", "version": env!("CARGO_PKG_VERSION") },
            }),
            "tools/list" => json!({ "tools": tool_defs() }),
            "tools/call" => self.call_tool(msg.get("params")).await,
            other => {
                // Notifications (no id) get no reply; unknown methods do.
                return id.map(|id| {
                    error_response(id, -32601, &format!("unknown method {other}")).to_string()
                });
            }
        };
        let id = id?;
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string())
    }

    /// Dispatch a `tools/call`. Tool failures come back as `isError: true`
    /// results (protocol-level), not JSON-RPC errors.
    async fn call_tool(&self, params: Option<&Value>) -> Value {
        let name = params
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let outcome: Result<Value, String> = match name {
            "list_projects" => self
                .store
                .list_projects()
                .await
                .map_err(|e| e.to_string())
                .map(|rows| json!(rows)),
            "board" => self.board().await,
            "open_blockers" => self
                .store
                .list_open_blockers()
                .await
                .map_err(|e| e.to_string())
                .map(|rows| json!(rows)),
            "pending_notifications" => self
                .store
                .pending_notifications()
                .await
                .map_err(|e| e.to_string())
                .map(|rows| json!(rows)),
            "fleet_nodes" => self
                .store
                .list_nodes()
                .await
                .map_err(|e| e.to_string())
                .map(|rows| json!(rows)),
            "milestones" => self.milestones().await,
            other => Err(format!("unknown tool {other:?}")),
        };
        match outcome {
            Ok(value) => json!({
                "content": [{ "type": "text", "text": value.to_string() }],
                "isError": false,
            }),
            Err(message) => json!({
                "content": [{ "type": "text", "text": message }],
                "isError": true,
            }),
        }
    }

    /// The active project's work orders (mirrors the app's board command).
    async fn board(&self) -> Result<Value, String> {
        let project = self
            .store
            .active_project()
            .await
            .map_err(|e| e.to_string())?;
        match project {
            None => Ok(json!([])),
            Some(p) => self
                .store
                .list_work_orders(p.id)
                .await
                .map_err(|e| e.to_string())
                .map(|rows| json!(rows)),
        }
    }

    /// The active project's milestones.
    async fn milestones(&self) -> Result<Value, String> {
        let project = self
            .store
            .active_project()
            .await
            .map_err(|e| e.to_string())?;
        match project {
            None => Ok(json!([])),
            Some(p) => self
                .store
                .list_milestones(p.id)
                .await
                .map_err(|e| e.to_string())
                .map(|rows| json!(rows)),
        }
    }
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

/// Serve stdio: one JSON-RPC request per line, one response per line.
/// Exits when stdin closes.
pub async fn serve(store: Store) -> Result<(), String> {
    let server = McpServer::new(store);
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await.map_err(|e| format!("stdin: {e}"))? {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = server.handle_line(&line).await {
            stdout
                .write_all(response.as_bytes())
                .await
                .map_err(|e| format!("stdout: {e}"))?;
            stdout
                .write_all(b"\n")
                .await
                .map_err(|e| format!("stdout: {e}"))?;
            stdout.flush().await.map_err(|e| format!("stdout: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn server() -> McpServer {
        McpServer::new(Store::open_in_memory().await.unwrap())
    }

    fn parse(line: Option<String>) -> Value {
        serde_json::from_str(&line.expect("a response line")).unwrap()
    }

    #[tokio::test]
    async fn initialize_reports_protocol_and_tools_capability() {
        let s = server().await;
        let resp = parse(
            s.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
                .await,
        );
        assert_eq!(resp["result"]["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(resp["result"]["serverInfo"]["name"], "crosstrees");
        assert!(resp["result"]["capabilities"]["tools"].is_object());
    }

    #[tokio::test]
    async fn tools_list_advertises_the_read_only_catalog() {
        let s = server().await;
        let resp = parse(
            s.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
                .await,
        );
        let tools = resp["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        assert!(names.contains(&"board"));
        assert!(names.contains(&"pending_notifications"));
        assert!(names.contains(&"fleet_nodes"));
        assert!(names.contains(&"milestones"));
        // Every tool declares an (empty) object schema.
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object");
        }
    }

    #[tokio::test]
    async fn board_tool_reflects_the_active_project() {
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("Alpha").await.unwrap();
        store.create_work_order(1, "write the lexer").await.unwrap();
        let s = McpServer::new(store);
        let resp = parse(
            s.handle_line(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"board","arguments":{}}}"#,
            )
            .await,
        );
        assert_eq!(resp["result"]["isError"], false);
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("write the lexer"));
    }

    #[tokio::test]
    async fn board_tool_without_a_project_is_empty_not_an_error() {
        let s = server().await;
        let resp = parse(
            s.handle_line(
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"board"}}"#,
            )
            .await,
        );
        assert_eq!(resp["result"]["isError"], false);
        assert_eq!(resp["result"]["content"][0]["text"], "[]");
    }

    #[tokio::test]
    async fn unknown_tool_is_a_protocol_level_error_result() {
        let s = server().await;
        let resp = parse(
            s.handle_line(
                r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"delete_everything"}}"#,
            )
            .await,
        );
        assert_eq!(resp["result"]["isError"], true);
        assert!(resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown tool"));
    }

    #[tokio::test]
    async fn notifications_get_no_reply_and_unknown_methods_error() {
        let s = server().await;
        // A notification (no id): nothing may be written back.
        assert!(s
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .await
            .is_none());
        let resp = parse(
            s.handle_line(r#"{"jsonrpc":"2.0","id":6,"method":"bogus/method"}"#)
                .await,
        );
        assert_eq!(resp["error"]["code"], -32601);
    }

    #[tokio::test]
    async fn malformed_json_is_a_parse_error() {
        let s = server().await;
        let resp = parse(s.handle_line("not json at all").await);
        assert_eq!(resp["error"]["code"], -32700);
    }
}
