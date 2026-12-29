//! MCPDiet CLI — Put every MCP server on a Turn-1 token diet.

mod config;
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
    mcpdiet init [mcpdiet.json]    Create starter mcpdiet.json configuration\n\
    mcpdiet bench <config.json>    Measure exact Turn-1 token savings across upstream servers\n\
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

fn cmd_bench(args: &[String]) -> ExitCode {
    let path = args.first().map(String::as_str).unwrap_or("mcpdiet.json");
    let cfg = match DietConfig::load(Path::new(path)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return ExitCode::from(1);
        }
    };
    let proxy = DietProxy::start(&cfg);
    let stats = proxy.index.compute_savings(META_TOOLS_JSON);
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
