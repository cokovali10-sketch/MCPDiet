//! Configuration loader for `mcpdiet.json` (compatible with standard `mcpServers` format).

use crate::json::{parse_json, JsonValue};
use crate::matcher::matches_any_glob;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// A single downstream MCP server definition (local `stdio` process or remote Streamable HTTP `url`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Optional remote Streamable HTTP endpoint (`http://` or `https://`).
    pub url: Option<String>,
    /// Optional HTTP headers (values support `${ENV_VAR}` expansion).
    pub headers: BTreeMap<String, String>,
    /// Optional whitelist of tool names exposed from this server (empty = allow all).
    pub allow_tools: Vec<String>,
    /// Optional blacklist of tool names hidden and blocked from invocation on this server.
    pub deny_tools: Vec<String>,
    /// Optional hot-path tools exposed directly at top-level `tools/list` with original `annotations`.
    pub passthrough_tools: Vec<String>,
    /// Automatically expose any tool with `annotations.destructiveHint: true` at top-level `tools/list`.
    pub passthrough_destructive: bool,
}

impl UpstreamConfig {
    /// Returns `true` if `tool_name` is permitted by `allow_tools` and `deny_tools` (supports `*`/`?` globs).
    pub fn is_tool_allowed(&self, tool_name: &str) -> bool {
        if matches_any_glob(&self.deny_tools, tool_name) {
            return false;
        }
        if !self.allow_tools.is_empty() {
            return matches_any_glob(&self.allow_tools, tool_name);
        }
        true
    }
}

/// Default per-call response cap (64 KiB) protecting the agent context window.
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// Complete `mcpdiet.json` configuration.
#[derive(Debug, Clone)]
pub struct DietConfig {
    pub servers: Vec<UpstreamConfig>,
    /// Maximum bytes returned from a single `tools/call` before truncation.
    pub max_response_bytes: usize,
    /// Optional path to append structured JSONL audit events on every tool call.
    pub audit_log: Option<String>,
}

impl Default for DietConfig {
    fn default() -> Self {
        Self {
            servers: Vec::new(),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            audit_log: None,
        }
    }
}

impl DietConfig {
    /// Load from a JSON file accepting standard `{"mcpServers": { "name": { "command": "...", "args": [...] } }}`.
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read config {}: {}", path.display(), e))?;
        Self::parse(&raw)
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        let root = parse_json(raw)?;
        let servers_obj = root
            .get("mcpServers")
            .and_then(JsonValue::as_obj)
            .ok_or_else(|| "config missing top-level \"mcpServers\" object".to_string())?;

        let global_passthrough_destructive = root
            .get("passthrough_destructive")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        let mut servers = Vec::new();
        for (name, val) in servers_obj {
            let url = val
                .get("url")
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            let cmd = val
                .get("command")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            if url.is_none() && cmd.is_empty() {
                return Err(format!(
                    "server '{}' must specify either string \"command\" (stdio) or \"url\" (Streamable HTTP)",
                    name
                ));
            }
            let headers = val
                .get("headers")
                .and_then(JsonValue::as_obj)
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), expand_env_vars(s))))
                        .collect()
                })
                .unwrap_or_default();
            let args = val
                .get("args")
                .and_then(JsonValue::as_arr)
                .map(|arr| {
                    arr.iter()
                        .filter_map(JsonValue::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let env = val
                .get("env")
                .and_then(JsonValue::as_obj)
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                        .collect()
                })
                .unwrap_or_default();
            let allow_tools = parse_string_list(val, "allow_tools");
            let deny_tools = parse_string_list(val, "deny_tools");
            let passthrough_tools = parse_string_list(val, "passthrough_tools");
            let passthrough_destructive = val
                .get("passthrough_destructive")
                .and_then(JsonValue::as_bool)
                .unwrap_or(global_passthrough_destructive);
            servers.push(UpstreamConfig {
                name: name.clone(),
                command: cmd,
                args,
                env,
                url,
                headers,
                allow_tools,
                deny_tools,
                passthrough_tools,
                passthrough_destructive,
            });
        }
        let max_response_bytes = root
            .get("max_response_bytes")
            .and_then(JsonValue::as_usize)
            .map(|n| n.clamp(1024, 4 * 1024 * 1024))
            .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES);
        let audit_log = root
            .get("audit_log")
            .and_then(JsonValue::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        Ok(Self {
            servers,
            max_response_bytes,
            audit_log,
        })
    }

    /// Starter config template written by `mcpdiet init`.
    pub fn starter_json() -> &'static str {
        r#"{
  "mcpServers": {
    "example": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "."]
    }
  }
}
"#
    }
}

fn parse_string_list(val: &JsonValue, key: &str) -> Vec<String> {
    val.get(key)
        .and_then(JsonValue::as_arr)
        .map(|arr| {
            arr.iter()
                .filter_map(JsonValue::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Expand `${VAR}` references in HTTP header values from the process environment.
fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let var = &after[..end];
            if let Ok(val) = std::env::var(var) {
                out.push_str(&val);
            }
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_mcp_servers_config() {
        let raw = r#"{
          "mcpServers": {
            "prism": {
              "command": "prism.exe",
              "args": ["mcp"],
              "env": { "LOG": "0" },
              "allow_tools": ["prism_scan", "prism_status"],
              "deny_tools": ["prism_status"]
            }
          }
        }"#;
        let cfg = DietConfig::parse(raw).unwrap();
        assert_eq!(cfg.servers.len(), 1);
        assert_eq!(cfg.servers[0].name, "prism");
        assert_eq!(cfg.servers[0].args, vec!["mcp"]);
        assert_eq!(cfg.servers[0].env.get("LOG").map(String::as_str), Some("0"));
        assert!(cfg.servers[0].is_tool_allowed("prism_scan"));
        assert!(!cfg.servers[0].is_tool_allowed("prism_status"));
        assert!(!cfg.servers[0].is_tool_allowed("prism_other"));
    }

    #[test]
    fn parses_remote_streamable_http_server_config() {
        let raw = r#"{
          "mcpServers": {
            "hosted": {
              "url": "https://mcp.example.com/mcp",
              "headers": { "X-Client": "mcpdiet" }
            }
          }
        }"#;
        let cfg = DietConfig::parse(raw).unwrap();
        assert_eq!(cfg.servers.len(), 1);
        assert_eq!(
            cfg.servers[0].url.as_deref(),
            Some("https://mcp.example.com/mcp")
        );
        assert_eq!(
            cfg.servers[0].headers.get("X-Client").map(String::as_str),
            Some("mcpdiet")
        );
        assert_eq!(cfg.max_response_bytes, DEFAULT_MAX_RESPONSE_BYTES);
    }

    #[test]
    fn parses_custom_max_response_bytes_and_clamps() {
        let raw = r#"{"max_response_bytes": 131072, "mcpServers": {}}"#;
        assert_eq!(DietConfig::parse(raw).unwrap().max_response_bytes, 131072);

        let tiny = r#"{"max_response_bytes": 10, "mcpServers": {}}"#;
        assert_eq!(DietConfig::parse(tiny).unwrap().max_response_bytes, 1024);
    }

    #[test]
    fn parses_passthrough_destructive_global_and_per_server() {
        let raw = r#"{
          "passthrough_destructive": true,
          "mcpServers": {
            "a": { "command": "a.exe" },
            "b": { "command": "b.exe", "passthrough_destructive": false }
          }
        }"#;
        let cfg = DietConfig::parse(raw).unwrap();
        let a = cfg.servers.iter().find(|s| s.name == "a").unwrap();
        let b = cfg.servers.iter().find(|s| s.name == "b").unwrap();
        assert!(a.passthrough_destructive);
        assert!(!b.passthrough_destructive);
    }
}
