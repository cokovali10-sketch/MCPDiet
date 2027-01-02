//! MCPDiet CLI — Put every MCP server on a Turn-1 token diet.

mod audit;
mod config;
mod http;
mod index;
mod json;
mod matcher;
mod proxy;
mod tui;
mod upstream;

use config::DietConfig;
use proxy::DietProxy;
use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_help();
        return ExitCode::SUCCESS;
    }

    match args[0].as_str() {
        "version" | "--version" | "-V" => {
            println!("mcpdiet {}", VERSION);
            ExitCode::SUCCESS
        }
        "help" | "--help" | "-h" => {
            print_help();
            ExitCode::SUCCESS
        }
        "init" => cmd_init(&args[1..]),
        "import" => cmd_import(&args[1..]),
        "bench" => cmd_bench(&args[1..]),
        "doctor" => cmd_doctor(&args[1..]),
        "ui" => cmd_ui(&args[1..]),
        "export-client" => cmd_export_client(&args[1..]),
        "completions" => cmd_completions(&args[1..]),
        "proxy" => cmd_proxy(&args[1..]),
        other => {
            eprintln!("Unknown command '{}'. Run `mcpdiet help` for usage.", other);
            ExitCode::from(2)
        }
    }
}

fn print_help() {
    println!(
        "MCPDiet {} — Put every MCP server on a Turn-1 token diet.\n\n\
USAGE:\n\
    mcpdiet init [mcpdiet.json]                  Create starter mcpdiet.json configuration\n\
    mcpdiet import <existing.json> [--out file]  Convert existing MCP config into mcpdiet.json\n\
    mcpdiet bench <config.json> [--json]         Measure exact Turn-1 token savings per server\n\
    mcpdiet doctor <config.json>                 Health-check every stdio/HTTP upstream server\n\
    mcpdiet ui <config.json> [--port 4040]       Launch local web dashboard (127.0.0.1)\n\
    mcpdiet export-client <client> [config.json] Print config snippet (claude|cursor|vscode|cline|antigravity|windsurf|zed)\n\
    mcpdiet completions <shell>                  Print completions (bash|zsh|fish|powershell)\n\
    mcpdiet proxy <config.json>                  Run stdio JSON-RPC 2.0 MCP proxy\n\
    mcpdiet version                Print version\n",
        VERSION
    );
}

fn cmd_init(args: &[String]) -> ExitCode {
    let path = args.first().map(String::as_str).unwrap_or("mcpdiet.json");
    let p = Path::new(path);
    if p.exists() {
        eprintln!("{} already exists (refusing to overwrite).", path);
        return ExitCode::from(1);
    }
    if let Err(e) = fs::write(p, DietConfig::starter_json()) {
        eprintln!("failed to write {}: {}", path, e);
        return ExitCode::from(1);
    }
    println!("Created {}", path);
    println!("Next: edit {} and run `mcpdiet bench {}`", path, path);
    ExitCode::SUCCESS
}

fn cmd_import(args: &[String]) -> ExitCode {
    let Some(src) = args.first().filter(|s| !s.starts_with("--")) else {
        eprintln!("Usage: mcpdiet import <existing_mcp_config.json> [--out mcpdiet.json]");
        return ExitCode::from(2);
    };
    let out_path = args
        .windows(2)
        .find(|w| w[0] == "--out")
        .map(|w| w[1].as_str())
        .unwrap_or("mcpdiet.json");

    let cfg = match DietConfig::load(Path::new(src)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return ExitCode::from(1);
        }
    };
    let mut entries = Vec::new();
    let mut skipped = 0usize;
    for s in &cfg.servers {
        if s.name.eq_ignore_ascii_case("mcpdiet") {
            skipped += 1;
            continue;
        }
        if let Some(url) = &s.url {
            let hdr_part = if s.headers.is_empty() {
                String::new()
            } else {
                let pairs = s
                    .headers
                    .iter()
                    .map(|(k, v)| {
                        format!("\"{}\": \"{}\"", json::json_escape(k), json::json_escape(v))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(",\n      \"headers\": {{ {} }}", pairs)
            };
            entries.push(format!(
                "    \"{}\": {{\n      \"url\": \"{}\"{}\n    }}",
                json::json_escape(&s.name),
                json::json_escape(url),
                hdr_part
            ));
            continue;
        }
        let args_json = s
            .args
            .iter()
            .map(|a| format!("\"{}\"", json::json_escape(a)))
            .collect::<Vec<_>>()
            .join(", ");
        let env_part = if s.env.is_empty() {
            String::new()
        } else {
            let pairs = s
                .env
                .iter()
                .map(|(k, v)| format!("\"{}\": \"{}\"", json::json_escape(k), json::json_escape(v)))
                .collect::<Vec<_>>()
                .join(", ");
            format!(",\n      \"env\": {{ {} }}", pairs)
        };
        entries.push(format!(
            "    \"{}\": {{\n      \"command\": \"{}\",\n      \"args\": [{}]{}\n    }}",
            json::json_escape(&s.name),
            json::json_escape(&s.command),
            args_json,
            env_part
        ));
    }
    let body = format!(
        "{{\n  \"mcpServers\": {{\n{}\n  }}\n}}\n",
        entries.join(",\n")
    );
    if let Err(e) = fs::write(out_path, &body) {
        eprintln!("failed to write {}: {}", out_path, e);
        return ExitCode::from(1);
    }
    println!(
        "Imported {} server(s) into {} (skipped {} self-entry).",
        entries.len(),
        out_path,
        skipped
    );
    println!("Next: run `mcpdiet bench {}`", out_path);
    ExitCode::SUCCESS
}

fn cmd_bench(args: &[String]) -> ExitCode {
    let as_json = args.iter().any(|a| a == "--json");
    let path = args
        .first()
        .filter(|s| !s.starts_with("--"))
        .map(String::as_str)
        .unwrap_or("mcpdiet.json");
    let cfg = match DietConfig::load(Path::new(path)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return ExitCode::from(1);
        }
    };
    let proxy = DietProxy::start(&cfg);
    let diet_json = proxy.build_tools_list_json();
    let stats = proxy.index.compute_savings(&diet_json);
    let top_level_count = 3 + proxy.passthrough.len();
    let breakdown = proxy.index.per_server_breakdown();
    let passthrough_set: std::collections::BTreeSet<(String, String)> =
        proxy.passthrough.values().cloned().collect();
    let destructive_hints: Vec<String> = proxy
        .index
        .tools
        .iter()
        .filter(|t| {
            t.destructive_hint && !passthrough_set.contains(&(t.server.clone(), t.name.clone()))
        })
        .map(|t| t.qualified_name())
        .collect();
    if as_json {
        let srv_json: Vec<String> = breakdown
            .iter()
            .map(|b| {
                format!(
                    "{{\"server\":\"{}\",\"tools\":{},\"schema_bytes\":{},\"est_tokens\":{}}}",
                    json::json_escape(&b.server),
                    b.tool_count,
                    b.schema_bytes,
                    b.est_tokens
                )
            })
            .collect();
        let rec_json: Vec<String> = destructive_hints
            .iter()
            .map(|q| format!("\"{}\"", json::json_escape(q)))
            .collect();
        println!(
            "{{\"config\":\"{}\",\"tools\":{},\"raw_schema_bytes\":{},\"diet_schema_bytes\":{},\"raw_est_tokens\":{},\"diet_est_tokens\":{},\"saved_tokens\":{},\"savings_pct\":{:.1},\"servers\":[{}],\"recommended_passthrough\":[{}]}}",
            json::json_escape(path),
            stats.tool_count,
            stats.raw_schema_bytes,
            stats.diet_schema_bytes,
            stats.raw_est_tokens,
            stats.diet_est_tokens,
            stats.saved_tokens,
            stats.savings_pct,
            srv_json.join(","),
            rec_json.join(",")
        );
    } else {
        println!("MCPDiet Benchmark | config={}", path);
        println!("  Upstream tools indexed : {}", stats.tool_count);
        println!(
            "  Raw schema payload     : {} bytes (~{} tokens)",
            stats.raw_schema_bytes, stats.raw_est_tokens
        );
        println!(
            "  MCPDiet exposed ({:>2})   : {} bytes (~{} tokens)",
            top_level_count, stats.diet_schema_bytes, stats.diet_est_tokens
        );
        println!(
            "  Turn-1 savings         : ~{} tokens ({:.1}%)",
            stats.saved_tokens, stats.savings_pct
        );
        if !breakdown.is_empty() {
            println!("  Per-server breakdown   :");
            for b in &breakdown {
                println!(
                    "    - {:<18} {:>3} tools | {:>6} B (~{} tok)",
                    b.server, b.tool_count, b.schema_bytes, b.est_tokens
                );
            }
        }
        if !destructive_hints.is_empty() {
            println!(
                "  Recommended passthrough (destructiveHint=true, not yet in passthrough_tools):"
            );
            for q in &destructive_hints {
                println!("    - {}", q);
            }
        }
    }
    ExitCode::SUCCESS
}

fn cmd_doctor(args: &[String]) -> ExitCode {
    let path = args
        .first()
        .filter(|s| !s.starts_with("--"))
        .map(String::as_str)
        .unwrap_or("mcpdiet.json");
    let cfg = match DietConfig::load(Path::new(path)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return ExitCode::from(1);
        }
    };
    println!(
        "MCPDiet Doctor | config={} | max_response_bytes={}",
        path, cfg.max_response_bytes
    );
    let mut healthy = 0usize;
    let mut failed = 0usize;
    for s in &cfg.servers {
        let transport = if s.url.is_some() { "http" } else { "stdio" };
        let empty_hdrs: Vec<&str> = s
            .headers
            .iter()
            .filter(|(_, v)| v.trim().is_empty() || v.trim().ends_with("Bearer"))
            .map(|(k, _)| k.as_str())
            .collect();
        let t0 = Instant::now();
        match upstream::UpstreamClient::connect(s.clone()) {
            Ok(mut client) => match client.list_tools() {
                Ok(list) => {
                    let ms = t0.elapsed().as_millis();
                    let mut idx = index::ToolIndex::default();
                    idx.ingest_tools_list(&s.name, &list);
                    idx.tools.retain(|t| s.is_tool_allowed(&t.name));
                    let destructive = idx.tools.iter().filter(|t| t.destructive_hint).count();
                    healthy += 1;
                    println!(
                        "  [OK]   {:<18} ({:<5}) {:>3} tools | {} ms | destructive={}",
                        s.name,
                        transport,
                        idx.tools.len(),
                        ms,
                        destructive
                    );
                    if !empty_hdrs.is_empty() {
                        println!(
                            "         warn: empty/unset env header value(s): {}",
                            empty_hdrs.join(", ")
                        );
                    }
                }
                Err(e) => {
                    failed += 1;
                    println!(
                        "  [FAIL] {:<18} ({:<5}) tools/list: {}",
                        s.name, transport, e
                    );
                }
            },
            Err(e) => {
                failed += 1;
                println!("  [FAIL] {:<18} ({:<5}) connect: {}", s.name, transport, e);
            }
        }
    }
    println!("Summary: {} healthy, {} failed", healthy, failed);
    if failed > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn cmd_ui(args: &[String]) -> ExitCode {
    let path = args
        .first()
        .filter(|s| !s.starts_with("--"))
        .map(String::as_str)
        .unwrap_or("mcpdiet.json");
    let port: u16 = args
        .windows(2)
        .find(|w| w[0] == "--port")
        .and_then(|w| w[1].parse().ok())
        .unwrap_or(0);
    let cfg = match DietConfig::load(Path::new(path)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return ExitCode::from(1);
        }
    };
    let proxy = DietProxy::start(&cfg);
    if let Err(e) = tui::serve_dashboard(&proxy, port) {
        eprintln!("{}", e);
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

fn cmd_export_client(args: &[String]) -> ExitCode {
    let Some(client) = args.first() else {
        eprintln!(
            "Usage: mcpdiet export-client <claude|cursor|vscode|cline|antigravity|windsurf|zed> [mcpdiet.json]"
        );
        return ExitCode::from(2);
    };
    let cfg_path = args.get(1).map(String::as_str).unwrap_or("mcpdiet.json");
    let bin_path = env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "mcpdiet".to_string());
    match audit::export_client_config(client, &bin_path, cfg_path) {
        Ok(snippet) => {
            println!("{}", snippet);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", e);
            ExitCode::from(2)
        }
    }
}

fn cmd_completions(args: &[String]) -> ExitCode {
    let Some(shell) = args.first() else {
        eprintln!("Usage: mcpdiet completions <bash|zsh|fish|powershell>");
        return ExitCode::from(2);
    };
    match audit::generate_completions(shell) {
        Ok(script) => {
            print!("{}", script);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", e);
            ExitCode::from(2)
        }
    }
}

fn cmd_proxy(args: &[String]) -> ExitCode {
    let path = args.first().map(String::as_str).unwrap_or("mcpdiet.json");
    let cfg = match DietConfig::load(Path::new(path)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return ExitCode::from(1);
        }
    };
    let mut proxy = DietProxy::start(&cfg);
    eprintln!(
        "[mcpdiet] ready: {} upstream tool(s) behind 3 meta-tools",
        proxy.index.tools.len()
    );
    proxy.serve_stdio();
    ExitCode::SUCCESS
}
