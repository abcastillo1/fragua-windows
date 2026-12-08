//! Claude's browser tools, MCP side (the `--mcp-servers` process): with the plugin on they
//! replace the Brave tools, and each call goes to the running app through `control.rs`'s socket.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};

pub const INSTRUCTIONS: &str = " The user browses inside Fragua (its built-in browser, with the user's logins): reach it through browser_tabs, browser_open, browser_close, browser_screenshot, browser_eval_js and browser_pick_element (the user points at an element). Use them when the user asks to look at, check or screenshot something in their browser or a page that needs their session; tabs are the current project's. Prefer the local dev server URL for their own app as said above.";

pub fn tools() -> Vec<Value> {
    if cfg!(not(target_os = "macos")) {
        return Vec::new();
    }
    let tab = json!({"type": "integer", "description": "Tab number from browser_tabs (1-based). Default: the tab in front (else the last one)."});
    vec![
        json!({
            "name": "browser_tabs",
            "description": "List the browser tabs open in Fragua for this project (number, active flag, title, URL).",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true},
        }),
        json!({
            "name": "browser_open",
            "description": "Open a URL in Fragua's browser: in a new tab (default) or in the current one. Waits until it loads.",
            "inputSchema": {"type": "object", "properties": {
                "url": {"type": "string"},
                "new_tab": {"type": "boolean", "description": "Default true. false = navigate the tab in front."},
            }, "required": ["url"]},
        }),
        json!({
            "name": "browser_close",
            "description": "Close a tab of Fragua's browser (frees its memory). Close the tabs you opened once you're done with them.",
            "inputSchema": {"type": "object", "properties": {"tab": {"type": "integer", "description": "Tab number from browser_tabs (1-based). Default: the tab in front."}}},
        }),
        json!({
            "name": "browser_screenshot",
            "description": "Screenshot a page in Fragua's browser (the visible viewport). Brings that tab to the front first. By default returns a compressed grayscale image (quality=low); pass quality=full only when color or detail is needed. Returns the image, its size and the saved path.",
            "inputSchema": {"type": "object", "properties": {
                "tab": tab,
                "wait_ms": {"type": "integer", "description": "Extra wait before capturing, after the page finished loading. Default 300."},
                "quality": {"type": "string", "enum": ["low", "full"], "description": "low (default): grayscale JPEG, long edge 1000 px. full: color PNG, long edge 1600 px; only when color or fine detail matters."},
            }},
        }),
        json!({
            "name": "browser_eval_js",
            "description": "Run JavaScript in a page of Fragua's browser and return the result (strings as is, objects as JSON). Useful to read text, check the DOM or scroll before a screenshot.",
            "inputSchema": {"type": "object", "properties": {
                "tab": tab,
                "code": {"type": "string", "description": "JavaScript expression/statements; the value of the last expression is returned."},
            }, "required": ["code"]},
        }),
        json!({
            "name": "browser_pick_element",
            "description": "Let the user click an element in a page of Fragua's browser; returns its context (selector, component and source file when available, styles, HTML) and a screenshot of it. Blocks until the user picks (Esc cancels).",
            "inputSchema": {"type": "object", "properties": {"tab": tab}},
        }),
    ]
}

fn text(s: impl Into<String>) -> Value {
    json!({"type": "text", "text": s.into()})
}

fn roundtrip(mut body: Value, timeout: Duration) -> Result<Value, String> {
    body["project"] = json!(std::env::var("JT_PROJECT_ID").unwrap_or_default());
    #[cfg(not(unix))]
    return Err(format!("unsupported: {timeout:?}"));
    #[cfg(unix)]
    let mut stream = std::os::unix::net::UnixStream::connect(super::control::socket_path())
        .map_err(|_| "Fragua no está abierto o su navegador está apagado (plugin Navegador).".to_string())?;
    stream.set_read_timeout(Some(timeout)).ok();
    stream.write_all(format!("{body}\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).map_err(|e| format!("Sin respuesta de Fragua: {e}"))?;
    let v: Value = serde_json::from_str(line.trim()).map_err(|e| format!("Respuesta inválida: {e}"))?;
    if v.get("ok").and_then(|o| o.as_bool()) == Some(true) {
        Ok(v)
    } else {
        Err(v.get("error").and_then(|e| e.as_str()).unwrap_or("error").to_string())
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

pub fn call(name: &str, args: &Value) -> Option<(Vec<Value>, bool)> {
    let mut body = args.clone();
    if !body.is_object() {
        body = json!({});
    }
    let mut req = |op: &str, secs: u64| {
        body["op"] = json!(op);
        roundtrip(body.clone(), Duration::from_secs(secs))
    };
    let result: Result<Vec<Value>, String> = match name {
        "browser_tabs" => req("tabs", 30).map(|v| vec![text(s(&v, "text"))]),
        "browser_open" => req("open", 40).map(|v| vec![text(s(&v, "text"))]),
        "browser_close" => req("close", 20).map(|v| vec![text(s(&v, "text"))]),
        "browser_eval_js" => req("eval", 60).map(|v| vec![text(s(&v, "text"))]),
        "browser_screenshot" => req("screenshot", 60).and_then(|v| {
            let full = args.get("quality").and_then(|q| q.as_str()) == Some("full");
            crate::brave::shot_content(PathBuf::from(s(&v, "path")), full, &s(&v, "text"))
        }),
        "browser_pick_element" => req("pick", 200).and_then(|v| {
            let pick: Value = serde_json::from_str(&s(&v, "pick")).map_err(|e| e.to_string())?;
            let shot = Some(PathBuf::from(s(&v, "path"))).filter(|p| p.is_file());
            let mut out = vec![text(crate::brave::pick_summary(&pick, shot.as_deref(), "Fragua's browser"))];
            if let Some(bytes) = shot.and_then(|p| std::fs::read(p).ok()) {
                out.push(json!({"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(bytes), "mimeType": "image/png"}));
            }
            Ok(out)
        }),
        _ => return None,
    };
    Some(match result {
        Ok(content) => (content, false),
        Err(e) => (vec![text(e)], true),
    })
}
