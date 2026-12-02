//! Marauder bridge over Flipper RPC, ported from the FlipperHero CLI (MIT) to
//! return captured text instead of printing to stdout, so it can back MCP
//! tools. The Flipper FAP enforces a fixed command allowlist; this never sends
//! arbitrary serial input.

use std::time::Duration;

use anyhow::{bail, Context};
use flipper_core::client::{Client, Transport};
use flipper_core::pb::main::Content;
use flipper_core::pb::{self, Main};
use serde_json::json;
use tokio::sync::broadcast;
use tokio::time::{timeout, Instant};

const APP_PATH: &str = "/ext/apps/GPIO/marauder_bridge.fap";
const MAX_OUTPUT: usize = 24 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SniffMode {
    Beacon,
    Probe,
    Deauth,
    Pmkid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttackMode {
    Deauth,
    Probe,
    Beacon,
    Rickroll,
}

#[derive(Debug, Clone)]
pub enum Action {
    Commands,
    List,
    Stations,
    Ssids,
    Scan { duration: u64 },
    Sniff { mode: SniffMode, duration: u64 },
    Attack {
        mode: AttackMode,
        ap: Option<u8>,
        ssid: Option<u8>,
        duration: u64,
    },
    Stop,
}

impl Action {
    pub fn parse_sniff_mode(s: &str) -> anyhow::Result<SniffMode> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "beacon" => SniffMode::Beacon,
            "probe" => SniffMode::Probe,
            "deauth" => SniffMode::Deauth,
            "pmkid" => SniffMode::Pmkid,
            other => bail!("unknown sniff mode '{other}' (beacon|probe|deauth|pmkid)"),
        })
    }

    pub fn parse_attack_mode(s: &str) -> anyhow::Result<AttackMode> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "deauth" => AttackMode::Deauth,
            "probe" => AttackMode::Probe,
            "beacon" => AttackMode::Beacon,
            "rickroll" => AttackMode::Rickroll,
            other => bail!("unknown attack mode '{other}' (deauth|probe|beacon|rickroll)"),
        })
    }

    fn command(&self) -> &'static str {
        match self {
            Action::Commands => "help",
            Action::List => "list -a",
            Action::Stations => "list -c",
            Action::Ssids => "list -s",
            Action::Scan { .. } => "scanap",
            Action::Sniff { mode, .. } => match mode {
                SniffMode::Beacon => "sniffbeacon",
                SniffMode::Probe => "sniffprobe",
                SniffMode::Deauth => "sniffdeauth",
                SniffMode::Pmkid => "sniffpmkid",
            },
            Action::Attack { mode, .. } => match mode {
                AttackMode::Deauth => "attack -t deauth",
                AttackMode::Probe => "attack -t probe",
                AttackMode::Beacon => "attack -t beacon -r",
                AttackMode::Rickroll => "attack -t rickroll",
            },
            Action::Stop => "stopscan",
        }
    }
}

/// Run one Marauder action and return a JSON string with the command, the
/// cleaned text output, and any parsed access points.
pub async fn run<T: Transport>(client: &Client<T>, action: &Action) -> anyhow::Result<String> {
    let mut incoming = client.unsolicited();
    client
        .start_app(APP_PATH, "RPC")
        .await
        .with_context(|| format!("cannot start {APP_PATH}; install the Marauder Bridge FAP first"))?;

    let result = async {
        wait_for_start(&mut incoming).await?;
        let command = action.command();

        if let Action::Attack { mode, ap, ssid, .. } = action {
            let selection = match (mode, ap, ssid) {
                (AttackMode::Deauth, Some(index), None) => Some(("-a", *index)),
                (AttackMode::Probe, None, Some(index)) => Some(("-s", *index)),
                (AttackMode::Deauth, None, _) => {
                    bail!("deauth requires 'ap' index from marauder_list")
                }
                (AttackMode::Probe, _, None) => {
                    bail!("probe requires 'ssid' index from marauder_ssids")
                }
                (_, None, None) => None,
                _ => bail!("'ap' is only for deauth and 'ssid' is only for probe"),
            };
            if let Some((kind, index)) = selection {
                send_command(client, &format!("select {kind} {index}")).await?;
                let response =
                    clean_output(&collect_until_idle(&mut incoming, Duration::from_secs(2)).await?);
                if response.is_empty() || response.to_ascii_lowercase().contains("invalid") {
                    bail!("Marauder did not accept index {index}; check the current list");
                }
            }
        }

        send_command(client, command).await?;
        let output = match action {
            Action::Scan { duration } => {
                let scanned = collect_for(&mut incoming, Duration::from_secs(*duration)).await;
                let stopped = send_command(client, "stopscan").await;
                let mut bytes = scanned?;
                stopped?;
                append_output(
                    &mut bytes,
                    collect_until_idle(&mut incoming, Duration::from_secs(2)).await?,
                )?;
                send_command(client, "list -a").await?;
                append_output(
                    &mut bytes,
                    collect_until_idle(&mut incoming, Duration::from_secs(2)).await?,
                )?;
                bytes
            }
            Action::Sniff { duration, .. } | Action::Attack { duration, .. } => {
                let observed = collect_for(&mut incoming, Duration::from_secs(*duration)).await;
                let stopped = send_command(client, "stopscan").await;
                let mut bytes = observed?;
                stopped?;
                append_output(
                    &mut bytes,
                    collect_until_idle(&mut incoming, Duration::from_secs(2)).await?,
                )?;
                bytes
            }
            _ => collect_until_idle(&mut incoming, Duration::from_secs(4)).await?,
        };

        if output.is_empty()
            && !matches!(action, Action::Sniff { .. } | Action::Attack { .. })
        {
            bail!("Marauder did not answer '{command}' (check board power, UART pins and firmware)");
        }

        let text = clean_output(&output);
        let access_points = match action {
            Action::Scan { .. } => parse_scan_access_points(&text),
            Action::List => parse_list_access_points(&text),
            _ => Vec::new(),
        };
        Ok(serde_json::to_string_pretty(&json!({
            "command": command,
            "text": text,
            "access_points": access_points,
        }))?)
    }
    .await;

    let _ = client.exit_app().await;
    result
}

async fn wait_for_start(incoming: &mut broadcast::Receiver<Main>) -> anyhow::Result<()> {
    timeout(Duration::from_secs(4), async {
        loop {
            let message = incoming.recv().await.context("RPC stream closed")?;
            if let Some(Content::AppStateResponse(state)) = message.content {
                if state.state == pb::app::AppState::AppStarted as i32 {
                    return Ok(());
                }
            }
        }
    })
    .await
    .context("Marauder Bridge did not signal readiness")?
}

async fn send_command<T: Transport>(client: &Client<T>, command: &str) -> anyhow::Result<()> {
    client
        .call(vec![Content::AppDataExchangeRequest(
            pb::app::DataExchangeRequest {
                data: command.as_bytes().to_vec(),
            },
        )])
        .await
        .with_context(|| format!("Marauder Bridge rejected '{command}'"))?;
    Ok(())
}

fn append_data(message: Main, output: &mut Vec<u8>) -> anyhow::Result<()> {
    if let Some(Content::AppDataExchangeRequest(data)) = message.content {
        append_output(output, data.data)?;
    }
    Ok(())
}

fn append_output(output: &mut Vec<u8>, data: Vec<u8>) -> anyhow::Result<()> {
    if output.len() + data.len() > MAX_OUTPUT {
        bail!("Marauder output exceeded {MAX_OUTPUT} bytes");
    }
    output.extend(data);
    Ok(())
}

async fn collect_until_idle(
    incoming: &mut broadcast::Receiver<Main>,
    first_timeout: Duration,
) -> anyhow::Result<Vec<u8>> {
    let mut output = Vec::new();
    loop {
        let wait = if output.is_empty() {
            first_timeout
        } else {
            Duration::from_millis(600)
        };
        match timeout(wait, incoming.recv()).await {
            Ok(Ok(message)) => append_data(message, &mut output)?,
            Ok(Err(broadcast::error::RecvError::Lagged(n))) => {
                bail!("lost {n} Marauder response frames");
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                bail!("Flipper RPC stream closed while reading Marauder");
            }
            Err(_) => return Ok(output),
        }
    }
}

async fn collect_for(
    incoming: &mut broadcast::Receiver<Main>,
    duration: Duration,
) -> anyhow::Result<Vec<u8>> {
    let mut output = Vec::new();
    let deadline = Instant::now() + duration;
    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
        match timeout(remaining, incoming.recv()).await {
            Ok(Ok(message)) => append_data(message, &mut output)?,
            Ok(Err(broadcast::error::RecvError::Lagged(n))) => {
                bail!("lost {n} Marauder response frames");
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                bail!("Flipper RPC stream closed during Marauder scan");
            }
            Err(_) => break,
        }
    }
    Ok(output)
}

/// Serial output is untrusted: keep printable text and whitespace, strip
/// terminal escape sequences.
fn clean_output(bytes: &[u8]) -> String {
    let mut result = String::new();
    let decoded = String::from_utf8_lossy(bytes);
    let mut iter = decoded.chars().peekable();
    while let Some(ch) = iter.next() {
        if ch == '\u{1b}' {
            match iter.next() {
                Some('[') => {
                    for next in iter.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(next) = iter.next() {
                        if next == '\u{07}' {
                            break;
                        }
                        if next == '\u{1b}' && iter.peek() == Some(&'\\') {
                            iter.next();
                            break;
                        }
                    }
                }
                Some(_) | None => {}
            }
        } else if ch == '\r' {
            continue;
        } else if ch == '\n' || ch == '\t' || !ch.is_control() {
            result.push(ch);
        }
    }
    result.trim().to_owned()
}

fn parse_scan_access_points(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .filter_map(|line| {
            let line = line.strip_prefix("RSSI: ")?;
            let (rssi, line) = line.split_once(" Ch: ")?;
            let (channel, line) = line.split_once(" BSSID: ")?;
            let (bssid, ssid) = line.split_once(" ESSID: ")?;
            Some(json!({
                "ssid": ssid.trim(),
                "channel": channel.trim().parse::<u8>().ok()?,
                "bssid": bssid.trim(),
                "rssi": rssi.trim().parse::<i16>().ok()?,
            }))
        })
        .collect()
}

fn parse_list_access_points(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .filter_map(|line| {
            let line = line.strip_prefix('[')?;
            let (_, line) = line.split_once("][CH:")?;
            let (channel, ssid) = line.split_once("] ")?;
            Some(json!({
                "ssid": ssid.trim().trim_end_matches('\u{fffd}').trim(),
                "channel": channel.parse::<u8>().ok()?,
            }))
        })
        .collect()
}
