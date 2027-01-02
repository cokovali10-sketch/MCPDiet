//! Unified downstream MCP client supporting local `stdio` processes and remote Streamable HTTP.

use crate::config::UpstreamConfig;
use crate::http::HttpUpstream;
use crate::json::{parse_json, JsonValue};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// Active MCP connection to a single downstream server (`stdio` or Streamable HTTP).
pub enum UpstreamClient {
    Stdio(StdioUpstream),
    Http(HttpUpstream),
}

impl UpstreamClient {
    /// Connect to a downstream server (`url` selects Streamable HTTP; otherwise `stdio`).
    pub fn connect(cfg: UpstreamConfig) -> Result<Self, String> {
        if cfg.url.is_some() {
            Ok(Self::Http(HttpUpstream::connect(cfg)?))
        } else {
            Ok(Self::Stdio(StdioUpstream::connect(cfg)?))
        }
    }

    /// Fetch the downstream server's full `tools/list` result object.
    pub fn list_tools(&mut self) -> Result<JsonValue, String> {
        match self {
            Self::Stdio(c) => c.list_tools(),
            Self::Http(c) => c.list_tools(),
        }
    }

    /// Forward a `tools/call` invocation to the downstream server.
    pub fn call_tool(&mut self, tool_name: &str, args_json: &str) -> Result<JsonValue, String> {
        match self {
            Self::Stdio(c) => c.call_tool(tool_name, args_json),
            Self::Http(c) => c.call_tool(tool_name, args_json),
        }
    }
}

/// Active stdio MCP connection to a single downstream server.
pub struct StdioUpstream {
    pub cfg: UpstreamConfig,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl StdioUpstream {
    /// Spawn the downstream MCP process and perform the `initialize` handshake.
    pub fn connect(cfg: UpstreamConfig) -> Result<Self, String> {
        let mut cmd = build_command(&cfg);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in &cfg.env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("spawn upstream '{}': {}", cfg.name, e))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("upstream '{}' missing stdin", cfg.name))?;
        let stdout = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| format!("upstream '{}' missing stdout", cfg.name))?,
        );
        let mut client = Self {
            cfg,
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        let init_params = format!(
            "{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"mcpdiet\",\"version\":\"{}\"}}}}",
            env!("CARGO_PKG_VERSION")
        );
        let _ = client.request("initialize", &init_params)?;
        client.notify("notifications/initialized", "{}")?;
        Ok(client)
    }

    /// Fetch the downstream server's full `tools/list` result object.
    pub fn list_tools(&mut self) -> Result<JsonValue, String> {
        self.request("tools/list", "{}")
    }

    /// Forward a `tools/call` invocation to the downstream server.
    pub fn call_tool(&mut self, tool_name: &str, args_json: &str) -> Result<JsonValue, String> {
        let params = format!(
            "{{\"name\":\"{}\",\"arguments\":{}}}",
            crate::json::json_escape(tool_name),
            args_json
        );
        self.request("tools/call", &params)
    }

    fn notify(&mut self, method: &str, params_json: &str) -> Result<(), String> {
        let msg = format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"{}\",\"params\":{}}}\n",
            method, params_json
        );
        self.stdin
            .write_all(msg.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("notify upstream '{}': {}", self.cfg.name, e))
    }

    fn request(&mut self, method: &str, params_json: &str) -> Result<JsonValue, String> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"{}\",\"params\":{}}}\n",
            id, method, params_json
        );
        self.stdin
            .write_all(msg.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("send '{}' to '{}': {}", method, self.cfg.name, e))?;

        let mut line = String::new();
        loop {
            line.clear();
            let n = self
                .stdout
                .read_line(&mut line)
                .map_err(|e| format!("read from '{}': {}", self.cfg.name, e))?;
            if n == 0 {
                return Err(format!("upstream '{}' closed stdout", self.cfg.name));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = parse_json(trimmed) else {
                continue;
            };
            // Skip unrelated notifications without matching id.
            if val.get("id").is_none() {
                continue;
            }
            if let Some(err) = val.get("error") {
                return Err(format!(
                    "upstream '{}' error: {}",
                    self.cfg.name,
                    err.to_json()
                ));
            }
            return Ok(val.get("result").cloned().unwrap_or(JsonValue::Null));
        }
    }
}

impl Drop for StdioUpstream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Resolve Windows batch shims (`npx`, `npm`, `pnpm`, `yarn`, `uvx`) safely via `cmd /C`.
fn build_command(cfg: &UpstreamConfig) -> Command {
    if cfg!(windows) {
        let lower = cfg.command.to_ascii_lowercase();
        let needs_cmd = matches!(lower.as_str(), "npx" | "npm" | "pnpm" | "yarn")
            || lower.ends_with(".cmd")
            || lower.ends_with(".bat");
        if needs_cmd {
            let mut cmd = Command::new("cmd");
            cmd.arg("/C").arg(&cfg.command).args(&cfg.args);
            return cmd;
        }
    }
    let mut cmd = Command::new(&cfg.command);
    cmd.args(&cfg.args);
    cmd
}
