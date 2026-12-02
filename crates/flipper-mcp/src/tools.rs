//! Tool registry and dispatch. Each tool wraps a `flipper-core` API call,
//! declares a risk tier, and runs against whichever transport is connected.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use flipper_core::api::{App, GpioPin};
use flipper_core::client::{Client, Transport};
use flipper_core::screen::FlipperKey;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::audit::Audit;
use crate::config::Config;
use crate::connect::{ConnectOptions, Link};
use crate::generate;
use crate::marauder::{self, Action};
use crate::openai;
use crate::safety::{self, Risk};

/// A tool as advertised to MCP clients.
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub risk: Risk,
    pub schema: Value,
}

/// Shared server state: config plus the lazily-opened, cached connection.
#[derive(Clone)]
pub struct Tools {
    config: Arc<Config>,
    link: Arc<Mutex<Option<Link>>>,
    audit: Audit,
}

/// Open the link if needed, run `$body` against the connected `Client` (bound
/// to `$c`), and drop the cached link on error so the next call reconnects.
/// `$body` evaluates to `anyhow::Result<String>`; it is monomorphised once per
/// transport arm.
macro_rules! dispatch {
    ($self:expr, |$c:ident| $body:block) => {{
        {
            let mut guard = $self.link.lock().await;
            if guard.is_none() {
                let opts =
                    ConnectOptions::from_config(&$self.config).map_err(|e| e.to_string())?;
                let link = Link::open(&opts)
                    .await
                    .map_err(|e| format!("connect failed: {e:#}"))?;
                *guard = Some(link);
            }
            let result: anyhow::Result<String> = match guard.as_ref().expect("link present") {
                Link::Usb($c) => async { $body }.await,
                #[cfg(feature = "ble")]
                Link::Ble($c) => async { $body }.await,
            };
            if result.is_err() {
                *guard = None;
            }
            result.map_err(|e| format!("{e:#}"))
        }
    }};
}

impl Tools {
    pub fn new(config: Config) -> Self {
        let audit = Audit::new(config.audit.resolved_path());
        Self {
            config: Arc::new(config),
            link: Arc::new(Mutex::new(None)),
            audit,
        }
    }

    /// Tools visible to clients: Flipper tools always, Marauder tools only
    /// when enabled in config.
    pub fn visible_defs(&self) -> Vec<ToolDef> {
        let mut defs = tool_defs();
        if self.config.marauder.enabled {
            defs.extend(marauder_tool_defs());
        }
        defs
    }

    pub async fn call(&self, name: &str, args: &Value) -> Result<String, String> {
        let def = all_tool_defs()
            .into_iter()
            .find(|d| d.name == name)
            .ok_or_else(|| format!("unknown tool '{name}'"))?;
        let risk = def.risk.label();

        if let Err(refusal) = safety::check(&self.config.safety, def.risk) {
            self.audit.record(name, risk, "refused", &refusal, args);
            return Err(refusal);
        }

        let result = self.call_inner(name, args).await;
        match &result {
            Ok(_) => self.audit.record(name, risk, "ok", "", args),
            Err(e) => self.audit.record(name, risk, "error", e, args),
        }
        result
    }

    async fn call_inner(&self, name: &str, args: &Value) -> Result<String, String> {
        if name.starts_with("marauder_") {
            if !self.config.marauder.enabled {
                return Err(
                    "marauder tools are disabled; set [marauder] enabled = true in the config"
                        .to_string(),
                );
            }
            let action = marauder_action(name, args).map_err(|e| e.to_string())?;
            return dispatch!(self, |c| { marauder::run(c, &action).await });
        }

        match name {
            "flipper_info" => dispatch!(self, |c| { info(c).await }),
            "flipper_battery" => dispatch!(self, |c| { battery(c).await }),
            "flipper_list" => {
                let path = arg_str(args, "path").unwrap_or_else(|| "/ext".to_string());
                dispatch!(self, |c| { list(c, &path).await })
            }
            "flipper_stat" => {
                let path = req_str(args, "path")?;
                dispatch!(self, |c| { stat(c, &path).await })
            }
            "flipper_read" => {
                let path = req_str(args, "path")?;
                let max = arg_u64(args, "max_bytes").unwrap_or(65536) as usize;
                dispatch!(self, |c| { read(c, &path, max).await })
            }
            "flipper_screen" => {
                let out = arg_str(args, "out_path");
                dispatch!(self, |c| { screen(c, out.as_deref()).await })
            }
            "flipper_app_error" => dispatch!(self, |c| { app_error(c).await }),
            "flipper_alert" => dispatch!(self, |c| {
                c.play_alert().await?;
                Ok("alert played".to_string())
            }),
            "flipper_gpio_read" => {
                let pin = req_pin(args)?;
                dispatch!(self, |c| {
                    let high = c.gpio_read(pin).await?;
                    Ok(format!("level {}", if high { "high" } else { "low" }))
                })
            }
            "flipper_write" => {
                let path = req_str(args, "path")?;
                let data = write_payload(args)?;
                dispatch!(self, |c| {
                    c.write(&path, &data).await?;
                    Ok(format!("wrote {} bytes to {path}", data.len()))
                })
            }
            "flipper_mkdir" => {
                let path = req_str(args, "path")?;
                dispatch!(self, |c| {
                    c.make_directories(&path).await?;
                    Ok(format!("created {path}"))
                })
            }
            "flipper_rename" => {
                let from = req_str(args, "from")?;
                let to = req_str(args, "to")?;
                dispatch!(self, |c| {
                    c.rename(&from, &to).await?;
                    Ok(format!("moved {from} -> {to}"))
                })
            }
            "flipper_emulate" => {
                let path = req_str(args, "path")?;
                let secs = arg_u64(args, "duration_secs").unwrap_or(5);
                dispatch!(self, |c| { emulate(c, &path, secs).await })
            }
            "flipper_press" => {
                let key = req_str(args, "key")?;
                let long = arg_bool(args, "long").unwrap_or(false);
                dispatch!(self, |c| { press(c, &key, long).await })
            }
            "flipper_gpio_set" => {
                let pin = req_pin(args)?;
                let output = req_str(args, "mode")?.eq_ignore_ascii_case("output");
                let pull = arg_str(args, "pull").and_then(|p| match p.as_str() {
                    "up" => Some(true),
                    "down" => Some(false),
                    _ => None,
                });
                dispatch!(self, |c| {
                    c.gpio_set_mode(pin, output, pull).await?;
                    Ok(format!(
                        "pin set to {}",
                        if output { "output" } else { "input" }
                    ))
                })
            }
            "flipper_gpio_write" => {
                let pin = req_pin(args)?;
                let level = arg_bool(args, "level").unwrap_or(false);
                dispatch!(self, |c| {
                    c.gpio_write(pin, level).await?;
                    Ok(format!("pin driven {}", if level { "high" } else { "low" }))
                })
            }
            "flipper_delete" => {
                let path = req_str(args, "path")?;
                let recursive = arg_bool(args, "recursive").unwrap_or(false);
                dispatch!(self, |c| {
                    c.delete(&path, recursive).await?;
                    Ok(format!("deleted {path}"))
                })
            }
            "flipper_tx" => {
                let path = req_str(args, "path")?;
                let button = arg_str(args, "button").unwrap_or_default();
                dispatch!(self, |c| { tx(c, &path, &button).await })
            }
            "flipper_bad_usb_load" => {
                let path = req_str(args, "path")?;
                dispatch!(self, |c| {
                    c.load_bad_keyboard_script(&path).await?;
                    Ok(format!(
                        "loaded {path} into Bad USB — the operator presses Run on the device"
                    ))
                })
            }
            "flipper_app_start" => {
                let app_name = req_str(args, "name")?;
                let app_args = arg_str(args, "args").unwrap_or_default();
                dispatch!(self, |c| {
                    c.start_app(&app_name, &app_args).await?;
                    Ok(format!("started app '{app_name}'"))
                })
            }
            "flipper_reboot" => dispatch!(self, |c| {
                c.reboot().await?;
                Ok("reboot requested".to_string())
            }),
            "flipper_raw" => {
                let request = req_str(args, "request")?;
                dispatch!(self, |c| {
                    let resp = c.raw_json(&request).await?;
                    Ok(resp)
                })
            }
            "flipper_generate" => {
                let kind = generate::Kind::parse(&req_str(args, "kind")?)
                    .map_err(|e| e.to_string())?;
                let prompt = req_str(args, "prompt")?;
                let save = arg_str(args, "save_path");
                let raw = openai::chat(&self.config.openai, kind.system_prompt(), &prompt, None)
                    .await
                    .map_err(|e| format!("{e:#}"))?;
                let content = generate::strip_fences(&raw);
                match save {
                    Some(mut path) => {
                        if std::path::Path::new(&path).extension().is_none() {
                            path = format!("{path}.{}", kind.extension());
                        }
                        let data = content.clone().into_bytes();
                        let note = dispatch!(self, |c| {
                            c.write(&path, &data).await?;
                            Ok(format!("saved {} bytes to {path}", data.len()))
                        })?;
                        Ok(format!("{note}\n\n{content}"))
                    }
                    None => Ok(content),
                }
            }
            "identify_device" => {
                let image_path = req_str(args, "image_path")?;
                let bytes = std::fs::read(&image_path)
                    .map_err(|e| format!("reading {image_path}: {e}"))?;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                let mime = mime_for_path(&image_path);
                let system = "You are a hardware security analyst. Identify the device in the \
                    image (make/model/type) and summarise its likely attack surface: relevant \
                    RF/NFC/RFID/IR protocols and how a Flipper Zero or Marauder might interact \
                    with it. Be concise and note uncertainty.";
                let text = openai::chat(
                    &self.config.openai,
                    system,
                    "Identify this device and its attack surface.",
                    Some((mime, b64)),
                )
                .await
                .map_err(|e| format!("{e:#}"))?;
                Ok(text)
            }
            "audit_tail" => {
                let limit = arg_u64(args, "limit").unwrap_or(20) as usize;
                let entries = self.audit.tail(limit).map_err(|e| e.to_string())?;
                Ok(serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string()))
            }
            other => Err(format!("tool '{other}' is listed but not wired up")),
        }
    }
}

fn mime_for_path(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "image/png",
    }
}

// --- tool handlers (generic over transport) ------------------------------

async fn info<T: Transport>(c: &Client<T>) -> anyhow::Result<String> {
    let device = c.device_info().await?;
    let power = c.power_info().await?;
    let storage = c.storage_info("/ext").await?;
    let mut obj = serde_json::Map::new();
    for (k, v) in device {
        obj.insert(format!("device.{k}"), json!(v));
    }
    for (k, v) in power {
        obj.insert(format!("power.{k}"), json!(v));
    }
    obj.insert("storage.total_bytes".into(), json!(storage.total_space));
    obj.insert("storage.free_bytes".into(), json!(storage.free_space));
    Ok(serde_json::to_string_pretty(&Value::Object(obj))?)
}

async fn battery<T: Transport>(c: &Client<T>) -> anyhow::Result<String> {
    let power = c.power_info().await?;
    let obj: serde_json::Map<String, Value> =
        power.into_iter().map(|(k, v)| (k, json!(v))).collect();
    Ok(serde_json::to_string_pretty(&Value::Object(obj))?)
}

async fn list<T: Transport>(c: &Client<T>, path: &str) -> anyhow::Result<String> {
    let entries = c.list(path).await?;
    let items: Vec<Value> = entries
        .into_iter()
        .map(|e| {
            json!({
                "name": e.name,
                "type": if e.is_directory { "dir" } else { "file" },
                "size": e.size,
            })
        })
        .collect();
    Ok(serde_json::to_string_pretty(
        &json!({ "path": path, "entries": items }),
    )?)
}

async fn stat<T: Transport>(c: &Client<T>, path: &str) -> anyhow::Result<String> {
    let e = c.stat(path).await?;
    Ok(serde_json::to_string_pretty(&json!({
        "name": e.name,
        "type": if e.is_directory { "dir" } else { "file" },
        "size": e.size,
    }))?)
}

async fn read<T: Transport>(c: &Client<T>, path: &str, max: usize) -> anyhow::Result<String> {
    let bytes = c.read_with_limit(path, max).await?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let text = std::str::from_utf8(&bytes).ok().map(|s| s.to_string());
    Ok(serde_json::to_string_pretty(&json!({
        "path": path,
        "size": bytes.len(),
        "text": text,
        "base64": b64,
    }))?)
}

async fn screen<T: Transport>(c: &Client<T>, out_path: Option<&str>) -> anyhow::Result<String> {
    let frame = c.capture_screen(Duration::from_secs(5)).await?;
    if let Some(path) = out_path {
        let (w, h, gray) = frame.grayscale();
        write_png(path, w, h, &gray)?;
        Ok(format!("screen saved to {path} ({w}x{h})"))
    } else {
        Ok(frame.ascii())
    }
}

async fn app_error<T: Transport>(c: &Client<T>) -> anyhow::Result<String> {
    match c.app_error().await? {
        Some(e) => Ok(format!("app error: {e}")),
        None => Ok("no app error".to_string()),
    }
}

async fn emulate<T: Transport>(c: &Client<T>, path: &str, secs: u64) -> anyhow::Result<String> {
    let app = app_for_path(path)?;
    c.emulate(app, path).await?;
    tokio::time::sleep(Duration::from_secs(secs.clamp(1, 60))).await;
    let _ = c.exit_app().await;
    Ok(format!("emulated {path} for {secs}s"))
}

async fn press<T: Transport>(c: &Client<T>, key: &str, long: bool) -> anyhow::Result<String> {
    let k = FlipperKey::parse_key(key)
        .ok_or_else(|| anyhow::anyhow!("unknown key '{key}' (up|down|left|right|ok|back)"))?;
    c.press(k, long).await?;
    Ok(format!("pressed {key}{}", if long { " (long)" } else { "" }))
}

async fn tx<T: Transport>(c: &Client<T>, path: &str, button: &str) -> anyhow::Result<String> {
    let app = app_for_path(path)?;
    c.transmit_once(app, path, button).await?;
    Ok(format!("transmitted {path}"))
}

fn app_for_path(path: &str) -> anyhow::Result<App> {
    let ext = path.rsplit('.').next().unwrap_or("");
    App::for_extension(ext).ok_or_else(|| anyhow::anyhow!("no app handles .{ext} files"))
}

fn write_png(path: &str, w: usize, h: usize, gray: &[u8]) -> anyhow::Result<()> {
    let file = std::fs::File::create(path)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(gray)?;
    Ok(())
}

// --- argument helpers ----------------------------------------------------

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn req_str(args: &Value, key: &str) -> Result<String, String> {
    arg_str(args, key).ok_or_else(|| format!("missing required argument '{key}'"))
}

fn arg_u64(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(|v| v.as_u64())
}

fn arg_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(|v| v.as_bool())
}

fn req_pin(args: &Value) -> Result<GpioPin, String> {
    let name = req_str(args, "pin")?;
    GpioPin::parse_name(&name)
        .ok_or_else(|| format!("unknown pin '{name}' (pc0|pc1|pc3|pb2|pb3|pa4|pa6|pa7)"))
}

fn write_payload(args: &Value) -> Result<Vec<u8>, String> {
    if let Some(text) = arg_str(args, "text") {
        return Ok(text.into_bytes());
    }
    if let Some(b64) = arg_str(args, "base64") {
        return base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .map_err(|e| format!("invalid base64: {e}"));
    }
    Err("provide either 'text' or 'base64'".to_string())
}

fn marauder_action(name: &str, args: &Value) -> anyhow::Result<Action> {
    let duration = arg_u64(args, "duration");
    Ok(match name {
        "marauder_commands" => Action::Commands,
        "marauder_list" => Action::List,
        "marauder_stations" => Action::Stations,
        "marauder_ssids" => Action::Ssids,
        "marauder_stop" => Action::Stop,
        "marauder_scan" => Action::Scan {
            duration: duration.unwrap_or(5).clamp(1, 30),
        },
        "marauder_sniff" => Action::Sniff {
            mode: Action::parse_sniff_mode(&req_str(args, "mode").map_err(anyhow_str)?)?,
            duration: duration.unwrap_or(5).clamp(1, 30),
        },
        "marauder_attack" => Action::Attack {
            mode: Action::parse_attack_mode(&req_str(args, "mode").map_err(anyhow_str)?)?,
            ap: arg_u64(args, "ap").map(|n| n as u8),
            ssid: arg_u64(args, "ssid").map(|n| n as u8),
            duration: duration.unwrap_or(3).clamp(1, 10),
        },
        other => anyhow::bail!("unknown marauder tool '{other}'"),
    })
}

fn anyhow_str(s: String) -> anyhow::Error {
    anyhow::anyhow!(s)
}

// --- tool definitions ----------------------------------------------------

pub fn all_tool_defs() -> Vec<ToolDef> {
    let mut defs = tool_defs();
    defs.extend(marauder_tool_defs());
    defs
}

pub fn marauder_tool_defs() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "marauder_commands",
            description: "List the commands the connected Marauder firmware supports (no TX).",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{}}),
        },
        ToolDef {
            name: "marauder_list",
            description: "Read Marauder's current list of discovered access points.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{}}),
        },
        ToolDef {
            name: "marauder_stations",
            description: "Read Marauder's current list of discovered stations.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{}}),
        },
        ToolDef {
            name: "marauder_ssids",
            description: "Read Marauder's saved Wi-Fi names used for probe tests.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{}}),
        },
        ToolDef {
            name: "marauder_scan",
            description: "Passively scan for nearby Wi-Fi access points, then stop (1-30s).",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{"duration":{"type":"integer","description":"seconds, 1-30"}}}),
        },
        ToolDef {
            name: "marauder_sniff",
            description: "Capture bounded Wi-Fi observations: beacon|probe|deauth|pmkid (1-30s).",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"mode":{"type":"string","enum":["beacon","probe","deauth","pmkid"]},"duration":{"type":"integer"}},"required":["mode"]}),
        },
        ToolDef {
            name: "marauder_attack",
            description: "Run a bounded radio attack: deauth (needs 'ap'), probe (needs 'ssid'), beacon, rickroll (1-10s). Active transmission.",
            risk: Risk::Critical,
            schema: json!({"type":"object","properties":{"mode":{"type":"string","enum":["deauth","probe","beacon","rickroll"]},"ap":{"type":"integer","description":"AP index from marauder_list (deauth)"},"ssid":{"type":"integer","description":"SSID index from marauder_ssids (probe)"},"duration":{"type":"integer"}},"required":["mode"]}),
        },
        ToolDef {
            name: "marauder_stop",
            description: "Stop a scan left running on the Marauder.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{}}),
        },
    ]
}

pub fn tool_defs() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "flipper_info",
            description: "Device, firmware, power and SD-card facts.",
            risk: Risk::Low,
            schema: json!({"type": "object", "properties": {}}),
        },
        ToolDef {
            name: "flipper_battery",
            description: "Battery level, charge state and health.",
            risk: Risk::Low,
            schema: json!({"type": "object", "properties": {}}),
        },
        ToolDef {
            name: "flipper_list",
            description: "List a directory on the Flipper SD card.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{"path":{"type":"string","description":"default /ext"}}}),
        },
        ToolDef {
            name: "flipper_stat",
            description: "Stat a single file or directory.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        },
        ToolDef {
            name: "flipper_read",
            description: "Read a file; returns UTF-8 text when possible plus base64.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"max_bytes":{"type":"integer"}},"required":["path"]}),
        },
        ToolDef {
            name: "flipper_screen",
            description: "Capture the 128x64 display as ASCII, or save a PNG when out_path is given.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{"out_path":{"type":"string"}}}),
        },
        ToolDef {
            name: "flipper_app_error",
            description: "Report the last app error, if any.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{}}),
        },
        ToolDef {
            name: "flipper_alert",
            description: "Beep, blink and vibrate to locate the device.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{}}),
        },
        ToolDef {
            name: "flipper_gpio_read",
            description: "Read a GPIO pin configured as input.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{"pin":{"type":"string"}},"required":["pin"]}),
        },
        ToolDef {
            name: "flipper_write",
            description: "Write a file to the SD card from text or base64.",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"text":{"type":"string"},"base64":{"type":"string"}},"required":["path"]}),
        },
        ToolDef {
            name: "flipper_mkdir",
            description: "Create a directory (parents included).",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        },
        ToolDef {
            name: "flipper_rename",
            description: "Rename or move a file or directory.",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"from":{"type":"string"},"to":{"type":"string"}},"required":["from","to"]}),
        },
        ToolDef {
            name: "flipper_emulate",
            description: "Emulate an NFC/RFID/iButton file for a bounded time.",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"duration_secs":{"type":"integer"}},"required":["path"]}),
        },
        ToolDef {
            name: "flipper_press",
            description: "Press a navigation key: up|down|left|right|ok|back.",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"key":{"type":"string"},"long":{"type":"boolean"}},"required":["key"]}),
        },
        ToolDef {
            name: "flipper_gpio_set",
            description: "Set a GPIO pin to input or output (with optional pull up/down).",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"pin":{"type":"string"},"mode":{"type":"string","enum":["input","output"]},"pull":{"type":"string","enum":["up","down","none"]}},"required":["pin","mode"]}),
        },
        ToolDef {
            name: "flipper_gpio_write",
            description: "Drive a GPIO output pin high or low.",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"pin":{"type":"string"},"level":{"type":"boolean"}},"required":["pin","level"]}),
        },
        ToolDef {
            name: "flipper_delete",
            description: "Delete a file or directory (recursive optional).",
            risk: Risk::High,
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"recursive":{"type":"boolean"}},"required":["path"]}),
        },
        ToolDef {
            name: "flipper_tx",
            description: "Transmit a .sub or .ir signal once. Active RF.",
            risk: Risk::High,
            schema: json!({"type":"object","properties":{"path":{"type":"string"},"button":{"type":"string"}},"required":["path"]}),
        },
        ToolDef {
            name: "flipper_bad_usb_load",
            description: "Load a BadUSB/DuckyScript file; the operator presses Run on the device.",
            risk: Risk::High,
            schema: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        },
        ToolDef {
            name: "flipper_app_start",
            description: "Start an app by loader name (e.g. Sub-GHz, NFC).",
            risk: Risk::High,
            schema: json!({"type":"object","properties":{"name":{"type":"string"},"args":{"type":"string"}},"required":["name"]}),
        },
        ToolDef {
            name: "flipper_reboot",
            description: "Restart the Flipper.",
            risk: Risk::High,
            schema: json!({"type":"object","properties":{}}),
        },
        ToolDef {
            name: "flipper_raw",
            description: "Send a raw protobuf RPC request as JSON (full device surface).",
            risk: Risk::High,
            schema: json!({"type":"object","properties":{"request":{"type":"string","description":"JSON protobuf Main message"}},"required":["request"]}),
        },
        ToolDef {
            name: "flipper_generate",
            description: "Generate a payload from a description via the configured OpenAI endpoint: kind = badusb|evil_portal|subghz|infrared|nfc. Optionally save_path to write it to the device.",
            risk: Risk::Medium,
            schema: json!({"type":"object","properties":{"kind":{"type":"string","enum":["badusb","evil_portal","subghz","infrared","nfc"]},"prompt":{"type":"string"},"save_path":{"type":"string","description":"optional device path to write the result to"}},"required":["kind","prompt"]}),
        },
        ToolDef {
            name: "identify_device",
            description: "Analyse a local image via the configured OpenAI vision endpoint: identify the device and its likely attack surface.",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{"image_path":{"type":"string","description":"local image file path"}},"required":["image_path"]}),
        },
        ToolDef {
            name: "audit_tail",
            description: "Return the most recent audit-log entries (tool calls, allowed/refused, ok/error).",
            risk: Risk::Low,
            schema: json!({"type":"object","properties":{"limit":{"type":"integer","description":"default 20"}}}),
        },
    ]
}
