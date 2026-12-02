//! Minimal MCP server over stdio (newline-delimited JSON-RPC 2.0).
//!
//! This is the transport Claude Desktop/Claude Code and Open WebUI's Tether
//! ("Local command") both speak. Streamable HTTP is a planned second
//! transport (see README). Requests are read one JSON object per line from
//! stdin; responses are written one per line to stdout; all logging goes to
//! stderr so it never corrupts the protocol stream.

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::tools::{tool_defs, Tools};

const PROTOCOL_VERSION: &str = "2024-11-05";

pub async fn run(tools: Tools) -> anyhow::Result<()> {
    let stdin = tokio::io::stdin();
    let mut reader = BufReader::new(stdin).lines();
    let mut stdout = tokio::io::stdout();

    eprintln!("flipper-mcp: stdio server ready");

    while let Some(line) = reader.next_line().await? {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("flipper-mcp: bad JSON: {e}");
                continue;
            }
        };

        // Notifications carry no id and get no response.
        let id = request.get("id").cloned();
        let method = request.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = request.get("params").cloned().unwrap_or(Value::Null);

        if id.is_none() {
            // e.g. notifications/initialized — acknowledge by doing nothing.
            continue;
        }
        let id = id.unwrap();

        let response = match method {
            "initialize" => success(id, initialize_result()),
            "ping" => success(id, json!({})),
            "tools/list" => success(id, tools_list()),
            "tools/call" => handle_call(&tools, id, &params).await,
            other => error(id, -32601, &format!("method not found: {other}")),
        };

        let mut buf = serde_json::to_vec(&response)?;
        buf.push(b'\n');
        stdout.write_all(&buf).await?;
        stdout.flush().await?;
    }

    Ok(())
}

fn initialize_result() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "flipper-mcp", "version": env!("CARGO_PKG_VERSION") },
    })
}

fn tools_list() -> Value {
    let tools: Vec<Value> = tool_defs()
        .into_iter()
        .map(|d| {
            json!({
                "name": d.name,
                "description": format!("[{}] {}", d.risk.label(), d.description),
                "inputSchema": d.schema,
            })
        })
        .collect();
    json!({ "tools": tools })
}

async fn handle_call(tools: &Tools, id: Value, params: &Value) -> Value {
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    if name.is_empty() {
        return error(id, -32602, "tools/call requires a 'name'");
    }

    match tools.call(name, &args).await {
        Ok(text) => success(
            id,
            json!({ "content": [{ "type": "text", "text": text }], "isError": false }),
        ),
        Err(message) => success(
            id,
            json!({ "content": [{ "type": "text", "text": message }], "isError": true }),
        ),
    }
}

fn success(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
