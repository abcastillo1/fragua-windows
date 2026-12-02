//! Claude Code sessions stored on disk (`~/.claude/projects/<encoded cwd>/<id>.jsonl`), for the
//! history picker of a Claude terminal.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub modified: SystemTime,
    pub user_messages: usize,
}

/// Claude encodes the project directory by replacing every non-alphanumeric char with '-'.
pub fn encode_dir(cwd: &Path) -> String {
    cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

pub fn projects_dir() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d).join("projects"),
        _ => platform::home_dir().join(".claude/projects"),
    }
}

pub(crate) fn text_of(content: &serde_json::Value) -> Option<String> {
    match content {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(items) => items.iter().find_map(|i| (i["type"] == "text").then(|| i["text"].as_str().map(str::to_string)).flatten()),
        _ => None,
    }
}

/// Title (custom title / summary / first real user message) and user message count.
pub fn read_session(path: &Path) -> Option<(String, usize)> {
    let f = std::fs::File::open(path).ok()?;
    parse_session(BufReader::new(f).lines().take(4000).map_while(Result::ok))
}

/// [`read_session`] over lines already read (a local file or a server listing).
fn parse_session(lines: impl Iterator<Item = String>) -> Option<(String, usize)> {
    // Same order as Claude's session list: the user's title, then the AI-made one, then a summary.
    let (mut title, mut ai_title, mut summary): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut first_user: Option<String> = None;
    let mut users = 0;
    for line in lines {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        match v["type"].as_str() {
            Some("custom-title") => title = v["customTitle"].as_str().map(str::to_string).or(title),
            Some("ai-title") => ai_title = v["aiTitle"].as_str().filter(|t| !t.is_empty()).map(str::to_string).or(ai_title),
            Some("summary") if summary.is_none() => summary = v["summary"].as_str().map(str::to_string),
            Some("user") if v["isMeta"] != true => {
                if let Some(t) = text_of(&v["message"]["content"]) {
                    let t = t.trim();
                    // Skip command echoes / system reminders / tool results.
                    if !t.is_empty() && !t.starts_with('<') && !t.starts_with("Caveat:") {
                        users += 1;
                        if first_user.is_none() {
                            first_user = Some(t.lines().next().unwrap_or(t).to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut t = title.or(ai_title).or(summary).or(first_user)?;
    if t.chars().count() > 90 {
        t = t.chars().take(88).collect::<String>() + "…";
    }
    Some((t, users))
}

/// Sessions for `cwd`, newest first (empty sessions skipped).
pub fn list_sessions(cwd: &Path, limit: usize) -> Vec<SessionInfo> {
    let dir = projects_dir().join(encode_dir(cwd));
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new() };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files
        .into_iter()
        .filter_map(|(modified, p)| {
            let (title, user_messages) = read_session(&p)?;
            Some(SessionInfo { id: p.file_stem()?.to_string_lossy().into_owned(), title, modified, user_messages })
        })
        .take(limit)
        .collect()
}

/// A saved session from any project, for the history list of the Claude board.
#[derive(Clone, Debug, PartialEq)]
pub struct RecentSession {
    pub info: SessionInfo,
    /// Folder it ran in (`claude --resume` must start there: sessions live per folder).
    pub cwd: Option<PathBuf>,
}

/// The `cwd` Claude records on its messages, from the first lines of a session file.
fn session_cwd(path: &Path) -> Option<PathBuf> {
    let f = std::fs::File::open(path).ok()?;
    BufReader::new(f).lines().take(50).map_while(Result::ok).find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(&line).ok()?;
        v["cwd"].as_str().filter(|c| !c.is_empty()).map(PathBuf::from)
    })
}

/// Newest sessions across every project folder (empty sessions skipped). Reads files: call
/// it off the main thread.
pub fn recent_sessions(limit: usize) -> Vec<RecentSession> {
    let Ok(dirs) = std::fs::read_dir(projects_dir()) else { return Vec::new() };
    let mut files: Vec<(SystemTime, PathBuf)> = dirs
        .flatten()
        .filter(|d| d.path().is_dir())
        .filter_map(|d| std::fs::read_dir(d.path()).ok())
        .flat_map(|rd| rd.flatten().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files
        .into_iter()
        .filter_map(|(modified, p)| {
            let (title, user_messages) = read_session(&p)?;
            let info = SessionInfo { id: p.file_stem()?.to_string_lossy().into_owned(), title, modified, user_messages };
            Some(RecentSession { info, cwd: session_cwd(&p) })
        })
        .take(limit)
        .collect()
}

/// Shell script (POSIX sh, run on a server) listing the newest saved sessions of every project: for each file a
/// `\x1d<mtime>\t<path>` line, then its title / user lines (enough for [`parse_session`]).
// One line: line endings of this file must not end up in the script. Paths go as `./...`:
// Claude's project folders start with '-', which grep / date would take for options.
pub const REMOTE_LISTING: &str = r#"d="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects"; cd "$d" 2>/dev/null || exit 0; ls -t -- ./*/*.jsonl 2>/dev/null | head -n 30 | while IFS= read -r f; do m=$(date -r "$f" +%s 2>/dev/null || stat -c %Y "$f" 2>/dev/null || echo 0); printf '\035%s\t%s\n' "$m" "$d/${f#./}"; grep -E '"type":"(custom-title|ai-title)"' "$f" | tail -n 4 | cut -c1-2000; grep -E '"type":"(summary|user)"' "$f" | grep -v -e '"tool_use_id"' -e '"isMeta":true' | head -n 6 | cut -c1-4000; done"#;

/// [`REMOTE_LISTING`]-style script for one project folder on the server (`project` is its
/// path there): the same sessions Claude (and VS Code) list for that folder.
pub fn remote_listing(project: &str) -> String {
    // Encoded names hold only [A-Za-z0-9-]: safe inside the script.
    let enc = encode_dir(Path::new(project));
    REMOTE_LISTING.replacen(r#"cd "$d" "#, &format!(r#"d="$d/{enc}"; cd "$d" "#), 1).replacen("./*/*.jsonl", "./*.jsonl", 1)
}

/// Sessions from a server's [`REMOTE_LISTING`] output, newest first (empty ones skipped).
pub fn parse_remote_listing(out: &str, limit: usize) -> Vec<RemoteSession> {
    let mut v = Vec::new();
    let mut current: Option<(SystemTime, String, Vec<String>)> = None;
    let flush = |c: Option<(SystemTime, String, Vec<String>)>, v: &mut Vec<RemoteSession>| {
        let Some((modified, path, lines)) = c else { return };
        let cwd = lines.iter().find_map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).ok()?;
            v["cwd"].as_str().filter(|c| !c.is_empty()).map(str::to_string)
        });
        let id = path.rsplit('/').next().unwrap_or_default().trim_end_matches(".jsonl").to_string();
        if let Some((title, user_messages)) = parse_session(lines.into_iter()) {
            v.push(RemoteSession { info: SessionInfo { id, title, modified, user_messages }, cwd, path });
        }
    };
    for line in out.lines() {
        if let Some(head) = line.strip_prefix('\u{1d}') {
            flush(current.take(), &mut v);
            let (m, path) = head.split_once('\t').unwrap_or(("0", head));
            let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(m.trim().parse().unwrap_or(0));
            current = Some((modified, path.to_string(), Vec::new()));
        } else if let Some((_, _, lines)) = current.as_mut() {
            lines.push(line.to_string());
        }
    }
    flush(current.take(), &mut v);
    v.truncate(limit);
    v
}

/// A session saved on a server (remote projects): `cwd` and `path` are server paths.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteSession {
    pub info: SessionInfo,
    pub cwd: Option<String>,
    pub path: String,
}

pub fn ago(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_the_project_folder() {
        let sh = remote_listing("/home/dev/my app");
        assert!(sh.contains(r#"d="$d/-home-dev-my-app"; cd "$d" "#), "{sh}");
        assert!(sh.contains("ls -t -- ./*.jsonl") && !sh.contains("./*/*.jsonl"), "{sh}");
    }

    #[test]
    fn parses_a_server_listing() {
        let out = concat!(
            "\u{1d}1764600000\t/home/dev/.claude/projects/-home-dev-app/abc-1.jsonl\n",
            r#"{"type":"user","cwd":"/home/dev/app","message":{"content":"arregla el login"}}"#, "\n",
            r#"{"type":"user","message":{"content":"<command-name>/clear</command-name>"}}"#, "\n",
            "\u{1d}1764500000\t/home/dev/.claude/projects/-x/empty.jsonl\n",
            "\u{1d}1764400000\t/home/dev/.claude/projects/-x/t.jsonl\n",
            r#"{"type":"summary","summary":"Resumen"}"#, "\n",
            r#"{"type":"user","cwd":"/x","message":{"content":[{"type":"text","text":"hola"}]}}"#, "\n",
        );
        let v = parse_remote_listing(out, 10);
        assert_eq!(v.len(), 2, "the empty session is skipped");
        assert_eq!((v[0].info.id.as_str(), v[0].info.title.as_str(), v[0].cwd.as_deref()), ("abc-1", "arregla el login", Some("/home/dev/app")));
        assert_eq!(v[0].path, "/home/dev/.claude/projects/-home-dev-app/abc-1.jsonl");
        assert_eq!(v[0].info.modified, SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1764600000));
        assert_eq!(v[1].info.title, "Resumen");
    }

    #[test]
    fn encodes_like_claude() {
        assert_eq!(encode_dir(Path::new("/Users/x/Desktop/repositories/blokay/blokay")), "-Users-x-Desktop-repositories-blokay-blokay");
        assert_eq!(encode_dir(Path::new("/a/my.app")), "-a-my-app");
    }

    #[test]
    fn reads_title_and_counts() {
        let p = std::env::temp_dir().join(format!("jt-sess-{}.jsonl", std::process::id()));
        std::fs::write(
            &p,
            [
                r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>x</local-command-caveat>"}}"#,
                r#"{"type":"user","message":{"role":"user","content":"arregla el login\nmás detalles"}}"#,
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"ok"}]}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"x"}]}}"#,
                r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"gracias"}]}}"#,
            ]
            .join("\n"),
        )
        .unwrap();
        assert_eq!(read_session(&p), Some(("arregla el login".to_string(), 2)));
        assert_eq!(session_cwd(&p), None);
        std::fs::write(&p, concat!(
            r#"{"type":"user","message":{"content":"hola"}}"#, "
",
            r#"{"type":"ai-title","aiTitle":"Primer título"}"#, "
",
            r#"{"type":"summary","summary":"Resumen"}"#, "
",
            r#"{"type":"ai-title","aiTitle":"Título de la IA"}"#, "
",
        )).unwrap();
        assert_eq!(read_session(&p).map(|t| t.0).as_deref(), Some("Título de la IA"), "the newest AI title wins over summaries and prompts");
        std::fs::write(&p, "{\"type\":\"summary\"}\n{\"type\":\"user\",\"cwd\":\"/w/app\",\"message\":{\"content\":\"hola\"}}\n").unwrap();
        assert_eq!(session_cwd(&p), Some(PathBuf::from("/w/app")));
        let _ = std::fs::remove_file(p);
    }

    #[test]
    fn lists_real_sessions_if_present() {
        // Smoke test on this machine's data: must not panic, newest first.
        let home = platform::home_dir();
        let s = list_sessions(&home.join("Desktop/repositories/blokay/blokay"), 5);
        for w in s.windows(2) {
            assert!(w[0].modified >= w[1].modified);
        }
    }
}
