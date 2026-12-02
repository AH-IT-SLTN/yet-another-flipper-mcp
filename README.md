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

Stage 1 (this build):

- ✅ MCP server over **stdio** (Claude Desktop / Claude Code / Tether local command)
- ✅ 22 Flipper tools: storage, info/battery, screen, tx, emulate, BadUSB, apps,
  GPIO, press, reboot, and `flipper_raw` for the full protobuf surface
- ✅ USB + Bluetooth LE transports (`transport = auto|usb|ble`)
- ✅ Risk gate (Low→Critical) with `--read-only` and `allow_high`/`allow_critical`
- ✅ TOML config with OpenAI-compatible endpoint fields

Planned next: **Streamable HTTP** transport (Tether HTTP / networked clients),
**Marauder** WiFi tools via the bundled bridge FAP, and the generation/vision
tools that use the OpenAI endpoint.

## Build

```sh
cargo build --release
# binary: target/release/flipper-mcp
```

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

Then enable it and select it from the tools menu in Open WebUI. (Streamable HTTP
is the other transport Tether supports; it is on the roadmap here.)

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
