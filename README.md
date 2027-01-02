<div align="center">

<img src="assets/hero.svg" alt="MCPDiet — Put every MCP server on a Turn-1 token diet" width="100%" />

<p>
  <a href="https://github.com/cokovali10-sketch/MCPDiet/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/cokovali10-sketch/MCPDiet/ci.yml?branch=main&style=flat-square&label=CI" alt="CI" /></a>
  <a href="https://github.com/cokovali10-sketch/MCPDiet/releases"><img src="https://img.shields.io/github/v/release/cokovali10-sketch/MCPDiet?style=flat-square&color=10b981" alt="Release" /></a>
  <img src="https://img.shields.io/badge/Rust-2021-orange?style=flat-square&logo=rust" alt="Rust 2021" />
  <img src="https://img.shields.io/badge/dependencies-0-22d3ee?style=flat-square" alt="Zero Dependencies" />
  <img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="MIT License" />
</p>

**Every connected MCP server dumps thousands of tokens of JSON tool schemas into Turn 1 of every chat.**  
**MCPDiet** puts **both local `stdio` and remote Streamable HTTP MCP servers** behind **3 ultra-compact meta-tools** in a single **zero-dependency Rust binary (~480 KB)**.

</div>

---

## Live Benchmark (Real Machine)

<div align="center">
  <img src="assets/architecture.svg" alt="MCPDiet -94.8% Turn-1 token savings chart" width="95%" />
  <br /><br />
  <img src="assets/demo.svg" alt="MCPDiet live benchmark terminal demo" width="95%" />
  <br /><br />
  <img src="assets/dashboard-v1.svg" alt="MCPDiet v1.0.0 local web dashboard and capabilities" width="95%" />
</div>

| Setup | Tools sent on Turn 1 | Schema bytes | Est. tokens | Savings |
|---|---:|---:|---:|---:|
| Raw PRISM MCP server | 20 | 3,840 B | ~960 | — |
| Raw multi-server config (2 servers) | 92 | 14,062 B | ~3,516 | — |
| **Behind MCPDiet (fixed!)** | **3 meta-tools** | **726 B** | **~182** | **94.8%** |

> With 5–10 heavy MCP servers (GitHub + Sentry + Linear + Supabase + Playwright), Turn-1 schemas stay locked at **~182 tokens** instead of 30,000+. If you add `passthrough_tools`, `mcpdiet bench` measures the exact combined `tools/list` payload honestly.

---

## How It Works

```mermaid
flowchart LR
    A["AI Agent (Claude Code / Cursor / Antigravity / Cline)"]
    P["MCPDiet Proxy (search · schema · call + optional passthrough)"]
    S1["Local stdio MCP (npx / binary)"]
    S2["Remote Streamable HTTP MCP (JSON / SSE)"]
    A <-->|"Static prefix (~182 tok)"| P
    P <--> S1
    P <--> S2
```

1. **`mcpdiet_search`** — keyword search across *all* connected servers, returning compact `server::tool [destructive] — summary` lines.
2. **`mcpdiet_schema`** — fetch full `inputSchema`, `annotations`, and a deterministic 64-bit FNV-1a **`schema_hash`**. Pass `known_hash` on later turns to get a tiny `schema unchanged` cache hit instead of resending the JSON.
3. **`mcpdiet_call`** — forward `tools/call` to the target server (supports both `{server, tool}` and `{tool: "server::tool"}`, with a configurable `max_response_bytes` cap — default **64 KiB**).

---

## Quick Start (30 seconds)

Download a prebuilt binary from [GitHub Releases](https://github.com/cokovali10-sketch/MCPDiet/releases) (`windows-x86_64`, `linux-x86_64`, `macos-arm64`), or build from source:

```bash
git clone https://github.com/cokovali10-sketch/MCPDiet
cd MCPDiet
cargo build --release
```

Import your existing config, health-check every server, and benchmark real savings:

```bash
# Convert standard mcpServers config (preserves stdio and url/headers; skips self-entry)
mcpdiet import ~/.gemini/config/mcp_config.json --out mcpdiet.json

# Health-check handshake latency, tool counts, destructive hints, and unset env headers
mcpdiet doctor mcpdiet.json

# Measure exact Turn-1 byte & token savings (supports --json)
mcpdiet bench mcpdiet.json
```

Replace your multiple MCP entries with **one** MCPDiet entry in Claude Code, Cursor, Antigravity, or Cline:

```json
{
  "mcpServers": {
    "mcpdiet": {
      "command": "/path/to/mcpdiet",
      "args": ["proxy", "/path/to/mcpdiet.json"]
    }
  }
}
```

---

## Full Configuration Example (stdio + Streamable HTTP + Policies)

```json
{
  "max_response_bytes": 65536,
  "mcpServers": {
    "local-fs": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "."],
      "allow_tools": [],
      "deny_tools": [],
      "passthrough_tools": ["read_file"]
    },
    "hosted-api": {
      "url": "https://mcp.example.com/mcp",
      "headers": {
        "Authorization": "Bearer ${MCP_TOKEN}"
      },
      "passthrough_tools": ["delete_resource"]
    }
  }
}
```

### Configuration Options

| Field | Scope | Description |
|---|---|---|
| `max_response_bytes` | Root | Cap for a single `tools/call` response before truncation (default `65536`, clamped `1024..=4194304`). |
| `audit_log` | Root | Optional JSONL file path for structured runtime call audit events (`ts`, `server`, `tool`, `duration_ms`, `bytes_out`, `truncated`, `error`). |
| `command`, `args`, `env` | Server | Local `stdio` MCP process (auto-wraps `npx`/`npm`/`pnpm`/`yarn`/`.cmd`/`.bat` via `cmd /C` on Windows). |
| `url`, `headers` | Server | Remote **Streamable HTTP** endpoint (`http://` via pure `std` TCP, `https://` via system `curl` with strict TLS). Header values expand `${ENV_VAR}`. |
| `allow_tools` / `deny_tools` | Server | Per-server policy filters supporting `*`/`?` globs, enforced across `search`, `schema`, `call`, and `passthrough_tools`. |
| `passthrough_tools` | Server | Hot-path or high-risk tools (supports `*`/`?` globs) exposed directly at top-level `tools/list` with their original `inputSchema` and `annotations`. |
| `passthrough_destructive` | Root / Server | Auto-expose every tool with `annotations.destructiveHint: true` at top-level `tools/list` without maintaining a manual list (`v1.1.0`). |

---

## FAQ — What Engineers Usually Ask

**Does `mcpdiet_call` hide native client permission prompts and `destructiveHint`?**  
Yes, for tools hidden behind `mcpdiet_call`, the client only sees the wrapper args. In `v0.6.0+`, add high-risk or hot-path tools to **`passthrough_tools`** so they appear directly in top-level `tools/list` with their real name and original `annotations`. Non-passthrough tools are still tagged `[destructive]` in `mcpdiet_search` and return full `annotations` in `mcpdiet_schema`. Run `mcpdiet bench` to get automatic `recommended_passthrough` hints.

**How does prompt caching behave across turns?**  
Turn-1 `tools/list` is **100% static** for the entire session (only the 3 meta-tools + any configured `passthrough_tools`). Prefix caching hits cleanly on every turn. Calling `mcpdiet_schema` appends a normal tool result to the conversation tail without invalidating cached tool definitions, and **`known_hash`** (`v0.7.0`) lets agents skip resending unchanged schemas.

**Are remote Streamable HTTP MCP servers supported?**  
Yes (`v0.8.0+`). Configure `url` + optional `headers` (`${ENV_VAR}` expansion). Both `application/json` and `text/event-stream` (SSE) responses, `Transfer-Encoding: chunked`, and `Mcp-Session-Id` tracking are supported. Plain `http://` uses `std::net::TcpStream`; `https://` delegates to system `curl` with strict TLS verification so the Rust binary keeps **zero external crates**.

**What about MCP `resources` and `prompts`?**  
`MCPDiet` intentionally focuses on `tools` right now — that's where 90%+ of Turn-1 context bloat comes from, and keeping capabilities minimal guarantees a tiny binary and static prefix.

**One of my servers fails to start — does the whole proxy crash?**  
No. Failed upstreams log a warning to `stderr` while healthy servers keep working. Run `mcpdiet doctor mcpdiet.json` to diagnose handshake latency, tool counts, and missing env vars (`exit 1` if any server fails).

---

## CLI Commands

| Command | Description |
|---|---|
| `mcpdiet init [file]` | Write a starter `mcpdiet.json` config. |
| `mcpdiet import <cfg> [--out file]` | Convert standard `mcpServers` config (local `stdio` and remote `url`/`headers`; skips self-entry). |
| `mcpdiet doctor <file>` | Health-check every upstream (`stdio`/`http`), latency in `ms`, tool count, destructive hints, and unset env headers. |
| `mcpdiet bench <file> [--json]` | Measure exact Turn-1 byte & token savings (includes `passthrough_tools` cost & `recommended_passthrough`). |
| `mcpdiet ui <file> [--port 4040]` | Launch zero-dependency local web dashboard on `127.0.0.1` (KPIs, server bars, live fuzzy search, schema inspector). |
| `mcpdiet export-client <client> [file]` | Generate copy-paste config for `claude`, `cursor`, `vscode`, `cline`, `antigravity`, `windsurf`, or `zed`. |
| `mcpdiet completions <shell>` | Print shell completions for `bash`, `zsh`, `fish`, or `powershell`. |
| `mcpdiet proxy <file>` | Run the stdio JSON-RPC 2.0 MCP proxy. |
| `mcpdiet version` | Print version. |

---

## Release Highlights

- **`v1.1.0`** — **`passthrough_destructive: true`** (root & per-server override) to automatically promote every `destructiveHint: true` tool to top-level `tools/list`.
- **`v1.0.0`** — **3,063 LOC pure zero-dep Rust (~647 KB)**, 19/19 tests: glob/synonym/typo-tolerant search & policy matcher (`*`/`?` in `allow_tools`/`deny_tools`/`passthrough_tools`), built-in local web dashboard (`mcpdiet ui`), structured JSONL `audit_log`, `mcpdiet export-client` (7 clients), and shell `completions`.
- **`v0.9.0`** — `mcpdiet doctor`, configurable `max_response_bytes`, honest `bench` accounting including `passthrough_tools`, complete FAQ & docs.
- **`v0.8.0`** — Remote **Streamable HTTP** upstreams (`url`, `${ENV_VAR}` `headers`, JSON + SSE, chunked decoding, `Mcp-Session-Id`).
- **`v0.7.0`** — 64-bit FNV-1a **`schema_hash` / `known_hash`** cache validation in `mcpdiet_schema` (`schema_cache_hits` stat) and `recommended_passthrough` hints in `bench`.
- **`v0.6.0`** — **`passthrough_tools`** at top-level `tools/list`, `[destructive]` tag in `search`, full `annotations` in `schema`.
- **`v0.5.0`** — Per-server `allow_tools` / `deny_tools` policy filters.
- **`v0.4.0`** — Per-server `bench` breakdown, `--json`, exact `server::tool` ranking boost, session stats on `stderr`.
- **`v0.3.0`** — Windows `cmd /C` shim resolution, `server::tool` qualified-name tolerance, 64 KiB response-size safety cap.

---

## Verification

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

## License

MIT
