//! "Preguntar a Claude" about a folder: `claude -p` with a metadata-only prompt
//! (`disk_space::advice`), no tools and no MCP servers, one turn.

use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;

use disk_space::advice::{self, Advice};

fn os_name() -> &'static str {
    if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

/// Blocking (a few seconds to measure, ~10 s for Claude): run it off the main thread.
pub fn ask(path: &Path, cancel: &AtomicBool) -> Result<Advice, String> {
    let claude = crate::moli::claude_bin().ok_or("No encontré `claude` instalado.")?;
    let summary = advice::summarize(path, cancel);
    let prompt = advice::prompt(&summary, os_name(), std::time::SystemTime::now());
    let mut child = platform::command(claude)
        .args(["-p", "--output-format", "text", "--max-turns", "1", "--strict-mcp-config"])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("No se pudo ejecutar claude: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(prompt.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("claude falló: {}", if err.trim().is_empty() { text.trim() } else { err.trim() }));
    }
    advice::parse(&text).ok_or_else(|| "Claude no respondió en el formato esperado.".into())
}
