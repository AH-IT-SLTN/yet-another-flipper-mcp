//! TOML configuration for the Flipper MCP server.
//!
//! Resolution order for the config file:
//!   1. `--config <path>` on the command line
//!   2. `$FLIPPER_MCP_CONFIG`
//!   3. `~/.config/flipper-mcp/config.toml`
//!   4. the platform config dir (e.g. ~/Library/Application Support on macOS)
//! A missing file is not an error — defaults apply, and environment
//! variables still override individual fields.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub flipper: Flipper,
    pub marauder: Marauder,
    pub openai: OpenAi,
    pub safety: Safety,
    pub http: Http,
    pub audit: Audit,
}

/// Append-only audit log of every tool call (allowed, refused, ok or error).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Audit {
    pub enabled: bool,
    /// JSONL file path. Empty = ~/.local/state/flipper-mcp/audit.jsonl.
    pub path: String,
}

impl Default for Audit {
    fn default() -> Self {
        Self {
            enabled: true,
            path: String::new(),
        }
    }
}

impl Audit {
    /// The resolved log path, or None when disabled or unresolvable.
    pub fn resolved_path(&self) -> Option<PathBuf> {
        if !self.enabled {
            return None;
        }
        if !self.path.trim().is_empty() {
            return Some(PathBuf::from(&self.path));
        }
        dirs::home_dir().map(|h| {
            h.join(".local")
                .join("state")
                .join("flipper-mcp")
                .join("audit.jsonl")
        })
    }
}

/// Streamable HTTP transport (for Open WebUI's Tether HTTP option and other
/// networked MCP clients). Only used by the `http` subcommand.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Http {
    pub bind: String,
    /// Optional bearer token. When set, every request must carry
    /// `Authorization: Bearer <token>`.
    pub token: String,
}

impl Default for Http {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8000".into(),
            token: String::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Flipper {
    /// "auto" | "usb" | "ble"
    pub transport: String,
    /// USB device path, e.g. /dev/cu.usbmodem... or COM4. Empty = auto-detect.
    pub port: String,
    /// BLE device id or exact advertised name from a scan. Empty = first found.
    pub device: String,
    /// RPC timeout for a single call, in seconds.
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Marauder {
    /// Enable the Marauder bridge tools (requires the marauder_bridge.fap).
    pub enabled: bool,
}

/// OpenAI-compatible endpoint used by the server's own generation/vision
/// tools (payload synthesis, device identification). The orchestrating model
/// lives in the MCP client; this is only for tools that call an LLM
/// internally.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct OpenAi {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Safety {
    /// Refuse any tool above Low risk (no writes, transmits, or execution).
    pub read_only: bool,
    /// Allow High-risk tools (active TX, tag writes, script execution).
    pub allow_high: bool,
    /// Allow Critical-risk tools (brute-force, destructive).
    pub allow_critical: bool,
}

impl Default for Flipper {
    fn default() -> Self {
        Self {
            transport: "auto".into(),
            port: String::new(),
            device: String::new(),
            timeout_secs: 30,
        }
    }
}

impl Default for Marauder {
    fn default() -> Self {
        Self { enabled: false }
    }
}

impl Default for OpenAi {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".into(),
            api_key: String::new(),
            model: "gpt-4o-mini".into(),
        }
    }
}

impl Default for Safety {
    fn default() -> Self {
        Self {
            read_only: false,
            allow_high: false,
            allow_critical: false,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            flipper: Flipper::default(),
            marauder: Marauder::default(),
            openai: OpenAi::default(),
            safety: Safety::default(),
            http: Http::default(),
            audit: Audit::default(),
        }
    }
}

impl Config {
    /// Load from an explicit path or the default locations, then layer env
    /// overrides on top.
    pub fn load(explicit: Option<&Path>) -> anyhow::Result<Self> {
        let mut config = match source_path(explicit) {
            Some(p) if p.exists() => {
                let text = std::fs::read_to_string(&p)
                    .map_err(|e| anyhow::anyhow!("reading {}: {e}", p.display()))?;
                toml::from_str(&text)
                    .map_err(|e| anyhow::anyhow!("parsing {}: {e}", p.display()))?
            }
            _ => Config::default(),
        };

        config.apply_env();
        Ok(config)
    }

    fn apply_env(&mut self) {
        if let Ok(v) = std::env::var("OPENAI_BASE_URL") {
            self.openai.base_url = v;
        }
        if let Ok(v) = std::env::var("OPENAI_API_KEY") {
            self.openai.api_key = v;
        }
        if let Ok(v) = std::env::var("OPENAI_MODEL") {
            self.openai.model = v;
        }
        if let Ok(v) = std::env::var("FLIPPER_PORT") {
            self.flipper.port = v;
        }
        if std::env::var("FLIPPER_MCP_READ_ONLY").is_ok() {
            self.safety.read_only = true;
        }
        if std::env::var("FLIPPER_MCP_ALLOW_HIGH").is_ok() {
            self.safety.allow_high = true;
        }
        if std::env::var("FLIPPER_MCP_ALLOW_CRITICAL").is_ok() {
            self.safety.allow_critical = true;
        }
        if let Ok(v) = std::env::var("FLIPPER_MCP_HTTP_BIND") {
            self.http.bind = v;
        }
        if let Ok(v) = std::env::var("FLIPPER_MCP_HTTP_TOKEN") {
            self.http.token = v;
        }
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.flipper.timeout_secs.max(1))
    }
}

/// The config file that will actually be loaded: an explicit `--config`, then
/// `$FLIPPER_MCP_CONFIG`, then the first existing default candidate. Returns
/// `None` when no file is found (defaults apply).
pub fn source_path(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_path_buf());
    }
    if let Some(v) = std::env::var_os("FLIPPER_MCP_CONFIG") {
        return Some(PathBuf::from(v));
    }
    default_config_candidates().into_iter().find(|p| p.exists())
}

/// Default locations, in priority order. `~/.config/flipper-mcp/config.toml`
/// comes first (what most CLIs use and what docs point to, on every OS),
/// then the platform config dir (e.g. ~/Library/Application Support on macOS).
fn default_config_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".config").join("flipper-mcp").join("config.toml"));
    }
    if let Some(cfg) = dirs::config_dir() {
        let p = cfg.join("flipper-mcp").join("config.toml");
        if !paths.contains(&p) {
            paths.push(p);
        }
    }
    paths
}
