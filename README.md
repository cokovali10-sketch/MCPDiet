# MCPDiet

**Put every MCP server on a Turn-1 token diet.**

Every time you connect MCP servers to Claude Code, Cursor, Antigravity, or Cline, they dump **thousands of tokens of JSON tool schemas** into Turn 1 of every conversation — before you type a single word.

**MCPDiet** is a tiny, **zero-dependency Rust stdio proxy** that sits in front of your MCP servers and exposes **only 3 ultra-compact meta-tools** (~150 tokens total):

1. `mcpdiet_search` — search all connected servers' tools by keyword (returns compact `server::tool — summary` lines).
2. `mcpdiet_schema` — fetch the full `inputSchema` for **only the 1 tool** you are about to call.
3. `mcpdiet_call` — forward `tools/call` to the target upstream MCP server.

---

## Quick Start

```bash
git clone https://github.com/cokovali10-sketch/MCPDiet
cd MCPDiet
cargo build --release

# 1. Create starter config (standard mcpServers format)
./target/release/mcpdiet init mcpdiet.json

# 2. Measure exact Turn-1 token savings across your real MCP servers
./target/release/mcpdiet bench mcpdiet.json
```

### Use in Claude Code / Cursor / Antigravity / Cline

Replace multiple MCP entries with **one** MCPDiet entry:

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

## Why MCPDiet?

- **Zero external runtime dependencies** (pure Rust 2021 `std`)
- **Strict RFC 8259 JSON-RPC 2.0 parser** (handles nested objects, string IDs, UTF-8, `-32700` parse errors)
- **Works with any stdio MCP server** (uses the standard `mcpServers` config format)
- **Clean stdout/stderr separation** (protocol only on `stdout`, logs on `stderr`)
- **Built-in `mcpdiet bench`** to prove exact byte & token savings before you switch

## Verification

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

## License

MIT
