//! Configuration loader for `mcpdiet.json` (compatible with standard `mcpServers` format).

use crate::json::{parse_json, JsonValue};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// A single downstream stdio MCP server definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Optional whitelist of tool names exposed from this server (empty = allow all).
    pub allow_tools: Vec<String>,
    /// Optional blacklist of tool names hidden and blocked from invocation on this server.
    pub deny_tools: Vec<String>,
    /// Optional hot-path tools exposed directly at top-level `tools/list` with original `annotations`.
    pub passthrough_tools: Vec<String>,
}

impl UpstreamConfig {
    /// Returns `true` if `tool_name` is permitted by `allow_tools` and `deny_tools`.
    pub fn is_tool_allowed(&self, tool_name: &str) -> bool {
        if self.deny_tools.iter().any(|d| d == tool_name) {
            return false;
        }
        if !self.allow_tools.is_empty() {
            return self.allow_tools.iter().any(|a| a == tool_name);
        }
        true
    }
}

/// Complete `mcpdiet.json` configuration.
#[derive(Debug, Clone, Default)]
pub struct DietConfig {
    pub servers: Vec<UpstreamConfig>,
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

        let mut servers = Vec::new();
        for (name, val) in servers_obj {
            let cmd = val
                .get("command")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| format!("server '{}' missing string \"command\"", name))?
                .to_string();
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
            servers.push(UpstreamConfig {
                name: name.clone(),
                command: cmd,
                args,
                env,
                allow_tools,
                deny_tools,
                passthrough_tools,
            });
        }
        Ok(Self { servers })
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
}
