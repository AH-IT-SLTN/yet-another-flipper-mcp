//! Streamable HTTP transport for MCP.
//!
//! A single `POST /mcp` endpoint accepts a JSON-RPC message (or a batch) and
//! replies with `application/json` — the non-streaming form the Streamable
//! HTTP spec permits. This is the transport Open WebUI's Tether offers as
//! "Streamable HTTP" (exact endpoint, no query string or redirect). We do not
//! open a server-initiated SSE stream, so `GET /mcp` returns 405.

use std::sync::Arc;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};

use crate::server::dispatch_message;
use crate::tools::Tools;

#[derive(Clone)]
struct HttpState {
    tools: Tools,
    token: Arc<String>,
}

pub async fn run(tools: Tools, bind: String, token: String) -> anyhow::Result<()> {
    let state = HttpState {
        tools,
        token: Arc::new(token),
    };
    let app = Router::new()
        .route("/mcp", post(handle).get(get_not_allowed))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .map_err(|e| anyhow::anyhow!("binding {bind}: {e}"))?;
    eprintln!("flipper-mcp: streamable HTTP server on http://{bind}/mcp");
    axum::serve(listener, app)
        .await
        .map_err(|e| anyhow::anyhow!("http server: {e}"))?;
    Ok(())
}

async fn get_not_allowed() -> impl IntoResponse {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        "this server does not offer a server-initiated SSE stream; POST JSON-RPC to /mcp",
    )
}

async fn handle(
    State(state): State<HttpState>,
    headers: HeaderMap,
    body: Json<Value>,
) -> impl IntoResponse {
    if !state.token.is_empty() && !authorized(&headers, &state.token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32001, "message": "missing or invalid bearer token" }
            })),
        )
            .into_response();
    }

    let request = body.0;

    // A JSON-RPC batch is an array; a single message is an object.
    if let Some(items) = request.as_array() {
        let mut responses = Vec::new();
        for item in items {
            if let Some(resp) = dispatch_message(&state.tools, item).await {
                responses.push(resp);
            }
        }
        if responses.is_empty() {
            return StatusCode::ACCEPTED.into_response();
        }
        return Json(Value::Array(responses)).into_response();
    }

    match dispatch_message(&state.tools, &request).await {
        Some(response) => Json(response).into_response(),
        // Pure notification: nothing to return.
        None => StatusCode::ACCEPTED.into_response(),
    }
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| t == token)
        .unwrap_or(false)
}
