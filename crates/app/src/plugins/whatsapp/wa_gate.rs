//! Read-only gate for the headless Claude that drafts WhatsApp replies with a project's context.
//! Runs as a Claude Code `PreToolUse` hook (`juan-terminal --wa-tool-gate`): reads the hook JSON
//! on stdin and allows only tools that look at things (files, read-only shell commands, read-only
//! `ssh_exec`, MCP/connector tools named get/list/search/read…, SELECT queries). Everything else
//! is denied, whatever the user's own permission rules say.

use serde_json::{Value, json};

/// Entry point for `--wa-tool-gate`.
pub fn run() {
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
    let v: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let tool = v.get("tool_name").and_then(|t| t.as_str()).unwrap_or("");
    let args = v.get("tool_input").cloned().unwrap_or(Value::Null);
    let (allow, reason) = match decide(tool, &args) {
        Ok(()) => (true, "lectura permitida".to_string()),
        Err(r) => (false, r),
    };
    println!(
        "{}",
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": if allow { "allow" } else { "deny" },
            "permissionDecisionReason": reason,
        }})
    );
}

const READ_TOOLS: &[&str] = &["Read", "Grep", "Glob", "LS", "WebFetch", "WebSearch", "TodoWrite", "ToolSearch", "ListMcpResourcesTool", "ReadMcpResourceTool", "Task", "Agent"];

const OURS_OK: &[&str] = &["whatsapp_read_chat", "whatsapp_search", "whatsapp_get_media", "whatsapp_list_chats", "list_servers", "list_dev_servers"];

/// First word of an MCP tool name that marks it as read-only.
const READ_VERBS: &[&str] = &[
    "get", "list", "search", "read", "query", "describe", "fetch", "find", "view", "show", "lookup", "count", "retrieve", "download", "inspect", "explain", "preview", "browse", "workspace",
];

pub fn decide(tool: &str, args: &Value) -> Result<(), String> {
    if READ_TOOLS.contains(&tool) {
        return Ok(());
    }
    if tool == "Bash" {
        let cmd = args.get("command").and_then(|c| c.as_str()).unwrap_or("");
        return read_only_shell(cmd);
    }
    if let Some(rest) = tool.strip_prefix("mcp__") {
        let (server, name) = rest.split_once("__").unwrap_or(("", rest));
        if server == "juan-terminal" {
            if OURS_OK.contains(&name) {
                return Ok(());
            }
            if name == "ssh_exec" {
                let cmd = args.get("command").and_then(|c| c.as_str()).unwrap_or("");
                return read_only_shell(cmd);
            }
            return Err(format!("{name} no está permitido: modo solo lectura."));
        }
        let lower = name.to_ascii_lowercase();
        if lower.contains("sql") {
            return match args.as_object().into_iter().flat_map(|o| o.values()).filter_map(|v| v.as_str()).find(|s| looks_like_sql(s)) {
                Some(sql) if read_only_sql(sql) => Ok(()),
                _ => Err("Solo se permiten consultas SELECT (modo solo lectura).".into()),
            };
        }
        let first = lower.split(['_', '-']).next().unwrap_or("");
        if READ_VERBS.contains(&first) {
            return Ok(());
        }
        return Err(format!("{name} puede modificar datos: modo solo lectura."));
    }
    Err(format!("{tool} no está permitido: modo solo lectura."))
}

fn looks_like_sql(s: &str) -> bool {
    let w = s.trim_start().split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    ["select", "with", "show", "explain", "describe", "desc", "insert", "update", "delete", "drop", "alter", "create", "truncate", "replace", "merge", "grant", "call", "set"].contains(&w.as_str())
}

fn read_only_sql(sql: &str) -> bool {
    let s = sql.trim().trim_end_matches(';').to_ascii_lowercase();
    if s.contains(';') {
        return false;
    }
    let first = s.split_whitespace().next().unwrap_or("");
    if !["select", "with", "show", "explain", "describe", "desc"].contains(&first) {
        return false;
    }
    let words: Vec<&str> = s.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').collect();
    !words.iter().any(|w| ["insert", "update", "delete", "drop", "alter", "create", "truncate", "grant", "revoke", "merge", "replace", "into", "call", "lock"].contains(w))
}

/// Commands allowed as the program of each pipeline segment.
const SHELL_OK: &[&str] = &[
    "cat", "head", "tail", "grep", "egrep", "fgrep", "rg", "ls", "ll", "find", "wc", "du", "df", "free", "uptime", "ps", "pgrep", "pwd", "whoami", "hostname", "date", "echo", "printf", "stat", "file", "sort", "uniq", "cut", "awk", "sed", "jq", "tr", "column", "printenv", "uname", "id", "which", "type", "journalctl", "netstat", "ss", "lsof", "cd", "true", "nl", "zcat", "zgrep", "less", "more", "tree", "realpath", "basename", "dirname", "diff", "md5sum", "sha256sum", "getent", "dig", "nslookup", "ping", "vmstat", "iostat", "top", "w", "last", "env", "curl", "git", "docker", "systemctl", "service", "kubectl", "pm2", "supervisorctl", "nginx", "crontab", "redis-cli", "php", "node", "npm", "composer", "mysql", "psql",
];

pub fn read_only_shell(cmd: &str) -> Result<(), String> {
    let deny = |why: &str| Err(format!("Comando bloqueado (solo lectura): {why}"));
    let cleaned = cmd.replace("2>&1", "").replace("2>/dev/null", "").replace(">/dev/null", "").replace("> /dev/null", "");
    if cleaned.contains('>') {
        return deny("redirección a archivo");
    }
    if cleaned.contains('`') || cleaned.contains("$(") || cleaned.contains("<(") {
        return deny("sustitución de comandos");
    }
    for seg in cleaned.split(['|', ';', '\n', '&']) {
        let mut words = seg.split_whitespace().skip_while(|w| w.contains('=') && !w.starts_with('-')).peekable();
        let Some(prog) = words.next() else { continue };
        let prog = prog.rsplit('/').next().unwrap_or(prog);
        let rest: Vec<&str> = words.collect();
        let has = |flags: &[&str]| rest.iter().any(|w| flags.iter().any(|f| w == f || w.starts_with(&format!("{f}="))));
        // A short flag in any spelling: `-o FILE`, `-oFILE`, or inside a cluster (`-sXPOST`).
        // Scanning a cluster stops at a flag that takes a value (`-HAccept: x` has no -o).
        let valued = match prog {
            "curl" => "HAeubcmwxEUrzYyCDPQt",
            "sort" => "ktST",
            _ => "",
        };
        let short = |c: char| rest.iter().any(|w| w.starts_with('-') && !w.starts_with("--") && short_cluster_has(&w[1..], c, valued));
        let long = |names: &[&str]| rest.iter().any(|w| names.iter().any(|n| w.starts_with(n)));
        let positional: Vec<&str> = rest.iter().filter(|w| !w.starts_with('-')).copied().collect();
        let sub = positional.first().copied().unwrap_or("");
        let ok = match prog {
            p if !SHELL_OK.contains(&p) => false,
            "find" => !rest.iter().any(|w| ["-delete", "-exec", "-ok", "-fprint", "-fls"].iter().any(|f| w.starts_with(f))),
            "sed" => sed_read_only(&rest),
            "awk" => !seg.contains("system") && !seg.contains("print >") && !has(&["-i", "--include"]) && !long(&["--inplace"]),
            "sort" => !short('o') && !long(&["--output"]),
            "uniq" => positional.len() <= 1,
            "tree" => !short('o') && !long(&["--output"]),
            "env" => rest.is_empty(),
            "curl" => !['X', 'd', 'F', 'T', 'o', 'O', 'K'].iter().any(|c| short(*c)) && !long(&["--request", "--data", "--form", "--upload-file", "--output", "--remote-name", "--config", "--json"]),
            "git" => git_read_only(&rest, &positional),
            "docker" => {
                let sub2 = positional.get(1).copied().unwrap_or("");
                ["ps", "logs", "inspect", "images", "stats", "top", "version", "info"].contains(&sub) || (sub == "compose" && ["ps", "logs", "config", "images", "top"].contains(&sub2))
            }
            "systemctl" => ["status", "is-active", "is-enabled", "list-units", "list-timers", "show", "cat"].contains(&sub),
            // `service NAME status` / `service --status-all`, nothing else.
            "service" => (positional.len() == 2 && positional[1] == "status") || (rest.len() == 1 && rest[0] == "--status-all"),
            "kubectl" => ["get", "describe", "logs", "top", "explain", "version"].contains(&sub),
            "pm2" => ["list", "ls", "logs", "status", "show", "describe", "jlist", "info"].contains(&sub),
            "supervisorctl" => ["status", "tail", "avail"].contains(&sub),
            "nginx" => has(&["-t", "-T", "-v", "-V"]),
            "crontab" => has(&["-l"]),
            "redis-cli" => redis_read_only(&rest),
            "php" | "node" | "npm" | "composer" => has(&["-v", "--version", "-V"]) || (prog == "npm" && ["ls", "list", "view", "outdated"].contains(&sub)) || (prog == "composer" && ["show", "outdated"].contains(&sub)),
            "mysql" | "psql" => {
                let q = rest.iter().position(|w| *w == "-e" || *w == "-c").and_then(|i| rest.get(i + 1..)).map(|r| r.join(" ")).unwrap_or_default();
                let q = q.trim_matches(['"', '\'']);
                !q.is_empty() && read_only_sql(q)
            }
            _ => true,
        };
        if !ok {
            return deny(seg.trim());
        }
    }
    Ok(())
}

/// Whether the short-flag cluster `flags` (without its `-`) contains `c` before any flag that
/// takes the rest of the word as its value.
fn short_cluster_has(flags: &str, c: char, valued: &str) -> bool {
    for ch in flags.chars() {
        if ch == c {
            return true;
        }
        if valued.contains(ch) {
            return false;
        }
    }
    false
}

/// `sed` that only prints: known flags (no -i in any spelling, no -f script file) and scripts
/// made of p / d / q / = / n and s/// without the w or e flags (GNU sed can write files and
/// run commands from a script). Anything that doesn't parse is refused.
fn sed_read_only(rest: &[&str]) -> bool {
    const FLAGS: &[&str] = &["-n", "-E", "-r", "-e", "-u", "-z", "-nE", "-En", "-rn", "-nr", "--quiet", "--silent", "--regexp-extended", "--posix"];
    let mut scripts = Vec::new();
    let mut files = 0;
    let mut i = 0;
    while i < rest.len() {
        let w = rest[i];
        if let Some(s) = w.strip_prefix("--expression=") {
            scripts.push(s);
        } else if w == "-e" || w == "--expression" {
            i += 1;
            scripts.push(rest.get(i).copied().unwrap_or(""));
        } else if w.starts_with('-') && w.len() > 1 {
            if !FLAGS.contains(&w) {
                return false;
            }
        } else {
            files += 1;
            if files == 1 && !rest.iter().any(|w| *w == "-e" || *w == "--expression" || w.starts_with("--expression=")) {
                scripts.push(w);
            }
        }
        i += 1;
    }
    !scripts.is_empty() && scripts.iter().all(|s| sed_script_ok(s.trim_matches(['\'', '"'])))
}

fn sed_script_ok(script: &str) -> bool {
    script.split(['\n', ';']).all(|cmd| {
        let mut c = cmd.trim();
        // Address: line numbers / $ / ranges / /regex/, then an optional `!`.
        loop {
            let before = c.len();
            c = c.trim_start_matches(|ch: char| ch.is_ascii_digit() || matches!(ch, ',' | '$' | '~' | '+' | ' '));
            if let Some(r) = c.strip_prefix('/') {
                match end_of_delimited(r, '/') {
                    Some(after) => c = after,
                    None => return false,
                }
            }
            if c.len() == before {
                break;
            }
        }
        let c = c.strip_prefix('!').unwrap_or(c).trim();
        match c {
            "" | "p" | "d" | "q" | "=" | "n" => true,
            _ => {
                let Some(r) = c.strip_prefix('s') else { return false };
                let mut chars = r.chars();
                let Some(d) = chars.next().filter(|d| !d.is_alphanumeric() && *d != '\\' && *d != ' ') else { return false };
                let Some(after_pat) = end_of_delimited(chars.as_str(), d) else { return false };
                let Some(flags) = end_of_delimited(after_pat, d) else { return false };
                flags.chars().all(|f| matches!(f, 'g' | 'p' | 'i' | 'I' | '0'..='9'))
            }
        }
    })
}

/// Text after the next unescaped `d` in `s`.
fn end_of_delimited(s: &str, d: char) -> Option<&str> {
    let mut escaped = false;
    for (i, ch) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == d {
            return Some(&s[i + ch.len_utf8()..]);
        }
    }
    None
}

/// git subcommands that only look. Global `-c` (a pager or alias can run anything) and
/// output-file / run-a-program options are refused everywhere.
fn git_read_only(rest: &[&str], positional: &[&str]) -> bool {
    let danger = |w: &&str| *w == "-c" || ["--output", "--config-env", "--exec", "--open-files-in-pager", "-O", "--upload-pack", "--receive-pack"].iter().any(|f| w.starts_with(f));
    if rest.iter().any(danger) {
        return false;
    }
    let has = |f: &[&str]| rest.iter().any(|w| f.iter().any(|x| w == x || w.starts_with(&format!("{x}="))));
    let second = positional.get(1).copied();
    match positional.first().copied().unwrap_or("") {
        "log" | "show" | "status" | "diff" | "rev-parse" | "ls-files" | "blame" | "describe" | "shortlog" | "grep" => true,
        // Listing only: a name (or -d/-m/-u…) creates, deletes, renames or re-points.
        "branch" => {
            !has(&["-d", "-D", "-m", "-M", "-c", "-C", "-f", "-u", "--delete", "--move", "--copy", "--force", "--set-upstream-to", "--unset-upstream", "--edit-description", "--track", "--no-track"])
                && (positional.len() == 1 || has(&["--list", "-l", "--contains", "--no-contains", "--merged", "--no-merged", "--points-at"]))
        }
        "remote" => second.is_none() || matches!(second, Some("show" | "get-url")),
        "reflog" => !matches!(second, Some("expire" | "delete")),
        "config" => has(&["--get", "--get-all", "--get-regexp", "--list", "-l"]) && !has(&["--unset", "--unset-all", "--add", "--replace-all", "--rename-section", "--remove-section", "--edit", "-e"]),
        _ => false,
    }
}

/// redis-cli running one read command (flags and their values skipped).
fn redis_read_only(rest: &[&str]) -> bool {
    const VALUED: &[&str] = &["-h", "-p", "-a", "-n", "-u", "-s", "--user", "--pass", "--sni", "--cacert", "--cert", "--key"];
    const READ: &[&str] = &["GET", "MGET", "KEYS", "SCAN", "INFO", "TTL", "PTTL", "HGET", "HMGET", "HGETALL", "HKEYS", "HLEN", "LRANGE", "LLEN", "SMEMBERS", "SCARD", "EXISTS", "TYPE", "DBSIZE", "PING", "ZRANGE", "ZCARD", "STRLEN"];
    if rest.iter().any(|w| *w == "--pipe" || w.starts_with("--eval")) {
        return false;
    }
    let mut i = 0;
    while i < rest.len() && rest[i].starts_with('-') {
        i += if VALUED.contains(&rest[i]) { 2 } else { 1 };
    }
    rest.get(i).is_some_and(|c| READ.contains(&c.to_ascii_uppercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell() {
        assert!(read_only_shell("tail -n 200 /var/log/app.log | grep ERROR").is_ok());
        assert!(read_only_shell("docker logs api --tail 50 2>&1").is_ok());
        assert!(read_only_shell("git log --oneline -5").is_ok());
        assert!(read_only_shell("rm -rf /").is_err());
        assert!(read_only_shell("echo hi > x").is_err());
        assert!(read_only_shell("ls && rm x").is_err());
        assert!(read_only_shell("sed -i s/a/b/ f").is_err());
        assert!(read_only_shell("find . -delete").is_err());
        assert!(read_only_shell("docker restart api").is_err());
        assert!(read_only_shell("systemctl restart nginx").is_err());
        assert!(read_only_shell("systemctl status nginx").is_ok());
        assert!(read_only_shell("cat $(echo x)").is_err());
        assert!(read_only_shell("mysql -e \"SELECT id FROM users LIMIT 5\"").is_ok());
        assert!(read_only_shell("mysql -e \"DELETE FROM users\"").is_err());
        assert!(read_only_shell("curl -X POST https://x").is_err());
    }

    #[test]
    fn shell_bypasses_are_closed() {
        // sed: in-place in any spelling, script files, w/e commands and flags.
        for c in ["sed -Ei s/a/b/ f", "sed -ni p f", "sed --in-place=.bak s/a/b/ f", "sed -f x.sed f", "sed -n '1e touch x' f", "sed 's/a/b/w out' f", "sed 's/a/b/e' f", "sed -n '1w out' f"] {
            assert!(read_only_shell(c).is_err(), "{c}");
        }
        for c in ["sed -n '10,20p' f", "sed -n '/start/,/end/p' f", "sed 's/a/b/g' f", "sed -E 's#x#y#' f", "sed -e 's/a/b/' -e '5q' f"] {
            assert!(read_only_shell(c).is_ok(), "{c}");
        }
        // Writing through other read tools.
        for c in ["sort -o out f", "sort -oout f", "sort --output=out f", "uniq in out", "tree -o out", "awk -i inplace '{print}' f", "find . -fprint0 out"] {
            assert!(read_only_shell(c).is_err(), "{c}");
        }
        assert!(read_only_shell("sort -u f | uniq -c").is_ok());
        // curl's attached short flags.
        assert!(read_only_shell("curl -s -H Accept:json https://x").is_ok());
        assert!(read_only_shell("curl -HAccept:foo https://x").is_ok());
        for c in ["curl -sXPOST https://x", "sort -uo out f", "curl -XPOST https://x", "curl -dfoo https://x", "curl -oFILE https://x", "curl --data-raw x https://x", "curl -K cfg"] {
            assert!(read_only_shell(c).is_err(), "{c}");
        }
        assert!(read_only_shell("curl -s https://x/health").is_ok());
        // git that writes or runs programs.
        for c in ["git branch -D main", "git branch nueva", "git remote set-url origin evil", "git reflog expire --expire=now --all", "git log --output=F", "git diff --output F", "git grep -Ols x", "git -c core.pager=x log", "git config user.name x", "git config --unset user.name", "git checkout main", "git push"] {
            assert!(read_only_shell(c).is_err(), "{c}");
        }
        for c in ["git branch", "git branch -a", "git branch --contains abc", "git remote -v", "git remote get-url origin", "git reflog", "git config --get user.name", "git status"] {
            assert!(read_only_shell(c).is_ok(), "{c}");
        }
        // redis-cli: the command word decides; service: only `NAME status`.
        assert!(read_only_shell("redis-cli DEL k GET x").is_err());
        assert!(read_only_shell("redis-cli -h db -p 6379 GET k").is_ok());
        assert!(read_only_shell("redis-cli -n 2 del k").is_err());
        assert!(read_only_shell("service nginx restart status").is_err());
        assert!(read_only_shell("systemctl restart status").is_err());
        assert!(read_only_shell("service nginx status").is_ok());
    }

    #[test]
    fn tools() {
        assert!(decide("Read", &Value::Null).is_ok());
        assert!(decide("Edit", &Value::Null).is_err());
        assert!(decide("Write", &Value::Null).is_err());
        assert!(decide("mcp__juan-terminal__whatsapp_send", &Value::Null).is_err());
        assert!(decide("mcp__juan-terminal__ssh_exec", &json!({"command": "df -h"})).is_ok());
        assert!(decide("mcp__juan-terminal__ssh_exec", &json!({"command": "reboot"})).is_err());
        assert!(decide("mcp__claude_ai_Gmail__search_threads", &Value::Null).is_ok());
        assert!(decide("mcp__claude_ai_Gmail__send_message", &Value::Null).is_err());
        assert!(decide("mcp__blokay__run_sql", &json!({"sql": "select * from t"})).is_ok());
        assert!(decide("mcp__blokay__run_sql", &json!({"sql": "update t set a=1"})).is_err());
    }
}
