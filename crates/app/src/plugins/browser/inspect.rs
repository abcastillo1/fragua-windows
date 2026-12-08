//! Helpers over the browser tabs of a window, shared by Claude's browser tools (`control.rs`)
//! and the terminal's Inspect button: pick a tab, wait for it, run JS, capture it, and let the
//! user point at an element (the same picker as Brave's).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use gpui::{App, AsyncApp, Entity, WindowHandle};
use serde_json::Value;

use super::page::BrowserPage;
use crate::workspace::Workspace;

static PICK_CANCEL: AtomicBool = AtomicBool::new(false);

pub(crate) async fn sleep(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

pub(crate) fn page_info(page: &Entity<BrowserPage>, cx: &App) -> (String, String) {
    let p = page.read(cx);
    (p.tab_title().to_string(), p.current_url().unwrap_or_default())
}

/// The tab asked for (1-based `tab`), else the one in front, else the last one.
pub(crate) fn pick_page(win: WindowHandle<Workspace>, tab: Option<usize>, cx: &mut App) -> Result<(Entity<BrowserPage>, usize), String> {
    let ws = win.read(cx).map_err(|_| "La ventana de Fragua se cerró.".to_string())?;
    let pages = ws.browser_pages(cx);
    if pages.is_empty() {
        return Err("No hay tabs del navegador abiertos en este proyecto de Fragua: usa browser_open.".into());
    }
    let ix = match tab {
        Some(t) => t.checked_sub(1).filter(|i| *i < pages.len()).ok_or(format!("No existe el tab {t} (hay {}).", pages.len()))?,
        None => ws.front_browser_page(cx).and_then(|f| pages.iter().position(|p| *p == f)).unwrap_or(pages.len() - 1),
    };
    Ok((pages[ix].clone(), ix + 1))
}

/// Brings the page's tab to the front (it has to be on screen to be captured).
pub(crate) fn show(win: WindowHandle<Workspace>, page: &Entity<BrowserPage>, cx: &mut App) {
    let _ = win.update(cx, |ws, window, cx| ws.show_browser_page(page, window, cx));
}

/// Waits until the page stops loading (max `secs`).
pub(crate) async fn wait_loaded(page: &Entity<BrowserPage>, secs: u64, cx: &mut AsyncApp) {
    let start = Instant::now();
    sleep(cx, 300).await;
    while start.elapsed() < Duration::from_secs(secs) {
        if !cx.update(|cx| page.read(cx).is_loading()).unwrap_or(false) {
            return;
        }
        sleep(cx, 200).await;
    }
}

pub(crate) async fn eval(page: &Entity<BrowserPage>, code: &str, cx: &mut AsyncApp) -> Result<String, String> {
    let (tx, rx) = oneshot::channel();
    let code = code.to_string();
    cx.update(|cx| {
        let web = page.update(cx, |p, cx| p.ensure_web(cx));
        web.eval_with(&code, move |r| {
            let _ = tx.send(r);
        });
    })
    .map_err(|_| "Fragua se está cerrando.".to_string())?;
    rx.await.map_err(|_| "La página se cerró.".to_string())?
}

pub(crate) async fn snapshot(page: &Entity<BrowserPage>, rect: Option<(f64, f64, f64, f64)>, prefix: &str, cx: &mut AsyncApp) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join("juan-terminal-shots");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("{prefix}-{ts}.png"));
    let (tx, rx) = oneshot::channel();
    cx.update(|cx| {
        let web = page.update(cx, |p, cx| p.ensure_web(cx));
        web.snapshot(rect, path, move |r| {
            let _ = tx.send(r);
        });
    })
    .map_err(|_| "Fragua se está cerrando.".to_string())?;
    rx.await.map_err(|_| "La página se cerró.".to_string())?
}

/// Let the user click an element in `page` (brought to the front). The page's pick result
/// (JSON) and a capture of the element; None when cancelled (Esc, `cancel_pick`) or timed out.
pub(crate) async fn run_pick(win: WindowHandle<Workspace>, page: &Entity<BrowserPage>, cx: &mut AsyncApp) -> Result<Option<(String, Option<PathBuf>)>, String> {
    PICK_CANCEL.store(false, Ordering::SeqCst);
    cx.update(|cx| {
        show(win, page, cx);
        let _ = win.update(cx, |_, window, cx| {
            window.activate_window();
            // The page takes the mouse and keyboard (Esc cancels).
            if let Some(w) = page.read(cx).web() {
                w.focus();
            }
        });
        cx.activate(true);
    })
    .map_err(|_| "Fragua se está cerrando.".to_string())?;
    wait_loaded(page, 20, cx).await;
    eval(page, &format!("{}; 'ok'", crate::brave::PICK_JS), cx).await?;
    let start = Instant::now();
    let raw = loop {
        sleep(cx, 150).await;
        if PICK_CANCEL.load(Ordering::SeqCst) || start.elapsed() > Duration::from_secs(180) {
            let _ = eval(page, "window.__jtPickCleanup && window.__jtPickCleanup(); delete window.__jtPick; 'ok'", cx).await;
            return Ok(None);
        }
        match eval(page, "window.__jtPick || ''", cx).await {
            Ok(r) if !r.is_empty() && r != "null" => break r,
            Ok(_) => {}
            // The tab was closed or navigated away from.
            Err(_) => return Ok(None),
        }
    };
    let _ = eval(page, "delete window.__jtPick; 'ok'", cx).await;
    let v: Value = serde_json::from_str(&raw).map_err(|e| format!("bad pick result: {e}"))?;
    if v.get("cancelled").and_then(|c| c.as_bool()) == Some(true) {
        return Ok(None);
    }
    let n = |k: &str| v.pointer(&format!("/rect/{k}")).and_then(|x| x.as_f64()).unwrap_or(0.);
    let rect = (n("w") >= 1. && n("h") >= 1.).then(|| (n("x"), n("y"), n("w"), n("h")));
    // The overlay is gone already; give the page a frame to repaint.
    sleep(cx, 120).await;
    let shot = match rect {
        Some(r) => snapshot(page, Some(r), "pick", cx).await.ok(),
        None => None,
    };
    Ok(Some((raw, shot)))
}

/// Stops a running `run_pick` / `pick_for_terminal`.
pub fn cancel_pick() {
    PICK_CANCEL.store(true, Ordering::SeqCst);
}

/// The terminal's Inspect button: pick in the browser tab in front of `win` (else its last one).
pub async fn pick_for_terminal(win: WindowHandle<Workspace>, cx: &mut AsyncApp) -> Result<Option<crate::brave::Pick>, String> {
    let (page, _) = cx
        .update(|cx| pick_page(win, None, cx))
        .map_err(|_| "Fragua se está cerrando.".to_string())?
        .map_err(|_| "Abre una página en el navegador de Fragua (⌘⇧B) para elegir un elemento.".to_string())?;
    let Some((raw, shot)) = run_pick(win, &page, cx).await? else { return Ok(None) };
    let v: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    Ok(Some(crate::brave::Pick { summary: crate::brave::pick_summary(&v, shot.as_deref(), "Fragua's browser"), shot }))
}
