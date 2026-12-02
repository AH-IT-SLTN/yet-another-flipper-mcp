//! Append-only JSONL audit log. Every tool call records one line: the time,
//! tool, risk tier, whether it was allowed, the outcome, and a size-capped
//! snapshot of the arguments. Logging failures never fail the tool call.

use std::io::Write;
use std::path::PathBuf;

use serde_json::{json, Value};

#[derive(Clone)]
pub struct Audit {
    path: Option<PathBuf>,
}

impl Audit {
    pub fn new(path: Option<PathBuf>) -> Self {
        if let Some(p) = &path {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
        }
        Self { path }
    }

    /// Record one tool call. `outcome` is "ok", "error" or "refused".
    pub fn record(&self, tool: &str, risk: &str, outcome: &str, detail: &str, args: &Value) {
        let Some(path) = &self.path else { return };
        let entry = json!({
            "ts": chrono::Utc::now().to_rfc3339(),
            "tool": tool,
            "risk": risk,
            "outcome": outcome,
            "detail": truncate(detail, 300),
            "args": truncate(&args.to_string(), 600),
        });
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let mut line = entry.to_string();
            line.push('\n');
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// Return the last `limit` entries as a JSON array (newest last).
    pub fn tail(&self, limit: usize) -> anyhow::Result<Vec<Value>> {
        let Some(path) = &self.path else {
            anyhow::bail!("audit log is disabled");
        };
        if !path.exists() {
            return Ok(Vec::new());
        }
        let text = std::fs::read_to_string(path)?;
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let start = lines.len().saturating_sub(limit);
        Ok(lines[start..]
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect())
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &s[..end])
    }
}
