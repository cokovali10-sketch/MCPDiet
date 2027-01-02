//! Stdio JSON-RPC 2.0 MCP proxy exposing only 3 ultra-compact meta-tools:
//! `mcpdiet_search`, `mcpdiet_schema`, and `mcpdiet_call`.

use crate::config::DietConfig;
use crate::index::ToolIndex;
use crate::json::{json_escape, parse_json, JsonValue};
use crate::upstream::UpstreamClient;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};

/// The entire upfront schema sent to the AI agent (~260 tokens total instead of 30,000+!).
pub const META_TOOLS_JSON: &str = r#"{"tools":[{"name":"mcpdiet_search","description":"Search all connected MCP servers' tools by keyword. Returns compact server::tool lines.","inputSchema":{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}},{"name":"mcpdiet_schema","description":"Fetch full inputSchema for one tool before calling it.","inputSchema":{"type":"object","properties":{"server":{"type":"string"},"tool":{"type":"string"}},"required":["server","tool"]}},{"name":"mcpdiet_call","description":"Invoke a tool on a connected MCP server.","inputSchema":{"type":"object","properties":{"server":{"type":"string"},"tool":{"type":"string"},"arguments":{"type":"object"}},"required":["server","tool"]}}]}"#;

/// Runtime proxy session counters emitted to stderr on shutdown.
#[derive(Debug, Default, Clone, Copy)]
pub struct SessionStats {
    pub searches: usize,
    pub schema_fetches: usize,
    pub calls_forwarded: usize,
    pub truncations: usize,
    pub bytes_truncated: usize,
}

/// Live MCPDiet proxy state.
pub struct DietProxy {
    pub index: ToolIndex,
    pub stats: SessionStats,
    clients: BTreeMap<String, UpstreamClient>,
}

impl DietProxy {
    /// Connect to all configured upstream servers, index their tools, and return the ready proxy.
    pub fn start(cfg: &DietConfig) -> Self {
        let mut index = ToolIndex::default();
        let mut clients = BTreeMap::new();
        for server in &cfg.servers {
            match UpstreamClient::connect(server.clone()) {
                Ok(mut client) => {
                    match client.list_tools() {
                        Ok(list) => {
                            index.ingest_tools_list(&server.name, &list);
                            index.tools.retain(|t| {
                                t.server != server.name || server.is_tool_allowed(&t.name)
                            });
                        }
                        Err(e) => eprintln!("[mcpdiet] warn: {}: {}", server.name, e),
                    }
                    clients.insert(server.name.clone(), client);
                }
                Err(e) => eprintln!("[mcpdiet] warn: {}", e),
            }
        }
        Self {
            index,
            stats: SessionStats::default(),
            clients,
        }
    }

    /// Run the blocking stdio JSON-RPC 2.0 event loop (stdout = protocol only, stderr = logs).
    pub fn serve_stdio(&mut self) {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        for line in stdin.lock().lines() {
            let Ok(raw) = line else {
                break;
            };
            if raw.trim().is_empty() {
                continue;
            }
            if let Some(resp) = self.handle_line(&raw) {
                let _ = writeln!(out, "{}", resp);
                let _ = out.flush();
            }
        }
        eprintln!(
            "[mcpdiet] session stats: searches={} schemas={} calls={} truncations={} bytes_truncated={}",
            self.stats.searches,
            self.stats.schema_fetches,
            self.stats.calls_forwarded,
            self.stats.truncations,
            self.stats.bytes_truncated
        );
    }

    /// Handle a single JSON-RPC 2.0 line and return an optional response line.
    pub fn handle_line(&mut self, raw: &str) -> Option<String> {
        let req = match parse_json(raw) {
            Ok(v) => v,
            Err(e) => {
                return Some(format!(
                    "{{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{{\"code\":-32700,\"message\":\"Parse error: {}\"}}}}",
                    json_escape(&e)
                ));
            }
        };
        let id = req.get("id");
        let id_json = id.map(JsonValue::to_json);
        let method = req.get("method").and_then(JsonValue::as_str).unwrap_or("");

        // Notifications have no id and receive no response.
        let id_str = id_json?;

        match method {
            "initialize" => Some(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{\"tools\":{{}}}},\"serverInfo\":{{\"name\":\"mcpdiet\",\"version\":\"{}\"}}}}}}",
                id_str,
                env!("CARGO_PKG_VERSION")
            )),
            "ping" => Some(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{}}}}",
                id_str
            )),
            "tools/list" => Some(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                id_str, META_TOOLS_JSON
            )),
            "tools/call" => Some(self.handle_tool_call(&id_str, req.get("params"))),
            _ => Some(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":-32601,\"message\":\"Method not found: {}\"}}}}",
                id_str,
                json_escape(method)
            )),
        }
    }

    fn handle_tool_call(&mut self, id_str: &str, params: Option<&JsonValue>) -> String {
        let name = params
            .and_then(|p| p.get("name"))
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let args = params.and_then(|p| p.get("arguments"));

        match name {
            "mcpdiet_search" => {
                self.stats.searches += 1;
                let query = args
                    .and_then(|a| a.get("query"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                let limit = args
                    .and_then(|a| a.get("limit"))
                    .and_then(JsonValue::as_usize)
                    .unwrap_or(8);
                let hits: Vec<String> = self
                    .index
                    .search(query, limit)
                    .into_iter()
                    .map(|t| t.compact_line())
                    .collect();
                let text = if hits.is_empty() {
                    format!(
                        "No tools matched '{}'. Total indexed: {}.",
                        query,
                        self.index.tools.len()
                    )
                } else {
                    hits.join("\n")
                };
                ok_text_response(id_str, &text)
            }
            "mcpdiet_schema" => {
                self.stats.schema_fetches += 1;
                let raw_server = args
                    .and_then(|a| a.get("server"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                let raw_tool = args
                    .and_then(|a| a.get("tool"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                let (server, tool) = split_qualified(raw_server, raw_tool);
                match self.index.get_tool(server, tool) {
                    Some(t) => ok_text_response(
                        id_str,
                        &format!(
                            "{}::{}\n{}\ninputSchema: {}",
                            t.server, t.name, t.description, t.input_schema_json
                        ),
                    ),
                    None => err_text_response(
                        id_str,
                        &format!(
                            "Unknown tool '{}::{}'. Call mcpdiet_search first.",
                            server, tool
                        ),
                    ),
                }
            }
            "mcpdiet_call" => {
                self.stats.calls_forwarded += 1;
                let raw_server = args
                    .and_then(|a| a.get("server"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                let raw_tool = args
                    .and_then(|a| a.get("tool"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                let (server, tool) = split_qualified(raw_server, raw_tool);
                if self.index.get_tool(server, tool).is_none() {
                    return err_text_response(
                        id_str,
                        &format!(
                            "Tool '{}::{}' is not indexed or blocked by allow_tools/deny_tools policy.",
                            server, tool
                        ),
                    );
                }
                let tool_args = args
                    .and_then(|a| a.get("arguments"))
                    .map(JsonValue::to_json)
                    .unwrap_or_else(|| "{}".to_string());
                match self.clients.get_mut(server) {
                    Some(client) => match client.call_tool(tool, &tool_args) {
                        Ok(res) => {
                            let serialized = res.to_json();
                            if serialized.len() > MAX_RESPONSE_BYTES {
                                self.stats.truncations += 1;
                                self.stats.bytes_truncated += serialized.len() - MAX_RESPONSE_BYTES;
                                let preview: String =
                                    serialized.chars().take(MAX_RESPONSE_BYTES).collect();
                                ok_text_response(
                                    id_str,
                                    &format!(
                                        "{}\n[mcpdiet truncated response from {} bytes to protect context window]",
                                        preview,
                                        serialized.len()
                                    ),
                                )
                            } else {
                                format!(
                                    "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{}}}",
                                    id_str, serialized
                                )
                            }
                        }
                        Err(e) => err_text_response(id_str, &e),
                    },
                    None => err_text_response(
                        id_str,
                        &format!("Upstream server '{}' is not connected.", server),
                    ),
                }
            }
            _ => err_text_response(
                id_str,
                &format!(
                    "Unknown meta-tool '{}'. Use mcpdiet_search, mcpdiet_schema, or mcpdiet_call.",
                    name
                ),
            ),
        }
    }
}

const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// Accept either `(server="prism", tool="prism_scan")` or `(server="", tool="prism::prism_scan")`.
fn split_qualified<'a>(server: &'a str, tool: &'a str) -> (&'a str, &'a str) {
    if server.is_empty() {
        if let Some((s, t)) = tool.split_once("::") {
            return (s, t);
        }
    }
    (server, tool)
}

fn ok_text_response(id_str: &str, text: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}}],\"isError\":false}}}}",
        id_str,
        json_escape(text)
    )
}

fn err_text_response(id_str: &str, text: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}}],\"isError\":true}}}}",
        id_str,
        json_escape(text)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposes_only_three_meta_tools_and_handles_search_and_parse_error() {
        let mut p = DietProxy {
            index: ToolIndex::default(),
            stats: SessionStats::default(),
            clients: BTreeMap::new(),
        };
        let list_raw = p
            .handle_line(r#"{"jsonrpc":"2.0","id":"1","method":"tools/list"}"#)
            .unwrap();
        let list = parse_json(&list_raw).unwrap();
        let tools = list
            .get("result")
            .and_then(|r| r.get("tools"))
            .and_then(JsonValue::as_arr)
            .unwrap();
        assert_eq!(tools.len(), 3);

        // Notification yields no response.
        assert!(p
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());

        // Malformed JSON returns -32700.
        let bad = p.handle_line("{not-json").unwrap();
        assert!(bad.contains("-32700"));

        // Qualified name splitting helper handles both styles.
        assert_eq!(
            split_qualified("", "prism::prism_scan"),
            ("prism", "prism_scan")
        );
        assert_eq!(
            split_qualified("prism", "prism_scan"),
            ("prism", "prism_scan")
        );
    }
}
