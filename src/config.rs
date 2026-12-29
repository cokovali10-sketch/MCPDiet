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
            servers.push(UpstreamConfig {
                name: name.clone(),
                command: cmd,
                args,
                env,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_mcp_servers_config() {
        let raw = r#"{
          "mcpServers": {
            "prism": { "command": "prism.exe", "args": ["mcp"], "env": { "LOG": "0" } }
          }
        }"#;
        let cfg = DietConfig::parse(raw).unwrap();
        assert_eq!(cfg.servers.len(), 1);
        assert_eq!(cfg.servers[0].name, "prism");
        assert_eq!(cfg.servers[0].args, vec!["mcp"]);
        assert_eq!(cfg.servers[0].env.get("LOG").map(String::as_str), Some("0"));
    }
}
