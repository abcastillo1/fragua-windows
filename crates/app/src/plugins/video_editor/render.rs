//! Renders a part frame by frame in headless Chromium (the page with `?render`, moved with `window.__seek(t)`) and
//! muxes it with its soundtrack in ffmpeg, or takes stills of it. Same steps and ffmpeg arguments as the studio's
//! engine/render.mjs.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::cdp::{Browser, Page};
use super::server::{FileServer, soundtrack};
use super::tools::Tools;

pub struct Part {
    /// Absolute folder of the video (or part).
    pub dir: PathBuf,
    /// Its page, e.g. "index.html".
    pub page: String,
    /// The mp4 it renders to, e.g. "attempts.mp4".
    pub name: String,
    pub size: (u32, u32),
    pub fps: f64,
    pub duration: f64,
}

pub struct Ctx<'a> {
    pub server: &'a FileServer,
    pub root: &'a Path,
    pub engine: &'a Path,
    pub tools: &'a Tools,
    pub cancel: &'a AtomicBool,
}

const STOPPED: &str = "detenido";
/// Wait for `window.__ready`.
const READY: Duration = Duration::from_secs(30);

impl Ctx<'_> {
    fn check(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::SeqCst) { Err(STOPPED.into()) } else { Ok(()) }
    }
}

/// Chromium with the part's page loaded in render mode and ready.
fn open(ctx: &Ctx, part: &Part) -> Result<(Browser, Page), String> {
    let chrome = ctx.tools.chrome.as_deref().ok_or("no encontré Chromium (instala el de Playwright o define CHROME_PATH)")?;
    let rel = relative(ctx.root, &part.dir).ok_or_else(|| format!("{} no está dentro de {}", part.dir.display(), ctx.root.display()))?;
    let url = format!("{}?render", ctx.server.url(&format!("{rel}/{}", part.page)));
    ctx.check()?;
    let browser = Browser::launch(chrome)?;
    let page = browser.new_page(part.size.0, part.size.1)?;
    ctx.check()?;
    page.navigate(&url)?;
    let t0 = Instant::now();
    while page.eval("!!window.__ready")? != serde_json::Value::Bool(true) {
        ctx.check()?;
        if t0.elapsed() > READY {
            let errs = page.errors();
            let errs = if errs.is_empty() { String::new() } else { format!(": {}", errs.join("; ")) };
            return Err(format!("la página no quedó lista en {} s (window.__ready){errs}", READY.as_secs()));
        }
        thread::sleep(Duration::from_millis(50));
    }
    page.eval("Promise.resolve(window.__ready).then(() => true)")?;
    Ok((browser, page))
}

/// `dir` relative to `root` with '/' separators (both canonicalized when the plain prefix does not match).
fn relative(root: &Path, dir: &Path) -> Option<String> {
    let rel = match dir.strip_prefix(root) {
        Ok(r) => r.to_path_buf(),
        Err(_) => dir.canonicalize().ok()?.strip_prefix(root.canonicalize().ok()?).ok()?.to_path_buf(),
    };
    Some(rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"))
}

/// Moves the page to `t` seconds.
fn seek(page: &Page, t: f64) -> Result<(), String> {
    page.eval(&format!("window.__seek({t})")).map(|_| ())
}

/// JS `t.toFixed(2)`: a tie (x.xx5 exactly) rounds up, where Rust's formatting rounds to even.
fn to_fixed2(t: f64) -> String {
    let s = format!("{t:.2}");
    let tie = format!("{t:.3}").ends_with('5') && format!("{t:.30}").trim_end_matches('0').len() == format!("{t:.3}").len();
    if tie { format!("{:.2}", t + 0.001) } else { s }
}

/// PNG frames of `part` at `times` in `into` (created): `<t>.png` with two decimals, or `001.png`… in order when
/// `numbered`. One Chromium for all of them.
pub fn stills(ctx: &Ctx, part: &Part, times: &[f64], into: &Path, numbered: bool) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(into).map_err(|e| format!("{}: {e}", into.display()))?;
    let (_browser, page) = open(ctx, part)?;
    let mut out = Vec::new();
    for (i, &t) in times.iter().filter(|t| t.is_finite()).enumerate() {
        ctx.check()?;
        seek(&page, t)?;
        let png = page.screenshot_png()?;
        let name = if numbered { format!("{:03}", i + 1) } else { to_fixed2(t) };
        let file = into.join(format!("{name}.png"));
        std::fs::write(&file, png).map_err(|e| format!("{}: {e}", file.display()))?;
        out.push(file);
    }
    Ok(out)
}

/// ffmpeg reading JPEG frames on stdin, its stderr collected on the side.
struct Encoder {
    child: Child,
    stdin: Option<ChildStdin>,
    err: Option<thread::JoinHandle<String>>,
}

impl Encoder {
    fn start(tools: &Tools, fps: f64, wav: Option<&Path>, file: &Path) -> Result<Encoder, String> {
        let mut cmd = Command::new(&tools.ffmpeg);
        cmd.args(["-y", "-v", "error", "-f", "image2pipe", "-framerate", &fps.to_string(), "-c:v", "mjpeg", "-i", "-"]);
        if let Some(wav) = wav {
            cmd.arg("-i").arg(wav);
        }
        cmd.args(["-c:v", "libx264", "-preset", "slow", "-crf", "14", "-pix_fmt", "yuv420p", "-tune", "film"]);
        if wav.is_some() {
            cmd.args(["-c:a", "aac", "-b:a", "256k", "-shortest"]);
        }
        // -f mp4: the file being written has no .mp4 extension (it is renamed when done)
        cmd.args(["-movflags", "+faststart", "-f", "mp4"]).arg(file);
        cmd.env("PATH", tools.path_env()).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", tools.ffmpeg.display()))?;
        let stdin = child.stdin.take();
        let stderr = child.stderr.take();
        let err = thread::Builder::new()
            .name("video-ffmpeg-err".into())
            .spawn(move || {
                let mut s = String::new();
                if let Some(mut e) = stderr {
                    let _ = e.read_to_string(&mut s);
                }
                s
            })
            .map_err(|e| e.to_string());
        let mut enc = Encoder { child, stdin, err: None };
        enc.err = Some(err?);
        Ok(enc)
    }

    fn stderr(&mut self) -> String {
        self.err.take().and_then(|h| h.join().ok()).unwrap_or_default().trim().to_string()
    }

    /// Closes stdin and waits for ffmpeg to finish the file.
    fn finish(&mut self, cancel: &AtomicBool) -> Result<(), String> {
        drop(self.stdin.take());
        let st = loop {
            match self.child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if cancel.load(Ordering::SeqCst) => return Err(STOPPED.into()),
                Ok(None) => thread::sleep(Duration::from_millis(30)),
                Err(e) => return Err(e.to_string()),
            }
        };
        if st.success() { Ok(()) } else { Err(format!("ffmpeg terminó con error ({st}): {}", self.stderr())) }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// Renders `part` to `<dir>/<name>` (the one before is kept as `<name>-prev.mp4`). Rebuilds the soundtrack first
/// (music.mjs); without one it renders silent. `progress(i, total)` about once a second of video and at the end.
pub fn render(ctx: &Ctx, part: &Part, progress: &mut dyn FnMut(u32, u32), log: &mut dyn FnMut(&str)) -> Result<PathBuf, String> {
    if !(part.fps.is_finite() && part.fps > 0.0 && part.duration.is_finite() && part.duration > 0.0) {
        return Err(format!("fps ({}) o duración ({}) inválidos", part.fps, part.duration));
    }
    if part.dir.join("music.mjs").is_file() {
        match soundtrack(ctx.root, ctx.engine, ctx.tools, &part.dir, Some(ctx.cancel)) {
            Err(e) if e == STOPPED => return Err(e),
            Err(e) => log(&format!("música: {e}")),
            Ok(()) => {}
        }
    }
    let wav = part.dir.join("out/soundtrack.wav");
    let wav = wav.is_file().then_some(wav);
    if wav.is_none() {
        log("sin out/soundtrack.wav: el video sale sin audio");
    }
    let (_browser, page) = open(ctx, part)?;
    for e in page.errors() {
        log(&e);
    }

    let file = part.dir.join(&part.name);
    let stem = part.name.strip_suffix(".mp4").unwrap_or(&part.name);
    let tmp = part.dir.join(format!(".{stem}.rendering"));
    let res = encode(ctx, part, &page, wav.as_deref(), &tmp, progress, log);
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // the new file is complete: the old one becomes -prev, then the new one takes its name
    let prev = part.dir.join(format!("{stem}-prev.mp4"));
    if file.exists() {
        std::fs::rename(&file, &prev).map_err(|e| format!("{}: {e}", prev.display()))?;
    }
    if let Err(e) = std::fs::rename(&tmp, &file) {
        if prev.exists() && !file.exists() {
            let _ = std::fs::rename(&prev, &file);
        }
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", file.display()));
    }
    Ok(file)
}

fn encode(ctx: &Ctx, part: &Part, page: &Page, wav: Option<&Path>, tmp: &Path, progress: &mut dyn FnMut(u32, u32), log: &mut dyn FnMut(&str)) -> Result<(), String> {
    let mut ff = Encoder::start(ctx.tools, part.fps, wav, tmp)?;
    let total = (part.duration * part.fps).round() as u32;
    let every = (part.fps.round() as u32).max(1);
    for i in 0..total {
        ctx.check()?;
        seek(page, i as f64 / part.fps)?;
        let jpeg = page.screenshot_jpeg(95)?;
        let Some(stdin) = ff.stdin.as_mut() else { return Err("ffmpeg sin entrada".into()) };
        if let Err(e) = stdin.write_all(&jpeg) {
            drop(ff.stdin.take());
            let _ = ff.child.wait();
            let msg = ff.stderr();
            return Err(format!("ffmpeg se cerró ({e}){}", if msg.is_empty() { String::new() } else { format!(": {msg}") }));
        }
        if i % every == 0 {
            progress(i, total);
            for e in page.errors() {
                log(&e);
            }
        }
    }
    ff.finish(ctx.cancel)?;
    for e in page.errors() {
        log(&e);
    }
    progress(total, total);
    Ok(())
}
