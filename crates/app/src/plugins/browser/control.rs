//! Claude's browser tools, app side: a Unix socket (`<state>/browser/control.sock`) where the MCP
//! process (`mcp.rs`, spawned by Claude) sends one JSON request per line and gets one JSON
//! response per line. Requests act on the browser tabs of the window whose active project is
//! the session's project (else the front window).
//!
//! Request:  {"op":"tabs"|"open"|"close"|"eval"|"screenshot"|"pick", "project":"…", "tab":1, "url":"…",
//!            "new_tab":true, "code":"…", "wait_ms":300}
//! Response: {"ok":true, "text":"…", "path":"/tmp/…png", "pick":"{…}"} / {"ok":false, "error":"…"}

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::StreamExt;
use gpui::{App, AsyncApp, WindowHandle};
use serde_json::{Value, json};

use super::inspect::{eval, page_info, pick_page, run_pick, show, sleep, snapshot, wait_loaded};
use crate::workspace::{Workspace, workspace_windows};

pub fn socket_path() -> PathBuf {
    super::data_dir().join("control.sock")
}

type Job = (Value, std::sync::mpsc::Sender<Value>);

/// Starts listening (once per app run). Requests are refused while the plugin is off.
pub fn init(cx: &mut App) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Job>();
    std::thread::Builder::new()
        .name("browser-control".into())
        .spawn(move || {
            let path = socket_path();
            let _ = std::fs::create_dir_all(super::data_dir());
            let _ = std::fs::remove_file(&path);
            let Ok(listener) = std::os::unix::net::UnixListener::bind(&path) else { return };
            for stream in listener.incoming().flatten() {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let mut line = String::new();
                    let mut reader = BufReader::new(&stream);
                    if reader.read_line(&mut line).is_err() {
                        return;
                    }
                    let req: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                    let resp = if tx.unbounded_send((req, reply_tx)).is_ok() {
                        reply_rx.recv_timeout(Duration::from_secs(240)).unwrap_or_else(|_| err("Fragua no respondió a tiempo."))
                    } else {
                        err("Fragua se está cerrando.")
                    };
                    let mut w = &stream;
                    let _ = w.write_all(format!("{resp}\n").as_bytes());
                });
            }
        })
        .ok();
    cx.spawn(async move |cx| {
        while let Some((req, reply)) = rx.next().await {
            cx.spawn(async move |cx| {
                let resp = match handle(&req, cx).await {
                    Ok(v) => v,
                    Err(e) => err(&e),
                };
                let _ = reply.send(resp);
            })
            .detach();
        }
    })
    .detach();
}

fn err(e: &str) -> Value {
    json!({"ok": false, "error": e})
}

fn ok_text(t: String) -> Value {
    json!({"ok": true, "text": t})
}

/// The window showing `project`, else the front one.
fn target(project: &str, cx: &mut App) -> Option<WindowHandle<Workspace>> {
    let windows = workspace_windows(cx);
    windows
        .iter()
        .copied()
        .find(|w| w.read(cx).is_ok_and(|ws| ws.active_project_id() == Some(project)))
        .or_else(|| cx.active_window().and_then(|w| w.downcast::<Workspace>()))
        .or_else(|| windows.first().copied())
}

async fn handle(req: &Value, cx: &mut AsyncApp) -> Result<Value, String> {
    if !super::enabled() {
        return Err("El plugin Navegador de Fragua está apagado.".into());
    }
    let s = |k: &str| req.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let tab = req.get("tab").and_then(|v| v.as_u64()).map(|t| t as usize);
    let project = s("project");
    let win = cx.update(|cx| target(&project, cx)).ok().flatten().ok_or("Fragua no tiene ventanas abiertas.")?;
    match s("op").as_str() {
        "tabs" => cx
            .update(|cx| {
                let ws = win.read(cx).map_err(|_| "La ventana se cerró.".to_string())?;
                let front = ws.front_browser_page(cx);
                let lines: Vec<String> = ws
                    .browser_pages(cx)
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let (title, url) = page_info(p, cx);
                        format!("[{}]{} {title} — {url}", i + 1, if front.as_ref() == Some(p) { " (active)" } else { "" })
                    })
                    .collect();
                Ok(ok_text(if lines.is_empty() { "No hay tabs del navegador abiertos en este proyecto.".into() } else { lines.join("\n") }))
            })
            .map_err(|_| "Fragua se está cerrando.".to_string())?,
        "open" => {
            let url = super::resolve_input(&s("url")).ok_or("url is required")?;
            let new_tab = req.get("new_tab").and_then(|v| v.as_bool()).unwrap_or(true);
            let page = cx
                .update(|cx| {
                    let existing = if new_tab { None } else { pick_page(win, None, cx).ok().map(|(p, _)| p) };
                    match existing {
                        Some(p) => {
                            show(win, &p, cx);
                            p.update(cx, |p, cx| p.navigate(&url, cx));
                            Some(p)
                        }
                        None => win.update(cx, |ws, window, cx| ws.open_browser_tab(Some(url.clone()), None, false, window, cx)).ok().flatten(),
                    }
                })
                .ok()
                .flatten()
                .ok_or("No se pudo abrir el tab.")?;
            wait_loaded(&page, 20, cx).await;
            let (title, url) = cx.update(|cx| page_info(&page, cx)).map_err(|_| "Fragua se está cerrando.".to_string())?;
            Ok(ok_text(format!("Opened in Fragua's browser: {title} — {url}")))
        }
        "close" => {
            let (page, n) = cx.update(|cx| pick_page(win, tab, cx)).map_err(|_| "Fragua se está cerrando.".to_string())??;
            let (title, url) = cx.update(|cx| page_info(&page, cx)).unwrap_or_default();
            cx.update(|cx| win.update(cx, |ws, window, cx| ws.close_browser_page(&page, window, cx)))
                .map_err(|_| "Fragua se está cerrando.".to_string())?
                .map_err(|_| "La ventana se cerró.".to_string())?;
            Ok(ok_text(format!("Closed tab {n}: {title} — {url}")))
        }
        "eval" => {
            let code = s("code");
            if code.trim().is_empty() {
                return Err("code is required".into());
            }
            let (page, _) = cx.update(|cx| pick_page(win, tab, cx)).map_err(|_| "Fragua se está cerrando.".to_string())??;
            eval(&page, &code, cx).await.map(ok_text)
        }
        "screenshot" => {
            let (page, n) = cx.update(|cx| pick_page(win, tab, cx)).map_err(|_| "Fragua se está cerrando.".to_string())??;
            let _ = cx.update(|cx| show(win, &page, cx));
            wait_loaded(&page, 20, cx).await;
            sleep(cx, req.get("wait_ms").and_then(|v| v.as_u64()).unwrap_or(300).min(30_000)).await;
            let path = snapshot(&page, None, "fragua-browser", cx).await?;
            let (title, url) = cx.update(|cx| page_info(&page, cx)).map_err(|_| "Fragua se está cerrando.".to_string())?;
            Ok(json!({"ok": true, "text": format!("Fragua browser tab {n}: {title} — {url}"), "path": path}))
        }
        "pick" => {
            let (page, _) = cx.update(|cx| pick_page(win, tab, cx)).map_err(|_| "Fragua se está cerrando.".to_string())??;
            match run_pick(win, &page, cx).await? {
                Some((raw, shot)) => Ok(json!({"ok": true, "pick": raw, "path": shot})),
                None => Err("The user cancelled the selection (Esc) or didn't pick anything.".into()),
            }
        }
        other => Err(format!("unknown op '{other}'")),
    }
}
