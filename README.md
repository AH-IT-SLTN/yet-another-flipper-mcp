# yet-another-flipper-mcp

An MCP server for the Flipper Zero (and, soon, an attached ESP32 Marauder)
over **USB and Bluetooth LE** — one binary, one config file. Point your local
AI agent at it: Claude Desktop / Claude Code, or Open WebUI via
[Tether](https://github.com/open-webui/tether).

Built on the [FlipperHero CLI](https://github.com/flipper-hero/cli) RPC crates
(MIT) for the transport layer, with an MCP server, a risk gate, and an
OpenAI-compatible generation layer added on top. See [NOTICE](NOTICE).

> **Authorised use only.** This drives RF, NFC, RFID and HID hardware. Only use
> it against devices you own or are explicitly authorised to test.

## Status

- ✅ MCP server over **stdio** (Claude Desktop / Claude Code / Tether local command)
- ✅ MCP server over **Streamable HTTP** (`POST /mcp`, optional bearer token) —
  Tether's HTTP option and other networked clients
- ✅ 22 Flipper tools: storage, info/battery, screen, tx, emulate, BadUSB, apps,
  GPIO, press, reboot, and `flipper_raw` for the full protobuf surface
- ✅ 8 **Marauder** tools (WiFi scan/list/stations/ssids/sniff/attack/stop) via the
  bundled bridge FAP, gated behind `[marauder] enabled`
- ✅ USB + Bluetooth LE transports (`transport = auto|usb|ble`)
- ✅ Risk gate (Low→Critical) with `--read-only` and `allow_high`/`allow_critical`
- ✅ TOML config with OpenAI-compatible endpoint fields
- ✅ Generation tools via the OpenAI endpoint: `flipper_generate`
  (badusb / evil_portal / subghz / infrared / nfc, optional save-to-device) and
  `identify_device` (image → device ID + attack surface)
- ✅ Append-only JSONL audit log of every call, with an `audit_tail` tool

33 tools in all. This completes the original brief; further work is additive.

## Build

```sh
cargo build --release
# binary: target/release/flipper-mcp
```

## Releases

Prebuilt binaries for **macOS (Apple Silicon)** and **Linux x86_64** are attached
to each GitHub release. To cut one, push a tag:

```sh
git tag v0.1.0
git push origin v0.1.0
```

The `release` workflow builds both targets natively and uploads
`flipper-mcp-<tag>-<target>.tar.gz` (binary + README + licences + example config)
plus a SHA-256 for each. CI builds and clippy-checks both targets on every PR.

## Configure

Copy [`config.example.toml`](config.example.toml) to
`~/.config/flipper-mcp/config.toml` and edit. Everything has a default; with a
Flipper plugged in over USB you can run with no config at all.

Key fields:

- `[flipper] transport` — `auto` (USB then BLE), `usb`, or `ble`
- `[openai] base_url` / `api_key` / `model` — used **only** by the server's own
  generation/vision tools; your MCP client supplies the orchestrating model
- `[safety]` — `read_only`, `allow_high`, `allow_critical`

Env overrides: `OPENAI_BASE_URL`, `OPENAI_API_KEY`, `OPENAI_MODEL`,
`FLIPPER_PORT`, `FLIPPER_MCP_READ_ONLY`, `FLIPPER_MCP_ALLOW_HIGH`,
`FLIPPER_MCP_ALLOW_CRITICAL`, `FLIPPER_MCP_CONFIG`.

Inspect what the binary sees and exposes:

```sh
flipper-mcp config-check
flipper-mcp tools
```

## Connect a client

### Claude Desktop / Claude Code (stdio)

```json
{
  "mcpServers": {
    "flipper": {
      "command": "/absolute/path/to/flipper-mcp",
      "args": ["mcp"]
    }
  }
}
```

### Open WebUI via Tether (stdio)

In Tether → **Settings → Integrations → Tools → MCP**, add a server:

```text
Transport:         Local command (stdio)
Executable:        /absolute/path/to/flipper-mcp
Arguments:         ["mcp"]
Working directory: (your choice)
Environment:       {"FLIPPER_MCP_ALLOW_HIGH": "1"}   # only if you want TX etc.
```

Then enable it and select it from the tools menu in Open WebUI.

### Open WebUI via Tether (Streamable HTTP)

Run the server as a listener:

```sh
flipper-mcp http --bind 127.0.0.1:8000
# or set [http] bind / token in the config
```

Then in Tether → **Settings → Integrations → Tools → MCP**:

```text
Transport: Streamable HTTP
URL:       http://127.0.0.1:8000/mcp
Key:       (your [http] token, if set)
```

Use the exact `/mcp` endpoint — Tether rejects alternate paths, query strings
and redirects. Keep the bind on loopback or behind a TLS reverse proxy / tunnel.

### Marauder (WiFi)

Set `[marauder] enabled = true` and install the bridge FAP at
`/ext/apps/GPIO/marauder_bridge.fap` (see
[firmware/marauder_bridge/README.md](firmware/marauder_bridge/README.md)). The
`marauder_*` tools then appear. Attack tools are **Critical** risk and need
`allow_critical`. Flipper and Marauder share the one USB link — the server
launches the bridge app over RPC automatically.

## Generation & vision (OpenAI endpoint)

`flipper_generate` turns a description into a payload via the `[openai]`
endpoint — `kind` is `badusb`, `evil_portal`, `subghz`, `infrared` or `nfc` —
and optionally writes it to the device with `save_path`. `identify_device`
sends a local image to the vision endpoint and returns the device ID and its
likely attack surface. Point `[openai] base_url` at OpenAI, a local model
(Ollama, LM Studio), or Open WebUI's API; the key is sent only when set, so
keyless local endpoints work. These are the only tools that call an LLM — your
MCP client still drives everything else.

## Audit log

Every tool call (allowed, refused, ok, error) appends one JSON line to
`[audit] path` (default `~/.local/state/flipper-mcp/audit.jsonl`). The
`audit_tail` tool returns the most recent entries; `flipper-mcp config-check`
prints the resolved path.

## Safety model

Every tool carries a risk tier, shown in `flipper-mcp tools` and in each tool's
MCP description:

| Tier | Examples | Default |
|---|---|---|
| **Low** | info, list, read, screen, gpio read | always allowed |
| **Medium** | write, mkdir, rename, emulate, press, gpio set/write | always allowed |
| **High** | tx, BadUSB load, app start, delete, reboot, raw | refused unless `allow_high` |
| **Critical** | brute-force / destructive (future tools) | refused unless `allow_critical` |

`read_only = true` (or `--read-only`) refuses everything above Low. Because an
MCP server has no interactive operator, High/Critical are off by default — opt
in through config or the env vars above.

## Licence

MIT (see [LICENSE](LICENSE)). Vendored FlipperHero CLI crates remain under their
MIT licence — see [LICENSE-flipper-hero-cli](LICENSE-flipper-hero-cli) and
[NOTICE](NOTICE).
