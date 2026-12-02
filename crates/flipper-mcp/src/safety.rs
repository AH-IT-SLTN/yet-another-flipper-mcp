//! Risk tiers and the headless consent gate.
//!
//! An MCP server has no interactive operator, so — like PromptZero's MCP mode
//! — High and Critical tools are refused by default and must be opted into
//! through config (`allow_high` / `allow_critical`) or the matching env vars.
//! `read_only` refuses anything above Low.

use crate::config::Safety;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// Reads, scans, queries. Dispatched freely.
    Low,
    /// Data writes and signal emulation.
    Medium,
    /// Active RF transmit, tag writes, script execution.
    High,
    /// Brute-force or destructive actions.
    Critical,
}

impl Risk {
    pub fn label(self) -> &'static str {
        match self {
            Risk::Low => "low",
            Risk::Medium => "medium",
            Risk::High => "high",
            Risk::Critical => "critical",
        }
    }
}

/// Decide whether a tool at the given risk tier may run under this policy.
/// Returns `Err(reason)` when it is refused.
pub fn check(policy: &Safety, risk: Risk) -> Result<(), String> {
    if policy.read_only && risk > Risk::Low {
        return Err(format!(
            "refused: read-only mode blocks {}-risk tools (every write, transmit or execution)",
            risk.label()
        ));
    }
    match risk {
        Risk::Low | Risk::Medium => Ok(()),
        Risk::High if policy.allow_high => Ok(()),
        Risk::High => Err(
            "refused: high-risk tool. Set safety.allow_high = true (or FLIPPER_MCP_ALLOW_HIGH=1) \
             to permit active TX, tag writes and script execution."
                .to_string(),
        ),
        Risk::Critical if policy.allow_critical => Ok(()),
        Risk::Critical => Err(
            "refused: critical-risk tool. Set safety.allow_critical = true (or \
             FLIPPER_MCP_ALLOW_CRITICAL=1) to permit brute-force or destructive actions."
                .to_string(),
        ),
    }
}
