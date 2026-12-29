# Changelog

## [0.3.0] - 2026-12-29
### Added & Hardened
- **Animated visual assets**: `assets/hero.svg` (animated before/after token-savings banner) and `assets/demo.svg` (animated terminal benchmark).
- **Windows batch-shim resolution** (`src/upstream.rs`): auto-wraps `npx`, `npm`, `pnpm`, `yarn`, `.cmd`, `.bat` via `cmd /C`.
- **Qualified tool-name tolerance** (`src/proxy.rs`): accepts both `{server, tool}` and `{tool: "server::tool"}`.
- **Context-window response guard** (`src/proxy.rs`): caps single `tools/call` responses at 64 KiB with explicit truncation note.
- **Complete `README.md` overhaul**: Mermaid architecture diagram, real 92-tool live benchmark (**94.8% savings**), troubleshooting table, and Shields badges.

## [0.2.0] - 2026-12-29
### Added
- `mcpdiet import <existing.json> [--out mcpdiet.json]` with self-entry loop protection.
- Automated 3-OS GitHub Releases workflow (`.github/workflows/release.yml`).

## [0.1.0] - 2026-12-29
### Added
- Initial zero-dependency Rust stdio MCP proxy exposing 3 meta-tools (`mcpdiet_search`, `mcpdiet_schema`, `mcpdiet_call`), strict RFC 8259 JSON parser, keyword index, and `mcpdiet bench`.
