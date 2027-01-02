//! Stdio JSON-RPC 2.0 MCP proxy exposing only 3 ultra-compact meta-tools:
//! `mcpdiet_search`, `mcpdiet_schema`, and `mcpdiet_call`.

use crate::audit::{append_audit_event, AuditEvent};
use crate::config::DietConfig;
use crate::index::ToolIndex;
use crate::json::{json_escape, parse_json, JsonValue};
use crate::matcher::glob_match;
use crate::upstream::UpstreamClient;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

/// The entire upfront schema sent to the AI agent (~260 tokens total instead of 30,000+!).
pub const META_TOOLS_JSON: &str = r#"{"tools":[{"name":"mcpdiet_search","description":"Search all connected MCP servers' tools by keyword. Returns compact server::tool lines.","inputSchema":{"type":"object","properties":{"query":{"type":"string"},"limit":{"type":"integer"}},"required":["query"]}},{"name":"mcpdiet_schema","description":"Fetch full inputSchema for one tool. Pass known_hash to skip resending an unchanged schema.","inputSchema":{"type":"object","properties":{"server":{"type":"string"},"tool":{"type":"string"},"known_hash":{"type":"string"}},"required":["server","tool"]}},{"name":"mcpdiet_call","description":"Invoke a tool on a connected MCP server.","inputSchema":{"type":"object","properties":{"server":{"type":"string"},"tool":{"type":"string"},"arguments":{"type":"object"}},"required":["server","tool"]}}]}"#;

/// Runtime proxy session counters emitted to stderr on shutdown.
#[derive(Debug, Default, Clone, Copy)]
pub struct SessionStats {
    pub searches: usize,
    pub schema_fetches: usize,
    pub schema_cache_hits: usize,
    pub calls_forwarded: usize,
    pub truncations: usize,
    pub bytes_truncated: usize,
}

/// Live MCPDiet proxy state.
pub struct DietProxy {
    pub index: ToolIndex,
    pub stats: SessionStats,
    /// Exposed top-level tool name -> `(server, upstream_tool)` for hot-path pass-through tools.
    pub passthrough: BTreeMap<String, (String, String)>,
    pub max_response_bytes: usize,
    pub audit_log: Option<PathBuf>,
    clients: BTreeMap<String, UpstreamClient>,
}

impl DietProxy {
    #[cfg(test)]
    pub fn from_index_for_test(index: ToolIndex) -> Self {
        Self {
            index,
            stats: SessionStats::default(),
            passthrough: BTreeMap::new(),
            max_response_bytes: crate::config::DEFAULT_MAX_RESPONSE_BYTES,
            audit_log: None,
            clients: BTreeMap::new(),
        }
    }

    /// Connect to all configured upstream servers, index their tools, and return the ready proxy.
    pub fn start(cfg: &DietConfig) -> Self {
        let mut index = ToolIndex::default();
        let mut passthrough = BTreeMap::new();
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
                            let server_tools: Vec<(String, bool)> = index
                                .tools
                                .iter()
                                .filter(|t| t.server == server.name)
                                .map(|t| (t.name.clone(), t.destructive_hint))
                                .collect();
                            for (tool_name, is_destructive) in server_tools {
                                let matched = (server.passthrough_destructive && is_destructive)
                                    || server
                                        .passthrough_tools
                                        .iter()
                                        .any(|pat| glob_match(pat, &tool_name));
                                if matched {
                                    // Avoid colliding with another server's passthrough tool or meta-tools.
                                    let exposed = if passthrough.contains_key(&tool_name)
                                        || tool_name.starts_with("mcpdiet_")
                                    {
                                        format!("{}::{}", server.name, tool_name)
                                    } else {
                                        tool_name.clone()
                                    };
                                    passthrough.insert(exposed, (server.name.clone(), tool_name));
                                }
                            }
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
            passthrough,
            max_response_bytes: cfg.max_response_bytes,
            audit_log: cfg.audit_log.as_deref().map(PathBuf::from),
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
            "[mcpdiet] session stats: searches={} schemas={} schema_cache_hits={} calls={} truncations={} bytes_truncated={}",
            self.stats.searches,
            self.stats.schema_fetches,
            self.stats.schema_cache_hits,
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
                id_str,
                self.build_tools_list_json()
            )),
            "tools/call" => Some(self.handle_tool_call(&id_str, req.get("params"))),
            _ => Some(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"error\":{{\"code\":-32601,\"message\":\"Method not found: {}\"}}}}",
                id_str,
                json_escape(method)
            )),
        }
    }

    pub fn build_tools_list_json(&self) -> String {
        if self.passthrough.is_empty() {
            return META_TOOLS_JSON.to_string();
        }
        let mut extra = Vec::new();
        for (exposed, (server, tool)) in &self.passthrough {
            if let Some(t) = self.index.get_tool(server, tool) {
                let ann = t
                    .annotations_json
                    .as_deref()
                    .map(|a| format!(",\"annotations\":{}", a))
                    .unwrap_or_default();
                extra.push(format!(
                    "{{\"name\":\"{}\",\"description\":\"{}\",\"inputSchema\":{}{}}}",
                    json_escape(exposed),
                    json_escape(&t.description),
                    t.input_schema_json,
                    ann
                ));
            }
        }
        if extra.is_empty() {
            META_TOOLS_JSON.to_string()
        } else {
            let prefix = META_TOOLS_JSON.trim_end_matches("]}");
            format!("{},{}]}}", prefix, extra.join(","))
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
                let known_hash = args
                    .and_then(|a| a.get("known_hash"))
                    .and_then(JsonValue::as_str);
                let (server, tool) = split_qualified(raw_server, raw_tool);
                match self.index.get_tool(server, tool) {
                    Some(t) => {
                        if let Some(h) = known_hash {
                            if h == t.schema_hash {
                                self.stats.schema_cache_hits += 1;
                                return ok_text_response(
                                    id_str,
                                    &format!(
                                        "{}::{} schema unchanged (schema_hash: {})",
                                        t.server, t.name, t.schema_hash
                                    ),
                                );
                            }
                        }
                        let ann = t
                            .annotations_json
                            .as_deref()
                            .map(|a| format!("\nannotations: {}", a))
                            .unwrap_or_default();
                        ok_text_response(
                            id_str,
                            &format!(
                                "{}::{}\nschema_hash: {}\n{}\ninputSchema: {}{}",
                                t.server,
                                t.name,
                                t.schema_hash,
                                t.description,
                                t.input_schema_json,
                                ann
                            ),
                        )
                    }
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
                let raw_server = args
                    .and_then(|a| a.get("server"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                let raw_tool = args
                    .and_then(|a| a.get("tool"))
                    .and_then(JsonValue::as_str)
                    .unwrap_or("");
                let (server, tool) = split_qualified(raw_server, raw_tool);
                let tool_args = args
                    .and_then(|a| a.get("arguments"))
                    .map(JsonValue::to_json)
                    .unwrap_or_else(|| "{}".to_string());
                self.forward_call(id_str, server, tool, &tool_args)
            }
            other => {
                if let Some((server, tool)) = self.passthrough.get(other).cloned() {
                    let tool_args = args
                        .map(JsonValue::to_json)
                        .unwrap_or_else(|| "{}".to_string());
                    self.forward_call(id_str, &server, &tool, &tool_args)
                } else {
                    err_text_response(
                        id_str,
                        &format!(
                            "Unknown meta-tool '{}'. Use mcpdiet_search, mcpdiet_schema, or mcpdiet_call.",
                            other
                        ),
                    )
                }
            }
        }
    }

    fn forward_call(&mut self, id_str: &str, server: &str, tool: &str, tool_args: &str) -> String {
        self.stats.calls_forwarded += 1;
        let t0 = Instant::now();
        if self.index.get_tool(server, tool).is_none() {
            let msg = format!(
                "Tool '{}::{}' is not indexed or blocked by allow_tools/deny_tools policy.",
                server, tool
            );
            if let Some(log_path) = &self.audit_log {
                append_audit_event(
                    log_path,
                    &AuditEvent {
                        event: "call",
                        server,
                        tool,
                        duration_ms: t0.elapsed().as_millis(),
                        bytes_out: 0,
                        truncated: false,
                        error: Some(&msg),
                    },
                );
            }
            return err_text_response(id_str, &msg);
        }
        match self.clients.get_mut(server) {
            Some(client) => match client.call_tool(tool, tool_args) {
                Ok(res) => {
                    let serialized = res.to_json();
                    let truncated = serialized.len() > self.max_response_bytes;
                    if let Some(log_path) = &self.audit_log {
                        append_audit_event(
                            log_path,
                            &AuditEvent {
                                event: "call",
                                server,
                                tool,
                                duration_ms: t0.elapsed().as_millis(),
                                bytes_out: serialized.len(),
                                truncated,
                                error: None,
                            },
                        );
                    }
                    if truncated {
                        self.stats.truncations += 1;
                        self.stats.bytes_truncated += serialized.len() - self.max_response_bytes;
                        let preview: String =
                            serialized.chars().take(self.max_response_bytes).collect();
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
                Err(e) => {
                    if let Some(log_path) = &self.audit_log {
                        append_audit_event(
                            log_path,
                            &AuditEvent {
                                event: "call",
                                server,
                                tool,
                                duration_ms: t0.elapsed().as_millis(),
                                bytes_out: 0,
                                truncated: false,
                                error: Some(&e),
                            },
                        );
                    }
                    err_text_response(id_str, &e)
                }
            },
            None => {
                let msg = format!("Upstream server '{}' is not connected.", server);
                if let Some(log_path) = &self.audit_log {
                    append_audit_event(
                        log_path,
                        &AuditEvent {
                            event: "call",
                            server,
                            tool,
                            duration_ms: t0.elapsed().as_millis(),
                            bytes_out: 0,
                            truncated: false,
                            error: Some(&msg),
                        },
                    );
                }
                err_text_response(id_str, &msg)
            }
        }
    }
}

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
    use crate::config::DEFAULT_MAX_RESPONSE_BYTES;

    #[test]
    fn exposes_only_three_meta_tools_and_handles_search_and_parse_error() {
        let mut p = DietProxy {
            index: ToolIndex::default(),
            stats: SessionStats::default(),
            passthrough: BTreeMap::new(),
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            audit_log: None,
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

    #[test]
    fn surfaces_destructive_annotations_and_passthrough_tools() {
        let mut index = ToolIndex::default();
        let list = parse_json(
            r#"{"tools":[{"name":"delete_repo","description":"Delete a repository","inputSchema":{"type":"object"},"annotations":{"destructiveHint":true,"readOnlyHint":false}}]}"#,
        )
        .unwrap();
        index.ingest_tools_list("gh", &list);

        let mut passthrough = BTreeMap::new();
        passthrough.insert(
            "delete_repo".to_string(),
            ("gh".to_string(), "delete_repo".to_string()),
        );
        let mut p = DietProxy {
            index,
            stats: SessionStats::default(),
            passthrough,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            audit_log: None,
            clients: BTreeMap::new(),
        };

        // Top-level tools/list exposes the 3 meta-tools plus the passthrough tool with its annotations.
        let list_raw = p
            .handle_line(r#"{"jsonrpc":"2.0","id":"1","method":"tools/list"}"#)
            .unwrap();
        let list_json = parse_json(&list_raw).unwrap();
        let tools = list_json
            .get("result")
            .and_then(|r| r.get("tools"))
            .and_then(JsonValue::as_arr)
            .unwrap();
        assert_eq!(tools.len(), 4);
        assert!(list_raw.contains(r#""name":"delete_repo""#));
        assert!(list_raw.contains(r#""destructiveHint":true"#));

        // Search surfaces [destructive] tag.
        let search_raw = p
            .handle_line(r#"{"jsonrpc":"2.0","id":"2","method":"tools/call","params":{"name":"mcpdiet_search","arguments":{"query":"delete"}}}"#)
            .unwrap();
        assert!(search_raw.contains("[destructive]"));

        // Schema surfaces full annotations and schema_hash.
        let schema_raw = p
            .handle_line(r#"{"jsonrpc":"2.0","id":"3","method":"tools/call","params":{"name":"mcpdiet_schema","arguments":{"server":"gh","tool":"delete_repo"}}}"#)
            .unwrap();
        assert!(schema_raw.contains("annotations:"));
        assert!(schema_raw.contains("destructiveHint"));
        assert!(schema_raw.contains("schema_hash:"));

        // Calling mcpdiet_schema again with known_hash returns a compact cache hit.
        let hash = p
            .index
            .get_tool("gh", "delete_repo")
            .unwrap()
            .schema_hash
            .clone();
        let hit_req = format!(
            r#"{{"jsonrpc":"2.0","id":"4","method":"tools/call","params":{{"name":"mcpdiet_schema","arguments":{{"server":"gh","tool":"delete_repo","known_hash":"{}"}}}}}}"#,
            hash
        );
        let hit_raw = p.handle_line(&hit_req).unwrap();
        assert!(hit_raw.contains("schema unchanged"));
        assert_eq!(p.stats.schema_cache_hits, 1);
    }
}
