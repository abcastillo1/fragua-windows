//! Headless Chromium driven over the DevTools Protocol: a minimal WebSocket client (RFC 6455) on a TcpStream, a
//! reader thread that routes replies by id and keeps the events we need, and the few calls the render makes.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::tools::kill_group;

/// Default wait for a reply.
const CALL: Duration = Duration::from_secs(30);
/// Wait for Chromium to print its DevTools address.
const LAUNCH: Duration = Duration::from_secs(20);

// ── WebSocket ────────────────────────────────────────────────────────────────────────────────────────────────

fn random_u64() -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { B64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

pub fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for &b in s.as_bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return Err(format!("base64 inválido ({b:#x})")),
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

/// Writes one client frame (always masked).
fn write_frame(w: &mut impl Write, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut buf = Vec::with_capacity(payload.len() + 14);
    buf.push(0x80 | opcode);
    match payload.len() {
        n if n < 126 => buf.push(0x80 | n as u8),
        n if n <= 0xffff => {
            buf.push(0x80 | 126);
            buf.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            buf.push(0x80 | 127);
            buf.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    let mask = (random_u64() as u32).to_be_bytes();
    buf.extend_from_slice(&mask);
    buf.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    w.write_all(&buf)?;
    w.flush()
}

/// Reads one frame: (fin, opcode, payload).
fn read_frame(r: &mut impl Read) -> io::Result<(bool, u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    r.read_exact(&mut h)?;
    let (fin, opcode, masked) = (h[0] & 0x80 != 0, h[0] & 0x0f, h[1] & 0x80 != 0);
    let len = match h[1] & 0x7f {
        126 => {
            let mut b = [0u8; 2];
            r.read_exact(&mut b)?;
            u16::from_be_bytes(b) as u64
        }
        127 => {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            u64::from_be_bytes(b)
        }
        n => n as u64,
    };
    if len > 1 << 30 {
        return Err(io::Error::other("frame too large"));
    }
    let mut mask = [0u8; 4];
    if masked {
        r.read_exact(&mut mask)?;
    }
    let mut payload = vec![0u8; len as usize];
    r.read_exact(&mut payload)?;
    if masked {
        payload.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
    }
    Ok((fin, opcode, payload))
}

/// Opens `ws://host:port/path`: the reader (positioned after the handshake) and the writer.
fn ws_connect(url: &str) -> Result<(BufReader<TcpStream>, TcpStream), String> {
    let rest = url.strip_prefix("ws://").ok_or_else(|| format!("url de DevTools inesperada: {url}"))?;
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    let addr = host.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("sin dirección")?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("DevTools: {e}"))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(CALL));
    let key = base64_encode(&[random_u64().to_le_bytes(), random_u64().to_le_bytes()].concat());
    let mut w = stream.try_clone().map_err(|e| e.to_string())?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    w.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| format!("DevTools: {e}"))?;
    if !line.split_whitespace().nth(1).is_some_and(|c| c == "101") {
        return Err(format!("DevTools rechazó la conexión: {}", line.trim()));
    }
    loop {
        line.clear();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("DevTools cerró la conexión".into());
        }
        if line.trim().is_empty() {
            break;
        }
    }
    let _ = r.get_ref().set_read_timeout(None);
    Ok((r, w))
}

// ── connection ───────────────────────────────────────────────────────────────────────────────────────────────

/// What a page session collected from events.
#[derive(Default)]
struct Session {
    loads: u64,
    errors: Vec<String>,
    crashed: bool,
}

struct Conn {
    writer: Mutex<TcpStream>,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Result<Value, String>>>>,
    sessions: Mutex<HashMap<String, Session>>,
    changed: Condvar,
    closed: AtomicBool,
}

impl Conn {
    fn start(url: &str) -> Result<Arc<Conn>, String> {
        let (mut rd, writer) = ws_connect(url)?;
        let conn = Arc::new(Conn {
            writer: Mutex::new(writer),
            next: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            changed: Condvar::new(),
            closed: AtomicBool::new(false),
        });
        let c = conn.clone();
        thread::Builder::new()
            .name("video-cdp".into())
            .spawn(move || {
                let mut msg: Vec<u8> = Vec::new();
                loop {
                    let Ok((fin, op, data)) = read_frame(&mut rd) else { break };
                    match op {
                        0x0..=0x2 => {
                            msg.extend_from_slice(&data);
                            if fin {
                                c.dispatch(&msg);
                                msg.clear();
                            }
                        }
                        0x8 => {
                            if let Ok(mut w) = c.writer.lock() {
                                let _ = write_frame(&mut *w, 0x8, &data[..data.len().min(2)]);
                            }
                            break;
                        }
                        0x9 => {
                            if let Ok(mut w) = c.writer.lock() {
                                let _ = write_frame(&mut *w, 0xA, &data);
                            }
                        }
                        _ => {}
                    }
                }
                c.close();
            })
            .map_err(|e| e.to_string())?;
        Ok(conn)
    }

    /// Marks the connection dead: every waiting call fails now instead of at its timeout.
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(w) = self.writer.lock() {
            let _ = w.shutdown(Shutdown::Both);
        }
        if let Ok(mut p) = self.pending.lock() {
            p.clear();
        }
        self.changed.notify_all();
    }

    fn dispatch(&self, raw: &[u8]) {
        let Ok(v) = serde_json::from_slice::<Value>(raw) else { return };
        if let Some(id) = v.get("id").and_then(Value::as_u64) {
            let tx = self.pending.lock().ok().and_then(|mut p| p.remove(&id));
            if let Some(tx) = tx {
                let res = match v.get("error") {
                    Some(e) => Err(e.get("message").and_then(Value::as_str).unwrap_or("error de DevTools").to_string()),
                    None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = tx.send(res);
            }
            return;
        }
        let (Some(method), Some(sid)) = (v.get("method").and_then(Value::as_str), v.get("sessionId").and_then(Value::as_str)) else { return };
        let p = &v["params"];
        let Ok(mut sessions) = self.sessions.lock() else { return };
        let Some(s) = sessions.get_mut(sid) else { return };
        match method {
            "Page.loadEventFired" => s.loads += 1,
            "Inspector.targetCrashed" => s.crashed = true,
            "Runtime.exceptionThrown" => {
                let d = &p["exceptionDetails"];
                let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("excepción");
                s.errors.push(format!("page: {text}"));
            }
            "Runtime.consoleAPICalled" if p["type"] == "error" => {
                let args: Vec<String> = p["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| match &a["value"] {
                        Value::String(s) => s.clone(),
                        Value::Null => a["description"].as_str().unwrap_or("").to_string(),
                        v => v.to_string(),
                    })
                    .collect();
                let text = args.join(" ");
                if !text.contains("Failed to load resource") {
                    s.errors.push(format!("console: {text}"));
                }
            }
            "Network.responseReceived" => {
                let r = &p["response"];
                let (status, url) = (r["status"].as_f64().unwrap_or(0.0), r["url"].as_str().unwrap_or(""));
                if status >= 400.0 && !url.ends_with("/favicon.ico") {
                    s.errors.push(format!("{status} {url}"));
                }
            }
            _ => return,
        }
        drop(sessions);
        self.changed.notify_all();
    }

    fn call(&self, session: Option<&str>, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        if self.closed.load(Ordering::SeqCst) {
            return Err("Chromium se cerró".into());
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        self.pending.lock().map_err(|e| e.to_string())?.insert(id, tx);
        if self.closed.load(Ordering::SeqCst) {
            // closed between the check and the insert: close() may have missed this one
            self.pending.lock().map_err(|e| e.to_string())?.remove(&id);
            return Err("Chromium se cerró".into());
        }
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let sent = self.writer.lock().map_err(|e| e.to_string()).and_then(|mut w| write_frame(&mut *w, 0x1, msg.to_string().as_bytes()).map_err(|e| e.to_string()));
        if let Err(e) = sent {
            self.pending.lock().map_err(|e| e.to_string())?.remove(&id);
            return Err(format!("{method}: {e}"));
        }
        match rx.recv_timeout(timeout) {
            Ok(r) => r.map_err(|e| format!("{method}: {e}")),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.pending.lock().map_err(|e| e.to_string())?.remove(&id);
                Err(format!("{method}: sin respuesta en {} s", timeout.as_secs()))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(format!("{method}: Chromium se cerró")),
        }
    }
}

// ── browser ──────────────────────────────────────────────────────────────────────────────────────────────────

pub struct Browser {
    conn: Arc<Conn>,
    _proc: Proc,
}

impl Browser {
    /// Starts Chromium headless in its own process group with a throwaway profile and connects to it.
    pub fn launch(chrome: &Path) -> Result<Browser, String> {
        static N: AtomicU64 = AtomicU64::new(0);
        let profile = std::env::temp_dir().join(format!("fragua-chrome-{}-{}-{}", std::process::id(), random_u64() & 0xffff_ffff, N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
        // chrome-headless-shell is headless only (the flag is accepted either way); a full Chrome needs the new mode.
        let shell = chrome.file_name().is_some_and(|n| n.to_string_lossy().contains("headless-shell"));
        let mut cmd = Command::new(chrome);
        cmd.arg(if shell { "--headless" } else { "--headless=new" })
            .arg("--remote-debugging-port=0")
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--force-color-profile=srgb",
                "--hide-scrollbars",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-background-timer-throttling",
                "--disable-renderer-backgrounding",
                "--disable-backgrounding-occluded-windows",
                "--disable-extensions",
                "--disable-component-update",
                "--disable-sync",
                "--mute-audio",
                "--password-store=basic",
                "--use-mock-keychain",
                "about:blank",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&profile);
                return Err(format!("{}: {e}", chrome.display()));
            }
        };
        let stderr = child.stderr.take();
        let proc = Proc { child, profile };
        // stderr: hand over the DevTools address, keep the last lines for errors, and keep draining it after
        let (tx, rx) = mpsc::channel::<Result<String, String>>();
        let spawned = thread::Builder::new().name("video-chrome-err".into()).spawn(move || {
            let Some(err) = stderr else { return };
            let mut tail: Vec<String> = Vec::new();
            let mut tx = Some(tx);
            for line in BufReader::new(err).lines() {
                let Ok(line) = line else { break };
                if let Some(t) = tx.as_ref()
                    && let Some(i) = line.find("ws://")
                    && line.contains("DevTools listening")
                {
                    let _ = t.send(Ok(line[i..].trim().to_string()));
                    tx = None;
                } else if tx.is_some() {
                    tail.push(line);
                    if tail.len() > 20 {
                        tail.remove(0);
                    }
                }
            }
            if let Some(t) = tx {
                let _ = t.send(Err(tail.join("\n")));
            }
        });
        spawned.map_err(|e| e.to_string())?;
        let url = match rx.recv_timeout(LAUNCH) {
            Ok(Ok(u)) => u,
            Ok(Err(tail)) => return Err(format!("Chromium no arrancó: {}", tail.trim())),
            Err(_) => return Err("Chromium no arrancó a tiempo".into()),
        };
        Ok(Browser { conn: Conn::start(&url)?, _proc: proc })
    }

    /// A new tab of `w`×`h` css px at scale 1, with the domains the render listens to enabled.
    pub fn new_page(&self, w: u32, h: u32) -> Result<Page, String> {
        let t = self.conn.call(None, "Target.createTarget", json!({ "url": "about:blank" }), CALL)?;
        let target = t["targetId"].as_str().ok_or("Target.createTarget sin targetId")?.to_string();
        let a = self.conn.call(None, "Target.attachToTarget", json!({ "targetId": target, "flatten": true }), CALL)?;
        let session = a["sessionId"].as_str().ok_or("Target.attachToTarget sin sessionId")?.to_string();
        self.conn.sessions.lock().map_err(|e| e.to_string())?.insert(session.clone(), Session::default());
        let page = Page { conn: self.conn.clone(), session };
        for m in ["Page.enable", "Runtime.enable", "Network.enable", "Inspector.enable"] {
            page.call(m, json!({}), CALL)?;
        }
        page.call("Emulation.setDeviceMetricsOverride", json!({ "width": w, "height": h, "deviceScaleFactor": 1, "mobile": false }), CALL)?;
        Ok(page)
    }
}

/// The Chromium process group and its profile: killed and deleted on drop.
struct Proc {
    child: Child,
    profile: PathBuf,
}

impl Drop for Proc {
    fn drop(&mut self) {
        kill_group(self.child.id());
        let _ = self.child.kill();
        let _ = self.child.wait();
        // helpers may still be letting go of the profile for a moment
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.profile).is_ok() || !self.profile.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.conn.close();
    }
}

// ── page ─────────────────────────────────────────────────────────────────────────────────────────────────────

pub struct Page {
    conn: Arc<Conn>,
    session: String,
}

impl Page {
    fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        if self.conn.sessions.lock().map_err(|e| e.to_string())?.get(&self.session).is_some_and(|s| s.crashed) {
            return Err("la página de Chromium se cayó".into());
        }
        self.conn.call(Some(&self.session), method, params, timeout)
    }

    /// Goes to `url` and waits for its load event (30 s).
    pub fn navigate(&self, url: &str) -> Result<(), String> {
        let before = self.conn.sessions.lock().map_err(|e| e.to_string())?.get(&self.session).map_or(0, |s| s.loads);
        let r = self.call("Page.navigate", json!({ "url": url }), CALL)?;
        if let Some(e) = r["errorText"].as_str() {
            return Err(format!("no abrió {url}: {e}"));
        }
        let deadline = Instant::now() + CALL;
        let mut sessions = self.conn.sessions.lock().map_err(|e| e.to_string())?;
        loop {
            let s = sessions.get(&self.session).ok_or("sesión perdida")?;
            if s.loads > before {
                return Ok(());
            }
            if s.crashed || self.conn.closed.load(Ordering::SeqCst) {
                return Err("Chromium se cerró mientras cargaba la página".into());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("{url} no terminó de cargar en {} s", CALL.as_secs()));
            }
            sessions = self.conn.changed.wait_timeout(sessions, left.min(Duration::from_millis(250))).map_err(|e| e.to_string())?.0;
        }
    }

    /// Evaluates `expr` (awaiting a promise) and returns its value as JSON; a thrown exception is the Err.
    pub fn eval(&self, expr: &str) -> Result<Value, String> {
        let r = self.call("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }), CALL)?;
        if let Some(d) = r.get("exceptionDetails") {
            let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("excepción");
            return Err(text.to_string());
        }
        Ok(r["result"].get("value").cloned().unwrap_or(Value::Null))
    }

    pub fn screenshot_png(&self) -> Result<Vec<u8>, String> {
        self.shot(json!({ "format": "png" }))
    }

    pub fn screenshot_jpeg(&self, quality: u8) -> Result<Vec<u8>, String> {
        self.shot(json!({ "format": "jpeg", "quality": quality.min(100) }))
    }

    fn shot(&self, params: Value) -> Result<Vec<u8>, String> {
        let r = self.call("Page.captureScreenshot", params, CALL)?;
        base64_decode(r["data"].as_str().ok_or("captura vacía")?)
    }

    /// Page errors since the last call (uncaught exceptions, console.error, HTTP >= 400 but the favicon).
    pub fn errors(&self) -> Vec<String> {
        self.conn.sessions.lock().ok().and_then(|mut s| s.get_mut(&self.session).map(|s| std::mem::take(&mut s.errors))).unwrap_or_default()
    }
}
