//! Structured JSONL audit logging, client config exporters, and shell completions.

use crate::json::json_escape;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Structured event written to the optional JSONL audit log.
pub struct AuditEvent<'a> {
    pub event: &'a str,
    pub server: &'a str,
    pub tool: &'a str,
    pub duration_ms: u128,
    pub bytes_out: usize,
    pub truncated: bool,
    pub error: Option<&'a str>,
}

/// Append a single structured JSONL audit event to `path` (best-effort; never crashes the proxy).
pub fn append_audit_event(path: &Path, ev: &AuditEvent<'_>) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let err_json = match ev.error {
        Some(e) => format!("\"{}\"", json_escape(e)),
        None => "null".to_string(),
    };
    let line = format!(
        "{{\"ts\":{},\"event\":\"{}\",\"server\":\"{}\",\"tool\":\"{}\",\"duration_ms\":{},\"bytes_out\":{},\"truncated\":{},\"error\":{}}}\n",
        ts,
        json_escape(ev.event),
        json_escape(ev.server),
        json_escape(ev.tool),
        ev.duration_ms,
        ev.bytes_out,
        ev.truncated,
        err_json
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Render copy-paste configuration JSON for popular MCP clients.
pub fn export_client_config(
    client: &str,
    bin_path: &str,
    config_path: &str,
) -> Result<String, String> {
    let bin = json_escape(bin_path);
    let cfg = json_escape(config_path);
    match client.to_ascii_lowercase().as_str() {
        "claude" | "cursor" | "cline" | "antigravity" | "windsurf" => Ok(format!(
            "{{\n  \"mcpServers\": {{\n    \"mcpdiet\": {{\n      \"command\": \"{}\",\n      \"args\": [\"proxy\", \"{}\"]\n    }}\n  }}\n}}",
            bin, cfg
        )),
        "vscode" => Ok(format!(
            "{{\n  \"servers\": {{\n    \"mcpdiet\": {{\n      \"type\": \"stdio\",\n      \"command\": \"{}\",\n      \"args\": [\"proxy\", \"{}\"]\n    }}\n  }}\n}}",
            bin, cfg
        )),
        "zed" => Ok(format!(
            "{{\n  \"context_servers\": {{\n    \"mcpdiet\": {{\n      \"command\": {{\n        \"path\": \"{}\",\n        \"args\": [\"proxy\", \"{}\"]\n      }}\n    }}\n  }}\n}}",
            bin, cfg
        )),
        other => Err(format!(
            "Unsupported client '{}'. Use: claude, cursor, vscode, cline, antigravity, windsurf, or zed.",
            other
        )),
    }
}

/// Render shell completion script for `bash`, `zsh`, `fish`, or `powershell`.
pub fn generate_completions(shell: &str) -> Result<&'static str, String> {
    match shell.to_ascii_lowercase().as_str() {
        "bash" => Ok(r#"_mcpdiet() {
  local cur="${COMP_WORDS[COMP_CWORD]}"
  local cmds="init import bench doctor ui export-client completions proxy version help"
  if [[ ${COMP_CWORD} -eq 1 ]]; then
    COMPREPLY=( $(compgen -W "${cmds}" -- "${cur}") )
  elif [[ "${COMP_WORDS[1]}" == "export-client" && ${COMP_CWORD} -eq 2 ]]; then
    COMPREPLY=( $(compgen -W "claude cursor vscode cline antigravity windsurf zed" -- "${cur}") )
  elif [[ "${COMP_WORDS[1]}" == "completions" && ${COMP_CWORD} -eq 2 ]]; then
    COMPREPLY=( $(compgen -W "bash zsh fish powershell" -- "${cur}") )
  fi
}
complete -F _mcpdiet mcpdiet
"#),
        "zsh" => Ok(r#"#compdef mcpdiet
_mcpdiet() {
  local -a cmds
  cmds=(
    'init:Create starter mcpdiet.json'
    'import:Import existing mcpServers config'
    'bench:Measure Turn-1 token savings'
    'doctor:Health-check all stdio/HTTP upstreams'
    'ui:Launch local web dashboard'
    'export-client:Generate MCP client JSON snippet'
    'completions:Print shell completion script'
    'proxy:Run stdio JSON-RPC 2.0 proxy'
    'version:Print version'
  )
  _describe 'command' cmds
}
_mcpdiet "$@"
"#),
        "fish" => Ok(
            r#"complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'init' -d 'Create starter mcpdiet.json'
complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'import' -d 'Import existing mcpServers config'
complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'bench' -d 'Measure Turn-1 token savings'
complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'doctor' -d 'Health-check all stdio/HTTP upstreams'
complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'ui' -d 'Launch local web dashboard'
complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'export-client' -d 'Generate MCP client JSON snippet'
complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'completions' -d 'Print shell completion script'
complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'proxy' -d 'Run stdio JSON-RPC 2.0 proxy'
complete -c mcpdiet -f -n '__fish_use_subcommand' -a 'version' -d 'Print version'
"#,
        ),
        "powershell" | "ps1" => Ok(
            r#"Register-ArgumentCompleter -Native -CommandName mcpdiet -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $cmds = @('init','import','bench','doctor','ui','export-client','completions','proxy','version','help')
    $cmds | Where-Object { $_ -like "$wordToComplete*" } | ForEach-Object {
        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
    }
}
"#,
        ),
        other => Err(format!(
            "Unsupported shell '{}'. Use: bash, zsh, fish, or powershell.",
            other
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_valid_client_snippets() {
        let claude = export_client_config("claude", "/bin/mcpdiet", "/etc/mcpdiet.json").unwrap();
        assert!(claude.contains(r#""mcpServers""#));
        assert!(claude.contains(r#""/bin/mcpdiet""#));

        let vscode = export_client_config("vscode", "/bin/mcpdiet", "/etc/mcpdiet.json").unwrap();
        assert!(vscode.contains(r#""servers""#));
        assert!(vscode.contains(r#""stdio""#));

        let zed = export_client_config("zed", "/bin/mcpdiet", "/etc/mcpdiet.json").unwrap();
        assert!(zed.contains(r#""context_servers""#));

        assert!(export_client_config("unknown", "a", "b").is_err());
    }

    #[test]
    fn generates_completions_for_all_shells() {
        for sh in ["bash", "zsh", "fish", "powershell"] {
            let script = generate_completions(sh).unwrap();
            assert!(script.contains("mcpdiet"));
            assert!(script.contains("doctor"));
            assert!(script.contains("ui"));
        }
        assert!(generate_completions("cmd").is_err());
    }

    #[test]
    fn appends_structured_audit_jsonl() {
        let tmp = std::env::temp_dir().join("mcpdiet_audit_test.jsonl");
        let _ = std::fs::remove_file(&tmp);
        append_audit_event(
            &tmp,
            &AuditEvent {
                event: "call",
                server: "gh",
                tool: "list_repos",
                duration_ms: 42,
                bytes_out: 1280,
                truncated: false,
                error: None,
            },
        );
        append_audit_event(
            &tmp,
            &AuditEvent {
                event: "call",
                server: "gh",
                tool: "delete_repo",
                duration_ms: 11,
                bytes_out: 0,
                truncated: false,
                error: Some("blocked by policy"),
            },
        );
        let content = std::fs::read_to_string(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains(r#""event":"call""#));
        assert!(lines[1].contains(r#""error":"blocked by policy""#));
    }
}
