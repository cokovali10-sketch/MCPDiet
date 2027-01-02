//! Compact tool registry, keyword search, and Turn-1 token savings estimator.

use crate::json::JsonValue;

/// Cached metadata for a single downstream MCP tool.
#[derive(Debug, Clone)]
pub struct IndexedTool {
    pub server: String,
    pub name: String,
    pub description: String,
    pub raw_tool_json: String,
    pub input_schema_json: String,
    pub annotations_json: Option<String>,
    pub destructive_hint: bool,
    pub schema_hash: String,
}

/// Deterministic 64-bit FNV-1a hex digest used for `mcpdiet_schema` cache validation.
pub fn fnv1a_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in input.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{:016x}", hash)
}

impl IndexedTool {
    pub fn qualified_name(&self) -> String {
        format!("{}::{}", self.server, self.name)
    }

    /// Compact 1-line summary returned by `mcpdiet_search`.
    pub fn compact_line(&self) -> String {
        let desc = self.description.lines().next().unwrap_or("").trim();
        let short = if desc.chars().count() > 90 {
            let s: String = desc.chars().take(87).collect();
            format!("{}...", s)
        } else {
            desc.to_string()
        };
        let warn = if self.destructive_hint {
            " [destructive]"
        } else {
            ""
        };
        if short.is_empty() {
            format!("{}{}", self.qualified_name(), warn)
        } else {
            format!("{}{} — {}", self.qualified_name(), warn, short)
        }
    }
}

/// Per-server Turn-1 schema breakdown showing which MCP server consumes the most context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerBreakdown {
    pub server: String,
    pub tool_count: usize,
    pub schema_bytes: usize,
    pub est_tokens: usize,
}

/// Token savings report comparing full upfront MCP schemas vs MCPDiet's 3 meta-tools.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenStats {
    pub tool_count: usize,
    pub raw_schema_bytes: usize,
    pub diet_schema_bytes: usize,
    pub raw_est_tokens: usize,
    pub diet_est_tokens: usize,
    pub saved_tokens: usize,
    pub savings_pct: f64,
}

/// In-memory searchable index of all downstream tools.
#[derive(Debug, Clone, Default)]
pub struct ToolIndex {
    pub tools: Vec<IndexedTool>,
}

impl ToolIndex {
    /// Add tools parsed from a downstream `tools/list` response `result.tools` array.
    pub fn ingest_tools_list(&mut self, server: &str, result: &JsonValue) {
        let Some(arr) = result.get("tools").and_then(JsonValue::as_arr) else {
            return;
        };
        self.tools.retain(|t| t.server != server);
        for item in arr {
            let Some(name) = item.get("name").and_then(JsonValue::as_str) else {
                continue;
            };
            let description = item
                .get("description")
                .and_then(JsonValue::as_str)
                .unwrap_or("")
                .to_string();
            let input_schema_json = item
                .get("inputSchema")
                .map(JsonValue::to_json)
                .unwrap_or_else(|| "{\"type\":\"object\"}".to_string());
            let annotations = item.get("annotations");
            let annotations_json = annotations.map(JsonValue::to_json);
            let destructive_hint = annotations
                .and_then(|a| a.get("destructiveHint"))
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
            let schema_hash = fnv1a_hex(&format!(
                "{}\n{}",
                input_schema_json,
                annotations_json.as_deref().unwrap_or("")
            ));
            self.tools.push(IndexedTool {
                server: server.to_string(),
                name: name.to_string(),
                description,
                raw_tool_json: item.to_json(),
                input_schema_json,
                annotations_json,
                destructive_hint,
                schema_hash,
            });
        }
    }

    /// Keyword search returning top `limit` matching tools ranked by relevance.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&IndexedTool> {
        let tokens: Vec<String> = query
            .to_ascii_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();

        let mut scored: Vec<(i32, &IndexedTool)> = self
            .tools
            .iter()
            .filter_map(|t| {
                if tokens.is_empty() {
                    return Some((1, t));
                }
                let name_l = t.name.to_ascii_lowercase();
                let srv_l = t.server.to_ascii_lowercase();
                let qual_l = t.qualified_name().to_ascii_lowercase();
                let desc_l = t.description.to_ascii_lowercase();
                let mut score = 0i32;
                if qual_l == query.trim().to_ascii_lowercase() {
                    score += 50;
                }
                for tok in &tokens {
                    if name_l == *tok {
                        score += 20;
                    } else if name_l.starts_with(tok) {
                        score += 15;
                    } else if name_l.contains(tok) {
                        score += 10;
                    }
                    if srv_l.contains(tok) {
                        score += 6;
                    }
                    if desc_l.contains(tok) {
                        score += 3;
                    }
                }
                if score > 0 {
                    Some((score, t))
                } else {
                    None
                }
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.server.cmp(&b.1.server))
                .then_with(|| a.1.name.cmp(&b.1.name))
        });
        scored
            .into_iter()
            .take(limit.clamp(1, 50))
            .map(|(_, t)| t)
            .collect()
    }

    /// Find an exact tool by `server` + `name` (or qualified `server::name`).
    pub fn get_tool(&self, server: &str, name: &str) -> Option<&IndexedTool> {
        self.tools
            .iter()
            .find(|t| t.server == server && t.name == name)
    }

    /// Compute per-server schema byte/token breakdown sorted largest-first.
    pub fn per_server_breakdown(&self) -> Vec<ServerBreakdown> {
        let mut map: std::collections::BTreeMap<&str, (usize, usize)> =
            std::collections::BTreeMap::new();
        for t in &self.tools {
            let entry = map.entry(t.server.as_str()).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += t.raw_tool_json.len() + 1;
        }
        let mut out: Vec<ServerBreakdown> = map
            .into_iter()
            .map(|(server, (tool_count, schema_bytes))| ServerBreakdown {
                server: server.to_string(),
                tool_count,
                schema_bytes,
                est_tokens: schema_bytes.div_ceil(4),
            })
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.schema_bytes));
        out
    }

    /// Compute exact byte & estimated token savings (`bytes / 4`) against `diet_tools_json`.
    pub fn compute_savings(&self, diet_tools_json: &str) -> TokenStats {
        let raw_schema_bytes: usize = self.tools.iter().map(|t| t.raw_tool_json.len() + 1).sum();
        let diet_schema_bytes = diet_tools_json.len();
        let raw_est_tokens = raw_schema_bytes.div_ceil(4);
        let diet_est_tokens = diet_schema_bytes.div_ceil(4);
        let saved_tokens = raw_est_tokens.saturating_sub(diet_est_tokens);
        let savings_pct = if raw_est_tokens > 0 {
            (saved_tokens as f64 / raw_est_tokens as f64) * 100.0
        } else {
            0.0
        };
        TokenStats {
            tool_count: self.tools.len(),
            raw_schema_bytes,
            diet_schema_bytes,
            raw_est_tokens,
            diet_est_tokens,
            saved_tokens,
            savings_pct,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse_json;

    #[test]
    fn indexes_searches_and_measures_token_savings() {
        let mut idx = ToolIndex::default();
        let mut tools_arr = Vec::new();
        for i in 0..40 {
            tools_arr.push(format!(
                "{{\"name\":\"tool_{i}\",\"description\":\"Performs operation {i} on remote resources with detailed configuration options and filtering support.\",\"inputSchema\":{{\"type\":\"object\",\"properties\":{{\"target\":{{\"type\":\"string\",\"description\":\"Target resource identifier\"}},\"limit\":{{\"type\":\"integer\",\"description\":\"Maximum items to return\"}}}}}}}}",
            ));
        }
        let payload = format!("{{\"tools\":[{}]}}", tools_arr.join(","));
        let val = parse_json(&payload).unwrap();
        idx.ingest_tools_list("demo", &val);

        assert_eq!(idx.tools.len(), 40);
        let hits = idx.search("tool_12", 5);
        assert_eq!(hits[0].name, "tool_12");

        let stats = idx.compute_savings(crate::proxy::META_TOOLS_JSON);
        assert!(
            stats.savings_pct > 80.0,
            "savings={:.1}%",
            stats.savings_pct
        );

        let bd = idx.per_server_breakdown();
        assert_eq!(bd.len(), 1);
        assert_eq!(bd[0].server, "demo");
        assert_eq!(bd[0].tool_count, 40);

        let exact = idx.search("demo::tool_7", 5);
        assert_eq!(exact[0].name, "tool_7");
    }
}
