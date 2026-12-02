//! Minimal client for an OpenAI-compatible Chat Completions endpoint.
//!
//! Used only by the server's own generation and vision tools. `base_url`
//! points at OpenAI, a local model (Ollama, LM Studio), or Open WebUI's API;
//! the Authorization header is sent only when an api_key is configured, so
//! keyless local endpoints work too.

use anyhow::{bail, Context};
use serde_json::{json, Value};

use crate::config::OpenAi;

/// A chat turn. `image` is an optional (mime, base64) pair for vision.
pub async fn chat(
    cfg: &OpenAi,
    system: &str,
    user: &str,
    image: Option<(&str, String)>,
) -> anyhow::Result<String> {
    if cfg.base_url.trim().is_empty() {
        bail!("no OpenAI base_url configured ([openai] base_url)");
    }
    // The default public endpoint needs a key; local endpoints may not.
    if cfg.api_key.trim().is_empty() && cfg.base_url.contains("api.openai.com") {
        bail!("[openai] api_key is not set (or OPENAI_API_KEY); required for api.openai.com");
    }

    let user_content: Value = match image {
        Some((mime, b64)) => json!([
            { "type": "text", "text": user },
            { "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{b64}") } },
        ]),
        None => Value::String(user.to_string()),
    };

    let body = json!({
        "model": cfg.model,
        "temperature": 0.2,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user_content },
        ],
    });

    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let client = reqwest::Client::new();
    let mut req = client.post(&url).json(&body);
    if !cfg.api_key.trim().is_empty() {
        req = req.bearer_auth(cfg.api_key.trim());
    }

    let resp = req.send().await.with_context(|| format!("POST {url}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("OpenAI endpoint returned {status}: {}", truncate(&text, 500));
    }

    let parsed: Value =
        serde_json::from_str(&text).with_context(|| "parsing OpenAI response as JSON")?;
    let content = parsed
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .ok_or_else(|| anyhow::anyhow!("no message content in response: {}", truncate(&text, 300)))?;
    Ok(content.to_string())
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…", &s[..max])
    }
}
