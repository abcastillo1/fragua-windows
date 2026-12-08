//! Local HTTP file server for the video pages: the repo's videos folder at `/`, the engine at `/engine/`. Files go out
//! as they are (what the preview shows is what the render sees), with ranges so media can seek, and a part's
//! `out/soundtrack.wav` is rebuilt from its music.mjs before it is served when it is older than what it is made of.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use super::tools::{Tools, kill_group};

/// Idle time a keep-alive connection is held open.
const IDLE: Duration = Duration::from_secs(20);
/// Longest a music.mjs may run.
const MUSIC_TIMEOUT: Duration = Duration::from_secs(600);

struct Shared {
    root: PathBuf,
    engine: PathBuf,
    tools: Tools,
    stop: AtomicBool,
}

pub struct FileServer {
    port: u16,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl FileServer {
    /// Listens on 127.0.0.1 on a free port: one accepting thread, one thread per connection.
    pub fn start(root: PathBuf, engine: PathBuf, tools: Tools) -> io::Result<FileServer> {
        let root = root.canonicalize()?;
        let engine = engine.canonicalize()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared { root, engine, tools, stop: AtomicBool::new(false) });
        let s = shared.clone();
        let accept = thread::Builder::new().name("video-files".into()).spawn(move || {
            for conn in listener.incoming() {
                if s.stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(conn) = conn else { continue };
                let s = s.clone();
                let _ = thread::Builder::new().name("video-files-conn".into()).spawn(move || serve(&s, conn));
            }
        })?;
        Ok(FileServer { port, shared, accept: Some(accept) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// `http://127.0.0.1:PORT/<rel>`, each segment percent-encoded.
    pub fn url(&self, rel: &str) -> String {
        let (rel, query) = match rel.split_once('?') {
            Some((p, q)) => (p, format!("?{q}")),
            None => (rel, String::new()),
        };
        let path: Vec<String> = rel.split('/').filter(|s| !s.is_empty()).map(encode).collect();
        format!("http://127.0.0.1:{}/{}{}", self.port, path.join("/"), query)
    }
}

impl Drop for FileServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // wake the accepting thread up
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_secs(1));
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
    }
}

fn encode(seg: &str) -> String {
    let mut out = String::new();
    for b in seg.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The file a URL path names: /engine/… in the engine, the rest in the root; None when it would leave them.
fn resolve(s: &Shared, target: &str) -> Option<PathBuf> {
    let path = decode(target.split(['?', '#']).next()?)?;
    let mut segs: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segs.pop()?;
            }
            _ if seg.contains(['\\', '\0']) => return None,
            _ => segs.push(seg),
        }
    }
    let (base, rest) = match segs.split_first() {
        Some((&"engine", rest)) => (&s.engine, rest),
        _ => (&s.root, &segs[..]),
    };
    let file = rest.iter().fold(base.clone(), |p, seg| p.join(seg));
    (file.starts_with(base) && file.components().all(|c| !matches!(c, Component::ParentDir))).then_some(file)
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("html") => "text/html; charset=utf-8",
        Some("mjs" | "js") => "text/javascript",
        Some("webp") => "image/webp",
        Some("png") => "image/png",
        Some("wav") => "audio/wav",
        Some("css") => "text/css",
        Some("json") => "application/json",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("mp3") => "audio/mpeg",
        Some("m4a") => "audio/mp4",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("md" | "txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// One connection: requests in a row (keep-alive) until the client closes, goes idle or the server stops.
fn serve(s: &Shared, conn: TcpStream) {
    let _ = conn.set_read_timeout(Some(IDLE));
    let _ = conn.set_write_timeout(Some(Duration::from_secs(60)));
    let Ok(mut out) = conn.try_clone() else { return };
    let mut rd = BufReader::new(conn);
    while !s.stop.load(Ordering::SeqCst) {
        let Some(req) = read_request(&mut rd) else { break };
        match respond(s, &req, &mut out) {
            Ok(true) => {}
            _ => break,
        }
    }
    let _ = out.shutdown(Shutdown::Both);
}

struct Request {
    method: String,
    target: String,
    range: Option<String>,
    keep_alive: bool,
}

fn read_request(rd: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    let mut total = 0;
    let mut first = String::new();
    let (mut range, mut conn, mut body) = (None, None, 0u64);
    loop {
        line.clear();
        let n = rd.by_ref().take(16 * 1024).read_line(&mut line).ok()?;
        total += n;
        if n == 0 || total > 64 * 1024 {
            return None;
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if first.is_empty() {
            if l.is_empty() {
                continue; // stray CRLF between requests
            }
            first = l.to_string();
            continue;
        }
        if l.is_empty() {
            break;
        }
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "range" => range = Some(v.to_string()),
            "connection" => conn = Some(v.to_ascii_lowercase()),
            "content-length" => body = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    if body > 0 {
        io::copy(&mut rd.by_ref().take(body), &mut io::sink()).ok()?;
    }
    let mut parts = first.split_whitespace();
    let (method, target, version) = (parts.next()?.to_string(), parts.next()?.to_string(), parts.next().unwrap_or("HTTP/1.0"));
    let keep_alive = match conn.as_deref() {
        Some(c) if c.contains("close") => false,
        Some(c) if c.contains("keep-alive") => true,
        _ => version == "HTTP/1.1",
    };
    Some(Request { method, target, range, keep_alive })
}

/// Answers one request; Ok(true) = the connection can take another.
fn respond(s: &Shared, req: &Request, out: &mut TcpStream) -> io::Result<bool> {
    let head = req.method == "HEAD";
    if req.method != "GET" && !head {
        status(out, "405 Method Not Allowed", req.keep_alive)?;
        return Ok(req.keep_alive);
    }
    let file = resolve(s, &req.target);
    // built before the check: the first time there is no wav yet
    if let Some(dir) = file.as_deref().filter(|f| f.ends_with("out/soundtrack.wav")).and_then(Path::parent).and_then(Path::parent)
        && let Err(e) = soundtrack(&s.root, &s.engine, &s.tools, dir, None)
    {
        eprintln!("video-files: music of {}: {e}", dir.display());
    }
    let Some(file) = file.filter(|f| f.is_file()) else {
        status(out, "404 Not Found", req.keep_alive)?;
        return Ok(req.keep_alive);
    };
    let Ok(mut f) = File::open(&file) else {
        status(out, "404 Not Found", req.keep_alive)?;
        return Ok(req.keep_alive);
    };
    let size = f.metadata()?.len();
    let ty = content_type(&file);
    let conn = if req.keep_alive { "keep-alive" } else { "close" };
    let common = format!("Content-Type: {ty}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: {conn}\r\n");
    let (start, len) = match req.range.as_deref().and_then(|r| parse_range(r, size)) {
        Some(Some((a, b))) => {
            out.write_all(format!("HTTP/1.1 206 Partial Content\r\n{common}Content-Range: bytes {a}-{b}/{size}\r\nContent-Length: {}\r\n\r\n", b - a + 1).as_bytes())?;
            (a, b - a + 1)
        }
        Some(None) => {
            out.write_all(format!("HTTP/1.1 416 Range Not Satisfiable\r\n{common}Content-Range: bytes */{size}\r\nContent-Length: 0\r\n\r\n").as_bytes())?;
            return Ok(req.keep_alive);
        }
        _ => {
            out.write_all(format!("HTTP/1.1 200 OK\r\n{common}Content-Length: {size}\r\n\r\n").as_bytes())?;
            (0, size)
        }
    };
    if !head && len > 0 {
        if start > 0 {
            io::Seek::seek(&mut f, io::SeekFrom::Start(start))?;
        }
        let sent = io::copy(&mut f.take(len), out)?;
        if sent < len {
            return Ok(false); // the file shrank: the length we promised is wrong
        }
    }
    out.flush()?;
    Ok(req.keep_alive)
}

fn status(out: &mut TcpStream, line: &str, keep_alive: bool) -> io::Result<()> {
    let conn = if keep_alive { "keep-alive" } else { "close" };
    out.write_all(format!("HTTP/1.1 {line}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: {conn}\r\n\r\n").as_bytes())
}

/// `bytes=a-b`, `bytes=a-`, `bytes=-n` (first range only) → Some(inclusive (start, end)), Some(None) when it cannot be
/// satisfied; None = a header we ignore (the whole file goes out).
fn parse_range(r: &str, size: u64) -> Option<Option<(u64, u64)>> {
    let spec = r.trim().strip_prefix("bytes=")?.split(',').next()?.trim();
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        return Some((n > 0 && size > 0).then(|| (size.saturating_sub(n), size - 1)));
    }
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() { size.saturating_sub(1) } else { b.parse::<u64>().ok()?.min(size.saturating_sub(1)) };
    Some((size > 0 && start <= end).then_some((start, end)))
}

// ── soundtrack ───────────────────────────────────────────────────────────────────────────────────────────────

/// Dirs whose music.mjs is running now (one build at a time per dir; the others wait for it).
static BUILDING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static BUILT: Condvar = Condvar::new();

fn mtime(p: &Path) -> SystemTime {
    std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Whether `<dir>/out/soundtrack.wav` is older than anything it is made of.
fn stale(root: &Path, engine: &Path, dir: &Path) -> bool {
    let mut deps = vec![dir.join("music.mjs"), dir.join("timeline.mjs"), engine.join("sound.mjs"), root.join("shared/sound.mjs")];
    for a in [dir.join("audio"), dir.join("../audio")] {
        if a.is_dir() {
            deps.extend(std::fs::read_dir(&a).into_iter().flatten().flatten().map(|e| e.path()));
        }
    }
    let newest = deps.iter().map(|d| mtime(d)).max().unwrap_or(SystemTime::UNIX_EPOCH);
    mtime(&dir.join("out/soundtrack.wav")) < newest
}

/// Rebuilds `<dir>/out/soundtrack.wav` with `node --import <engine>/hook.mjs <dir>/music.mjs` (cwd = root) when it
/// is stale. Nothing to do without a music.mjs. Err carries node's output when it fails.
pub fn build_soundtrack(root: &Path, engine: &Path, tools: &Tools, dir: &Path) -> Result<(), String> {
    soundtrack(root, engine, tools, dir, None)
}

/// [`build_soundtrack`] that gives up (and kills node) when `cancel` turns on.
pub(crate) fn soundtrack(root: &Path, engine: &Path, tools: &Tools, dir: &Path, cancel: Option<&AtomicBool>) -> Result<(), String> {
    let music = dir.join("music.mjs");
    if !music.is_file() {
        return Ok(());
    }
    let dir = dir.canonicalize().map_err(|e| e.to_string())?;
    let cancelled = || cancel.is_some_and(|c| c.load(Ordering::SeqCst));
    {
        let mut busy = BUILDING.lock().map_err(|e| e.to_string())?;
        while busy.contains(&dir) {
            if cancelled() {
                return Err("detenido".into());
            }
            busy = BUILT.wait_timeout(busy, Duration::from_millis(200)).map_err(|e| e.to_string())?.0;
        }
        if !stale(root, engine, &dir) {
            return Ok(());
        }
        busy.push(dir.clone());
    }
    let res = run_music(root, engine, tools, &dir, cancel);
    if let Ok(mut busy) = BUILDING.lock() {
        busy.retain(|d| d != &dir);
    }
    BUILT.notify_all();
    res
}

fn run_music(root: &Path, engine: &Path, tools: &Tools, dir: &Path, cancel: Option<&AtomicBool>) -> Result<(), String> {
    let mut cmd = Command::new(&tools.node);
    cmd.arg("--import").arg(engine.join("hook.mjs")).arg(dir.join("music.mjs")).current_dir(root);
    cmd.env("PATH", tools.path_env()).env("FORCE_COLOR", "0").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", tools.node.display()))?;
    let drain = |r: Option<Box<dyn Read + Send>>| {
        thread::Builder::new().name("video-music-out".into()).spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = drain(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>)).map_err(|e| e.to_string())?;
    let err = drain(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>)).map_err(|e| e.to_string())?;
    let t0 = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) => break Err("detenido".to_string()),
            Ok(None) if t0.elapsed() > MUSIC_TIMEOUT => break Err("music.mjs tardó demasiado".to_string()),
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => break Err(e.to_string()),
        }
    };
    if status.is_err() {
        kill_group(child.id());
        let _ = child.wait();
    }
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    let st = status?;
    if st.success() {
        return Ok(());
    }
    let msg = if err.trim().is_empty() { out } else { err };
    Err(format!("music.mjs terminó con error ({st}): {}", msg.trim()))
}
