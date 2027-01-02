//! MCPDiet CLI — Put every MCP server on a Turn-1 token diet.

mod config;
mod http;
mod index;
mod json;
mod proxy;
mod upstream;

use config::DietConfig;
use proxy::{DietProxy, META_TOOLS_JSON};
use std::env;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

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
    mcpdiet proxy <config.json>    Run stdio JSON-RPC 2.0 MCP proxy (3 meta-tools only)\n\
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
    let stats = proxy.index.compute_savings(META_TOOLS_JSON);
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
            "  MCPDiet meta-tools (3) : {} bytes (~{} tokens)",
            stats.diet_schema_bytes, stats.diet_est_tokens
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
