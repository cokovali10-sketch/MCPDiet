//! Zero-dependency local web dashboard (`mcpdiet ui`) bound strictly to `127.0.0.1`.

use crate::json::json_escape;
use crate::proxy::DietProxy;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

/// Launch the interactive local web dashboard on `127.0.0.1:<port>` (0 = random free port).
pub fn serve_dashboard(proxy: &DietProxy, port: u16) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("failed to bind 127.0.0.1:{}: {}", port, e))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("failed to read local addr: {}", e))?;
    println!(
        "MCPDiet v{} Dashboard running at http://{}/",
        env!("CARGO_PKG_VERSION"),
        addr
    );
    println!("Press Ctrl+C to stop.");

    for stream in listener.incoming().flatten() {
        let _ = handle_connection(proxy, stream);
    }
    Ok(())
}

fn handle_connection(proxy: &DietProxy, mut stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line)? == 0 {
        return Ok(());
    }
    // Drain headers
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }

    let path_full = req_line.split_whitespace().nth(1).unwrap_or("/");
    let (path, query) = match path_full.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_full, ""),
    };

    let (status, ctype, body) = match path {
        "/" | "/index.html" => (
            "200 OK",
            "text/html; charset=utf-8",
            DASHBOARD_HTML.to_string(),
        ),
        "/api/summary" => (
            "200 OK",
            "application/json; charset=utf-8",
            build_summary_json(proxy),
        ),
        "/api/search" => {
            let q = query_param(query, "q").unwrap_or_default();
            (
                "200 OK",
                "application/json; charset=utf-8",
                build_search_json(proxy, &q),
            )
        }
        "/api/schema" => {
            let srv = query_param(query, "server").unwrap_or_default();
            let tool = query_param(query, "tool").unwrap_or_default();
            match proxy.index.get_tool(&srv, &tool) {
                Some(t) => {
                    let ann = t.annotations_json.as_deref().unwrap_or("null");
                    let json = format!(
                        "{{\"server\":\"{}\",\"name\":\"{}\",\"description\":\"{}\",\"schema_hash\":\"{}\",\"destructive\":{},\"inputSchema\":{},\"annotations\":{}}}",
                        json_escape(&t.server),
                        json_escape(&t.name),
                        json_escape(&t.description),
                        json_escape(&t.schema_hash),
                        t.destructive_hint,
                        t.input_schema_json,
                        ann
                    );
                    ("200 OK", "application/json; charset=utf-8", json)
                }
                None => (
                    "404 Not Found",
                    "application/json; charset=utf-8",
                    r#"{"error":"tool not found"}"#.to_string(),
                ),
            }
        }
        _ => (
            "404 Not Found",
            "text/plain; charset=utf-8",
            "Not found".to_string(),
        ),
    };

    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{}",
        status,
        ctype,
        body.len(),
        body
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

pub fn build_summary_json(proxy: &DietProxy) -> String {
    let diet_json = proxy.build_tools_list_json();
    let stats = proxy.index.compute_savings(&diet_json);
    let breakdown = proxy.index.per_server_breakdown();
    let servers: Vec<String> = breakdown
        .iter()
        .map(|b| {
            format!(
                "{{\"server\":\"{}\",\"tools\":{},\"schema_bytes\":{},\"est_tokens\":{}}}",
                json_escape(&b.server),
                b.tool_count,
                b.schema_bytes,
                b.est_tokens
            )
        })
        .collect();
    let passthrough_set: std::collections::BTreeSet<(String, String)> =
        proxy.passthrough.values().cloned().collect();
    let rec: Vec<String> = proxy
        .index
        .tools
        .iter()
        .filter(|t| {
            t.destructive_hint && !passthrough_set.contains(&(t.server.clone(), t.name.clone()))
        })
        .map(|t| format!("\"{}\"", json_escape(&t.qualified_name())))
        .collect();
    format!(
        "{{\"version\":\"{}\",\"tool_count\":{},\"exposed_count\":{},\"raw_schema_bytes\":{},\"diet_schema_bytes\":{},\"raw_est_tokens\":{},\"diet_est_tokens\":{},\"saved_tokens\":{},\"savings_pct\":{:.1},\"max_response_bytes\":{},\"servers\":[{}],\"recommended_passthrough\":[{}]}}",
        env!("CARGO_PKG_VERSION"),
        stats.tool_count,
        3 + proxy.passthrough.len(),
        stats.raw_schema_bytes,
        stats.diet_schema_bytes,
        stats.raw_est_tokens,
        stats.diet_est_tokens,
        stats.saved_tokens,
        stats.savings_pct,
        proxy.max_response_bytes,
        servers.join(","),
        rec.join(",")
    )
}

pub fn build_search_json(proxy: &DietProxy, query: &str) -> String {
    let passthrough_set: std::collections::BTreeSet<(String, String)> =
        proxy.passthrough.values().cloned().collect();
    let hits = proxy.index.search(query, 50);
    let items: Vec<String> = hits
        .iter()
        .map(|t| {
            let is_pt = passthrough_set.contains(&(t.server.clone(), t.name.clone()));
            format!(
                "{{\"server\":\"{}\",\"name\":\"{}\",\"description\":\"{}\",\"schema_hash\":\"{}\",\"destructive\":{},\"passthrough\":{}}}",
                json_escape(&t.server),
                json_escape(&t.name),
                json_escape(&t.description),
                json_escape(&t.schema_hash),
                t.destructive_hint,
                is_pt
            )
        })
        .collect();
    format!("{{\"tools\":[{}]}}", items.join(","))
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

const DASHBOARD_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>MCPDiet v1.0 Dashboard</title>
<style>
  :root { --bg:#0b0f17; --card:#121826; --border:#1f2937; --text:#e5e7eb; --muted:#9ca3af; --accent:#10b981; --warn:#f59e0b; --cyan:#22d3ee; }
  * { box-sizing:border-box; }
  body { margin:0; font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif; background:var(--bg); color:var(--text); }
  header { padding:18px 24px; border-bottom:1px solid var(--border); display:flex; justify-content:space-between; align-items:center; }
  h1 { margin:0; font-size:18px; letter-spacing:.3px; }
  .badge { background:#064e3b; color:#6ee7b7; padding:3px 9px; border-radius:999px; font-size:12px; font-weight:600; }
  main { max-width:1120px; margin:0 auto; padding:24px; display:grid; gap:18px; }
  .kpis { display:grid; grid-template-columns:repeat(auto-fit,minmax(200px,1fr)); gap:12px; }
  .card { background:var(--card); border:1px solid var(--border); border-radius:12px; padding:16px; }
  .kpi-label { color:var(--muted); font-size:12px; text-transform:uppercase; letter-spacing:.6px; }
  .kpi-val { font-size:26px; font-weight:700; margin-top:6px; color:var(--accent); }
  .bar-row { display:grid; grid-template-columns:160px 1fr 120px; gap:12px; align-items:center; margin:8px 0; font-size:13px; }
  .bar-track { height:10px; background:#1f2937; border-radius:999px; overflow:hidden; }
  .bar-fill { height:100%; background:linear-gradient(90deg,var(--cyan),var(--accent)); border-radius:999px; }
  input { width:100%; padding:10px 12px; border-radius:8px; border:1px solid var(--border); background:#0f172a; color:var(--text); font-size:14px; }
  .grid2 { display:grid; grid-template-columns:1.2fr 1fr; gap:16px; }
  .tool-item { padding:10px; border-bottom:1px solid var(--border); cursor:pointer; }
  .tool-item:hover { background:#182133; }
  .mono { font-family:ui-monospace,SFMono-Regular,Consolas,monospace; font-size:12px; }
  .tag { font-size:11px; padding:2px 6px; border-radius:6px; margin-left:6px; }
  .tag-d { background:#451a03; color:#fbbf24; }
  .tag-p { background:#083344; color:#67e8f9; }
  pre { margin:0; background:#090d14; padding:12px; border-radius:8px; overflow:auto; max-height:420px; font-size:12px; color:#d1d5db; }
  @media(max-width:820px){ .grid2 { grid-template-columns:1fr; } }
</style>
</head>
<body>
<header>
  <h1>MCPDiet Control Panel</h1>
  <span class="badge" id="ver">v1.0.0</span>
</header>
<main>
  <section class="kpis">
    <div class="card"><div class="kpi-label">Turn-1 Savings</div><div class="kpi-val" id="savings">—</div></div>
    <div class="card"><div class="kpi-label">Upstream Tools</div><div class="kpi-val" id="tools" style="color:var(--cyan)">—</div></div>
    <div class="card"><div class="kpi-label">Exposed Top-Level</div><div class="kpi-val" id="exposed" style="color:#e5e7eb">—</div></div>
    <div class="card"><div class="kpi-label">Tokens Saved / Chat</div><div class="kpi-val" id="saved">—</div></div>
  </section>
  <section class="card">
    <div class="kpi-label" style="margin-bottom:10px">Per-Server Schema Weight</div>
    <div id="bars"></div>
  </section>
  <section class="grid2">
    <div class="card">
      <div class="kpi-label" style="margin-bottom:10px">Live Fuzzy Tool Explorer</div>
      <input id="q" placeholder="Search tools (supports synonyms like rm, ls, db, and glob like delete_*)..." />
      <div id="results" style="margin-top:10px; max-height:420px; overflow:auto"></div>
    </div>
    <div class="card">
      <div class="kpi-label" style="margin-bottom:10px">Schema &amp; Annotations Inspector</div>
      <pre id="inspector">Click a tool on the left to inspect its inputSchema, schema_hash, and annotations.</pre>
    </div>
  </section>
</main>
<script>
const esc = s => String(s ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
async function loadSummary(){
  const d = await fetch('/api/summary').then(r=>r.json());
  document.getElementById('ver').textContent = 'v' + d.version;
  document.getElementById('savings').textContent = d.savings_pct.toFixed(1) + '%';
  document.getElementById('tools').textContent = d.tool_count;
  document.getElementById('exposed').textContent = d.exposed_count;
  document.getElementById('saved').textContent = '~' + d.saved_tokens;
  const maxB = Math.max(1, ...d.servers.map(s => s.schema_bytes));
  document.getElementById('bars').innerHTML = d.servers.map(s =>
    `<div class="bar-row"><div class="mono">${esc(s.server)}</div><div class="bar-track"><div class="bar-fill" style="width:${(s.schema_bytes/maxB*100).toFixed(1)}%"></div></div><div class="mono">${s.tools} tools · ~${s.est_tokens}t</div></div>`
  ).join('');
}
async function search(){
  const q = document.getElementById('q').value;
  const d = await fetch('/api/search?q=' + encodeURIComponent(q)).then(r=>r.json());
  document.getElementById('results').innerHTML = d.tools.map(t =>
    `<div class="tool-item" onclick="inspectTool('${esc(t.server)}','${esc(t.name)}')">
      <div class="mono">${esc(t.server)}::${esc(t.name)}${t.destructive?'<span class="tag tag-d">destructive</span>':''}${t.passthrough?'<span class="tag tag-p">passthrough</span>':''}</div>
      <div style="color:#9ca3af;font-size:12px;margin-top:3px">${esc(t.description.slice(0,110))}</div>
    </div>`
  ).join('') || '<div style="color:#9ca3af;padding:12px">No matching tools.</div>';
}
async function inspectTool(server, tool){
  const d = await fetch(`/api/schema?server=${encodeURIComponent(server)}&tool=${encodeURIComponent(tool)}`).then(r=>r.json());
  document.getElementById('inspector').textContent = JSON.stringify(d, null, 2);
}
let timer;
document.getElementById('q').addEventListener('input', () => { clearTimeout(timer); timer = setTimeout(search, 120); });
loadSummary().then(search);
</script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::ToolIndex;
    use crate::json::parse_json;

    #[test]
    fn percent_decode_and_query_param_work() {
        assert_eq!(percent_decode("hello%20world+ok"), "hello world ok");
        assert_eq!(
            query_param("server=gh&tool=delete_repo", "tool").as_deref(),
            Some("delete_repo")
        );
    }

    #[test]
    fn builds_summary_and_search_json() {
        let mut idx = ToolIndex::default();
        let list = parse_json(
            r#"{"tools":[{"name":"delete_item","description":"Remove an item","inputSchema":{"type":"object"},"annotations":{"destructiveHint":true}}]}"#,
        )
        .unwrap();
        idx.ingest_tools_list("demo", &list);
        let proxy = DietProxy::from_index_for_test(idx);
        let summary = build_summary_json(&proxy);
        assert!(summary.contains(r#""tool_count":1"#));
        assert!(summary.contains("demo::delete_item"));

        let search = build_search_json(&proxy, "rm");
        assert!(search.contains("delete_item"));
    }
}
