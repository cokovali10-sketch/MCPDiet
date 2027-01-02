//! Glob matching, synonym expansion, and typo-tolerant scoring for tool policies and search.

/// Match `text` against a simple case-sensitive glob supporting `*` (any sequence) and `?` (one char).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Returns `true` if `text` matches any exact name or glob pattern in `patterns`.
pub fn matches_any_glob(patterns: &[String], text: &str) -> bool {
    patterns.iter().any(|p| glob_match(p, text))
}

/// Compute bounded Levenshtein edit distance between two ASCII-lowercased strings.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    if av.is_empty() {
        return bv.len();
    }
    if bv.is_empty() {
        return av.len();
    }
    let mut prev: Vec<usize> = (0..=bv.len()).collect();
    let mut curr: Vec<usize> = vec![0; bv.len() + 1];
    for (i, &ac) in av.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in bv.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[bv.len()]
}

/// Expand short developer query tokens with common technical synonyms.
pub fn expand_synonyms(token: &str) -> &'static [&'static str] {
    match token {
        "rm" | "del" | "drop" => &["delete", "remove", "destroy", "purge"],
        "ls" | "dir" => &["list", "browse", "show", "entries"],
        "cat" | "view" => &["read", "get", "open", "fetch"],
        "grep" | "find" => &["search", "query", "lookup", "scan"],
        "db" => &["database", "sql", "postgres", "sqlite", "query"],
        "fs" => &["file", "filesystem", "path", "directory"],
        "gh" => &["github", "repo", "issue", "pull", "pr"],
        "pr" => &["pull", "request", "merge", "diff"],
        "auth" => &["login", "token", "oauth", "permission"],
        "msg" => &["message", "chat", "send", "slack", "email"],
        "log" | "logs" => &["trace", "audit", "events", "history"],
        "stat" | "stats" => &["metrics", "status", "health", "info"],
        "cfg" | "conf" => &["config", "settings", "options"],
        "edit" | "mod" => &["update", "write", "patch", "replace"],
        "mk" | "new" => &["create", "add", "init", "insert"],
        "run" => &["exec", "execute", "invoke", "start", "call"],
        _ => &[],
    }
}

/// Score a single `(server, tool_name, description)` entry against a query string.
pub fn score_tool(query: &str, server: &str, tool_name: &str, description: &str) -> i32 {
    let q_trim = query.trim().to_ascii_lowercase();
    let tokens: Vec<String> = q_trim
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if tokens.is_empty() {
        return 1;
    }

    let name_l = tool_name.to_ascii_lowercase();
    let srv_l = server.to_ascii_lowercase();
    let qual_l = format!("{}::{}", srv_l, name_l);
    let desc_l = description.to_ascii_lowercase();
    let name_parts: Vec<&str> = name_l
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();

    let mut score = 0i32;
    if qual_l == q_trim {
        score += 50;
    } else if glob_match(&q_trim, &qual_l) || glob_match(&q_trim, &name_l) {
        score += 35;
    }

    for tok in &tokens {
        if name_l == *tok {
            score += 20;
        } else if name_l.starts_with(tok) {
            score += 15;
        } else if name_l.contains(tok) {
            score += 10;
        } else if tok.len() >= 4
            && name_parts
                .iter()
                .any(|part| part.len() >= 4 && edit_distance(tok, part) <= 1)
        {
            score += 7;
        }

        if srv_l.contains(tok) {
            score += 6;
        }
        if desc_l.contains(tok) {
            score += 3;
        }

        for syn in expand_synonyms(tok) {
            if name_l.contains(syn) {
                score += 6;
            } else if desc_l.contains(syn) {
                score += 2;
            }
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_wildcards_and_exact() {
        assert!(glob_match("delete_*", "delete_repo"));
        assert!(glob_match("*_drop", "table_drop"));
        assert!(glob_match("read_?ile", "read_file"));
        assert!(!glob_match("read_?ile", "read_files"));
        assert!(!glob_match("delete_*", "list_repos"));
        assert!(glob_match("*", "anything"));
    }

    #[test]
    fn matches_any_glob_checks_slice() {
        let pats = vec!["delete_*".to_string(), "drop_table".to_string()];
        assert!(matches_any_glob(&pats, "delete_issue"));
        assert!(matches_any_glob(&pats, "drop_table"));
        assert!(!matches_any_glob(&pats, "get_issue"));
    }

    #[test]
    fn edit_distance_handles_single_typo() {
        assert_eq!(edit_distance("scn", "scan"), 1);
        assert_eq!(edit_distance("serach", "search"), 2);
        assert_eq!(edit_distance("read", "read"), 0);
        assert_eq!(edit_distance("deleet", "delete"), 2);
        assert_eq!(edit_distance("dlete", "delete"), 1);
    }

    #[test]
    fn synonyms_and_typo_tolerance_boost_relevant_tools() {
        let syn_score = score_tool("rm", "gh", "delete_repository", "Remove a repo");
        assert!(syn_score > 0, "expected synonym match for rm -> delete");

        let typo_score = score_tool("dlete", "gh", "delete_issue", "Issue management");
        assert!(typo_score > 0, "expected typo match for dlete -> delete");

        let exact = score_tool("gh::delete_issue", "gh", "delete_issue", "");
        assert!(exact >= 50);
    }
}
