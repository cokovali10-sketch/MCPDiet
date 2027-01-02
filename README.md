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
**MCPDiet** puts all of them behind **3 ultra-compact meta-tools** in a single **~411 KB zero-dependency Rust binary**.

</div>

---

## Live Benchmark (Real Machine)

<div align="center">
  <img src="assets/architecture.svg" alt="MCPDiet -94.8% Turn-1 token savings chart" width="95%" />
  <br /><br />
  <img src="assets/demo.svg" alt="MCPDiet live benchmark terminal demo" width="95%" />
</div>

| Setup | Tools sent on Turn 1 | Schema bytes | Est. tokens | Savings |
|---|---:|---:|---:|---:|
| Raw PRISM MCP server | 20 | 3,840 B | ~960 | — |
| Raw multi-server config (2 servers) | 92 | 14,062 B | ~3,516 | — |
| **Behind MCPDiet (fixed!)** | **3 meta-tools** | **726 B** | **~182** | **94.8%** |

> With 5–10 heavy MCP servers (GitHub + Sentry + Linear + Supabase + Playwright), Turn-1 schemas stay locked at **~182 tokens** instead of 30,000+.

---

## How It Works

```mermaid
flowchart LR
    A["AI Agent (Claude Code / Cursor / Antigravity / Cline)"]
    P["MCPDiet Proxy (3 meta-tools: search · schema · call)"]
    S1["MCP Server 1 (e.g. GitHub)"]
    S2["MCP Server 2 (e.g. PRISM)"]
    S3["MCP Server N (e.g. Sentry)"]
    A <-->|"~182 tokens on Turn 1"| P
    P <--> S1
    P <--> S2
    P <--> S3
```

1. **`mcpdiet_search`** — keyword search across *all* connected servers, returning compact `server::tool — summary` lines.
2. **`mcpdiet_schema`** — fetch full `inputSchema` for **just the 1 tool** the agent is about to invoke.
3. **`mcpdiet_call`** — forward `tools/call` to the target server (supports both `{server, tool}` and `{tool: "server::tool"}`, with a **64 KiB response-size safety cap** so one noisy tool can't blow your context).

---

## Quick Start (30 seconds)

Download a prebuilt binary from [GitHub Releases](https://github.com/cokovali10-sketch/MCPDiet/releases) (`windows-x86_64`, `linux-x86_64`, `macos-arm64`), or build from source:

```bash
git clone https://github.com/cokovali10-sketch/MCPDiet
cd MCPDiet
cargo build --release
```

Import your existing MCP config and benchmark real savings:

```bash
# Automatically imports standard mcpServers configs (skips any self-entry)
mcpdiet import ~/.gemini/config/mcp_config.json --out mcpdiet.json

# Measure exact Turn-1 byte & token savings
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

## Pass-Through Tools & Annotations (v0.6.0)

Hiding every tool behind `mcpdiet_call` saves the most tokens, **but** some MCP clients only trigger native permission prompts and read `destructiveHint` on top-level `tools/list` entries.

In `v0.6.0`, you can keep hot-path or high-risk tools directly at top-level `tools/list` while keeping everything else compressed:

```json
{
  "servers": [
    {
      "name": "github",
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "allow_tools": [],
      "deny_tools": [],
      "passthrough_tools": ["delete_repository", "merge_pull_request"]
    }
  ]
}
```

- **`passthrough_tools`** — exposed directly in `tools/list` with their original `inputSchema` and `annotations`, forwarded straight to the upstream server (with collision protection if two servers share a name).
- **`[destructive]` & `annotations`** — even for non-passthrough tools, `mcpdiet_search` flags `destructiveHint: true` tools with `[destructive]`, and `mcpdiet_schema` returns the tool's full `annotations` block.
- **`allow_tools` / `deny_tools`** — per-server policy filters enforced consistently across `search`, `schema`, `call`, and `passthrough_tools`.

---

## Remote Streamable HTTP Upstreams & Prompt Caching (v0.8.0)

`MCPDiet` now sits in front of **both** local `stdio` MCP servers and remote **Streamable HTTP** servers (`url` + optional `headers` with `${ENV_VAR}` expansion):

```json
{
  "mcpServers": {
    "local-fs": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "."]
    },
    "hosted-api": {
      "url": "https://mcp.example.com/mcp",
      "headers": {
        "Authorization": "Bearer ${MCP_TOKEN}"
      }
    }
  }
}
```

- **Zero extra Rust crates:** `http://` runs over a pure `std::net::TcpStream` HTTP/1.1 client (chunked decoding, `Mcp-Session-Id` tracking, and both `application/json` & `text/event-stream` SSE responses). `https://` uses the OS `curl` binary with strict TLS verification.
- **Prompt caching stays intact:** Turn-1 `tools/list` is **100% static** for the entire session (only the 3 meta-tools + any configured `passthrough_tools`), so prefix caching hits every turn. Calling `mcpdiet_schema` only appends a normal tool result to the conversation tail — and `known_hash` (`v0.7.0`) lets agents skip resending unchanged schemas.

---

## Built-In Reliability Safeguards

- **Zero external runtime dependencies** — pure Rust 2021 `std`, compiles in ~1.5 s.
- **Strict RFC 8259 JSON-RPC 2.0 parser** — preserves string IDs, nested objects, UTF-8, and returns proper `-32700` parse errors.
- **Windows batch-shim resolution** — automatically wraps `npx`, `npm`, `pnpm`, `yarn`, and `.cmd`/`.bat` shims via `cmd /C`.
- **Qualified-name tolerance** — accepts both `{server:"a", tool:"b"}` and `{tool:"a::b"}` when agents mix styles.
- **Response-size guard** — caps single `tools/call` payloads at 64 KiB with a clear truncation notice to protect your context window.
- **Clean stdio separation** — protocol messages only on `stdout`; diagnostics on `stderr`.
- **One broken server won't crash the proxy** — unreachable upstreams log a warning to `stderr` while the rest stay active.

---

## Troubleshooting

| Symptom | Cause / Fix |
|---|---|
| `npx` fails to spawn on Windows | Fixed in `v0.3.0` (`cmd /C` auto-wrapping). |
| Agent passes `tool: "server::name"` | Fixed in `v0.3.0` (`split_qualified`). |
| One upstream server errors at startup | Logged to `stderr`; verify the command works standalone. |
| Want to avoid a config loop | `mcpdiet import` automatically skips any entry named `mcpdiet`. |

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
