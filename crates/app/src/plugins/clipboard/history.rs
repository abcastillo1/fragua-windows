//! Clipboard history: watches the general pasteboard (its change count, polled twice a
//! second on the main thread: one integer read, no copying) and keeps what was copied, newest
//! first, in `<state>/clipboard.json`: text (classified as plain text, link or color), images
//! (saved as PNG under `<state>/clipboard-assets/`) and Finder files (their paths). Copies that
//! password managers mark as concealed or transient are skipped. Favorites are never pruned.

#![allow(unexpected_cfgs)] // objc 0.2 macros
// Elsewhere the pasteboard reader and the shelf (its main consumer) are stubs for now.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, AppContext, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::plugins::{self, CLIPBOARD};

/// Longest text kept (bigger copies are skipped: logs, whole files).
const MAX_TEXT: usize = 200_000;
/// Biggest image kept (PNG bytes).
const MAX_IMAGE: usize = 40 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Text,
    Link,
    Color,
    Image,
    File,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Clip {
    /// Content hash: identifies the entry (dedup, favorite, delete).
    #[serde(default)]
    pub id: String,
    /// The text; for files their paths (one per line); for images a label.
    pub text: String,
    /// Unix seconds of the last copy.
    pub at: i64,
    /// App in front when it was copied.
    #[serde(default)]
    pub app: String,
    /// That app's bundle (for its icon).
    #[serde(default)]
    pub app_path: String,
    /// Favorite (never pruned, listed first).
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub kind: Kind,
    /// Image: the saved PNG. File: the copied files.
    #[serde(default)]
    pub files: Vec<String>,
    /// Image size in pixels.
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// Image / file size in bytes.
    #[serde(default)]
    pub bytes: u64,
}

impl Clip {
    /// Image or files: something that can be dragged out as a file.
    pub fn is_asset(&self) -> bool {
        matches!(self.kind, Kind::Image | Kind::File) && !self.files.is_empty()
    }

    /// First file (the PNG of an image).
    pub fn path(&self) -> Option<&Path> {
        self.files.first().map(Path::new)
    }

    /// A file that's an image (shown as a thumbnail).
    pub fn image_path(&self) -> Option<&Path> {
        let p = self.path()?;
        match self.kind {
            Kind::Image => Some(p),
            Kind::File if is_image_file(p) => Some(p),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        match self.kind {
            Kind::File => {
                let names: Vec<String> = self.files.iter().map(|f| Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.clone())).collect();
                match names.len() {
                    0 => String::new(),
                    1 => names[0].clone(),
                    n => format!("{} y {} más", names[0], n - 1),
                }
            }
            _ => self.text.clone(),
        }
    }
}

pub fn is_image_file(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "bmp" | "tiff" | "tif" | "avif" | "svg"))
}

fn hash(prefix: &str, bytes: &[u8]) -> String {
    let mut h = sha1_smol::Sha1::new();
    h.update(prefix.as_bytes());
    h.update(bytes);
    h.digest().to_string()
}

fn text_id(text: &str) -> String {
    hash("t:", text.as_bytes())
}

/// Text → link / color / plain text.
pub fn classify(text: &str) -> Kind {
    let t = text.trim();
    if parse_color(t).is_some() {
        return Kind::Color;
    }
    if !t.contains(char::is_whitespace) && (t.starts_with("https://") || t.starts_with("http://")) && t.len() > 10 {
        return Kind::Link;
    }
    Kind::Text
}

/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(…)`, `rgba(…)`, `hsl(…)` → (r, g, b, alpha).
pub fn parse_color(t: &str) -> Option<(u8, u8, u8, f32)> {
    let t = t.trim().trim_end_matches(';');
    if t.len() > 40 || t.contains('\n') {
        return None;
    }
    if let Some(h) = t.strip_prefix('#') {
        if !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let v = |s: &str| u8::from_str_radix(s, 16).ok();
        return match h.len() {
            3 => {
                let c: Vec<u8> = h.chars().filter_map(|c| v(&format!("{c}{c}"))).collect();
                Some((c[0], c[1], c[2], 1.))
            }
            6 => Some((v(&h[0..2])?, v(&h[2..4])?, v(&h[4..6])?, 1.)),
            8 => Some((v(&h[0..2])?, v(&h[2..4])?, v(&h[4..6])?, v(&h[6..8])? as f32 / 255.)),
            _ => None,
        };
    }
    let lower = t.to_ascii_lowercase();
    let (func, rest) = lower.split_once('(')?;
    let args: Vec<&str> = rest.strip_suffix(')')?.split(|c| c == ',' || c == ' ' || c == '/').map(str::trim).filter(|s| !s.is_empty()).collect();
    if args.len() < 3 || args.len() > 4 {
        return None;
    }
    let num = |s: &str| s.trim_end_matches('%').trim_end_matches("deg").parse::<f32>().ok();
    let alpha = match args.get(3) {
        Some(a) if a.ends_with('%') => num(a)? / 100.,
        Some(a) => num(a)?,
        None => 1.,
    };
    match func {
        "rgb" | "rgba" => {
            let c = |s: &str| -> Option<u8> { Some(if s.ends_with('%') { (num(s)? * 2.55).round() } else { num(s)? }.clamp(0., 255.) as u8) };
            Some((c(args[0])?, c(args[1])?, c(args[2])?, alpha))
        }
        "hsl" | "hsla" => {
            let (r, g, b) = hsl_to_rgb(num(args[0])?, num(args[1])? / 100., num(args[2])? / 100.);
            Some((r, g, b, alpha))
        }
        _ => None,
    }
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let c = (1. - (2. * l - 1.).abs()) * s;
    let hp = (h.rem_euclid(360.)) / 60.;
    let x = c * (1. - (hp % 2. - 1.).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    let m = l - c / 2.;
    let f = |v: f32| ((v + m) * 255.).round().clamp(0., 255.) as u8;
    (f(r), f(g), f(b))
}

/// The color in every notation: (label, value).
pub fn color_formats(r: u8, g: u8, b: u8, a: f32) -> Vec<(&'static str, String)> {
    let (rf, gf, bf) = (r as f32 / 255., g as f32 / 255., b as f32 / 255.);
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) / 2.;
    let d = max - min;
    let s = if d == 0. { 0. } else { d / (1. - (2. * l - 1.).abs()) };
    let h = if d == 0. {
        0.
    } else if max == rf {
        60. * (((gf - bf) / d).rem_euclid(6.))
    } else if max == gf {
        60. * ((bf - rf) / d + 2.)
    } else {
        60. * ((rf - gf) / d + 4.)
    };
    let k = 1. - max;
    let cmyk = |v: f32| if k >= 1. { 0. } else { (1. - v - k) / (1. - k) * 100. };
    let mut out = vec![
        ("HEX", if a < 1. { format!("#{r:02X}{g:02X}{b:02X}{:02X}", (a * 255.).round() as u8) } else { format!("#{r:02X}{g:02X}{b:02X}") }),
        ("RGB", if a < 1. { format!("rgba({r}, {g}, {b}, {a:.2})") } else { format!("rgb({r}, {g}, {b})") }),
        ("HSL", format!("hsl({:.0}, {:.0}%, {:.0}%)", h, s * 100., l * 100.)),
        ("CMYK", format!("cmyk({:.0}%, {:.0}%, {:.0}%, {:.0}%)", cmyk(rf), cmyk(gf), cmyk(bf), k * 100.)),
    ];
    out.push(("SwiftUI", format!("Color(red: {rf:.3}, green: {gf:.3}, blue: {bf:.3})")));
    out
}

/// 2,4 MB / 364 KB.
pub fn fmt_bytes(b: u64) -> String {
    match b {
        0..1024 => format!("{b} B"),
        1024..1_048_576 => format!("{} KB", b / 1024),
        _ => format!("{:.1} MB", b as f64 / 1_048_576.).replace('.', ","),
    }
}

pub struct History {
    pub entries: Vec<Clip>,
    last_change: i64,
    _poll: Option<Task<()>>,
    save_task: Option<Task<()>>,
}

struct HistoryGlobal(Entity<History>);
impl Global for HistoryGlobal {}

pub fn global(cx: &App) -> Option<Entity<History>> {
    cx.try_global::<HistoryGlobal>().map(|g| g.0.clone())
}

fn file() -> PathBuf {
    workspace_state::state_dir().join("clipboard.json")
}

/// Where copied images are kept.
fn assets_dir() -> PathBuf {
    workspace_state::state_dir().join("clipboard-assets")
}

/// Where the card-sized copy of `src` goes (keyed by path + mtime, so edited files refresh).
fn thumb_file(src: &Path) -> Option<PathBuf> {
    let mtime = std::fs::metadata(src).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(assets_dir().join("thumbs").join(format!("{}.png", hash("t:", format!("{}-{mtime}", src.display()).as_bytes()))))
}

/// The card thumbnail of `src`, if it was already made.
pub fn cached_thumb(src: &Path) -> Option<PathBuf> {
    thumb_file(src).filter(|p| p.is_file())
}

/// Make (or reuse) a copy of the image `src` just big enough to cover `w`×`h` px. Cards used
/// the original: a screenshot decoded to 8–35 MB of RAM (plus the GPU atlas) per card, kept by
/// gpui for the whole session. Scaled by `sips` in its own process, so the full-size decode
/// never touches the app's heap (malloc kept those blocks after freeing them). Blocking (run it
/// in the background); None if it can't be scaled (SVG…).
pub fn make_thumb(src: &Path, w: u32, h: u32) -> Option<PathBuf> {
    let out = thumb_file(src)?;
    if out.is_file() {
        return Some(out);
    }
    let size = imagesize::size(src).ok()?;
    let (iw, ih) = (size.width.max(1) as f32, size.height.max(1) as f32);
    let k = (w as f32 / iw).max(h as f32 / ih).min(1.);
    let (tw, th) = (((iw * k).ceil() as u32).max(1), ((ih * k).ceil() as u32).max(1));
    std::fs::create_dir_all(out.parent()?).ok()?;
    let tmp = out.with_extension("tmp.png");
    let ok = std::process::Command::new("/usr/bin/sips")
        .args(["-s", "format", "png", "-z", &th.to_string(), &tw.to_string()])
        .arg(src)
        .arg("--out")
        .arg(&tmp)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok || std::fs::rename(&tmp, &out).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(out)
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Start watching (once; it stops by itself while the plugin is off).
pub fn init(cx: &mut App) {
    if cx.has_global::<HistoryGlobal>() {
        return;
    }
    let mut entries: Vec<Clip> = std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // Entries saved before ids / kinds existed.
    for e in &mut entries {
        if e.id.is_empty() {
            e.id = text_id(&e.text);
            e.kind = classify(&e.text);
        }
    }
    let history = cx.new(|cx| {
        let mut h = History { entries, last_change: unsafe { change_count() }, _poll: None, save_task: None };
        h.prune();
        h._poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let Ok(()) = this.update(cx, |h: &mut History, cx| h.poll(cx)) else { break };
            }
        }));
        h
    });
    cx.set_global(HistoryGlobal(history));
    super::shelf::init(cx);
}

impl History {
    fn poll(&mut self, cx: &mut Context<Self>) {
        let count = unsafe { change_count() };
        if count == self.last_change {
            return;
        }
        self.last_change = count;
        if !plugins::enabled(CLIPBOARD) {
            return;
        }
        let Some((copied, app, app_path)) = (unsafe { read_pasteboard() }) else { return };
        if !app_path.is_empty() {
            crate::launcher::ensure_icon(Path::new(&app_path));
        }
        let base = Clip { id: String::new(), text: String::new(), at: now(), app, app_path, pinned: false, kind: Kind::Text, files: Vec::new(), width: 0, height: 0, bytes: 0 };
        let clip = match copied {
            Copied::Text(text) => {
                if text.trim().is_empty() || text.len() > MAX_TEXT {
                    return;
                }
                Clip { id: text_id(&text), kind: classify(&text), text, ..base }
            }
            Copied::Image(png) => {
                if png.len() > MAX_IMAGE {
                    return;
                }
                let id = hash("i:", &png);
                let path = assets_dir().join(format!("{id}.png"));
                if !path.exists() {
                    let _ = std::fs::create_dir_all(assets_dir());
                    if std::fs::write(&path, &png).is_err() {
                        return;
                    }
                }
                let (width, height) = imagesize::blob_size(&png).map(|s| (s.width as u32, s.height as u32)).unwrap_or((0, 0));
                Clip { id, kind: Kind::Image, text: format!("Imagen {width} × {height}"), files: vec![path.display().to_string()], width, height, bytes: png.len() as u64, ..base }
            }
            Copied::Files(files) => {
                let text = files.join("\n");
                let bytes = files.iter().filter_map(|f| std::fs::metadata(f).ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
                let (width, height) = match files.first().map(Path::new) {
                    Some(p) if files.len() == 1 && is_image_file(p) => imagesize::size(p).map(|s| (s.width as u32, s.height as u32)).unwrap_or((0, 0)),
                    _ => (0, 0),
                };
                for f in &files {
                    if !is_image_file(Path::new(f)) {
                        crate::launcher::ensure_icon(Path::new(f));
                    }
                }
                Clip { id: hash("f:", text.as_bytes()), kind: Kind::File, text, files, width, height, bytes, ..base }
            }
        };
        self.add(clip, cx);
    }

    fn add(&mut self, mut clip: Clip, cx: &mut Context<Self>) {
        if let Some(ix) = self.entries.iter().position(|e| e.id == clip.id) {
            clip.pinned = self.entries.remove(ix).pinned;
        }
        self.entries.insert(0, clip);
        self.prune();
        self.save(cx);
        cx.notify();
    }

    /// Keep the configured number of entries / days (favorites always stay).
    fn prune(&mut self) {
        let max = plugins::choice_number(CLIPBOARD, "history_size").unwrap_or(500) as usize;
        let oldest = plugins::choice_number(CLIPBOARD, "history_days").map(|d| now() - d as i64 * 86_400);
        let mut kept = 0;
        let mut dropped = Vec::new();
        self.entries.retain(|e| {
            if e.pinned {
                return true;
            }
            if oldest.is_some_and(|o| e.at < o) || kept >= max {
                dropped.push(e.clone());
                return false;
            }
            kept += 1;
            true
        });
        drop_assets(dropped);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.entries.clone();
        // Coalesce bursts of copies into one write.
        let exec = cx.background_executor().clone();
        self.save_task = Some(cx.background_executor().spawn(async move {
            exec.timer(Duration::from_millis(400)).await;
            let path = file();
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, serde_json::to_vec(&snapshot).unwrap_or_default()).is_ok() {
                let _ = std::fs::rename(tmp, path);
            }
        }));
    }

    pub fn toggle_pin(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.pinned = !e.pinned;
        }
        self.save(cx);
        cx.notify();
    }

    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let (gone, kept): (Vec<Clip>, Vec<Clip>) = std::mem::take(&mut self.entries).into_iter().partition(|e| e.id == id);
        self.entries = kept;
        drop_assets(gone);
        self.save(cx);
        cx.notify();
    }

    /// Delete the history; favorites stay.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let (kept, gone): (Vec<Clip>, Vec<Clip>) = std::mem::take(&mut self.entries).into_iter().partition(|e| e.pinned);
        self.entries = kept;
        drop_assets(gone);
        self.save(cx);
        cx.notify();
    }

    /// Settings changed: apply the new limits.
    pub fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let before = self.entries.len();
        self.prune();
        if self.entries.len() != before {
            self.save(cx);
            cx.notify();
        }
    }
}

/// Delete the saved PNGs of removed image entries and the card thumbnails (files copied in
/// Finder are never touched).
fn drop_assets(gone: Vec<Clip>) {
    let dir = assets_dir();
    let images: Vec<(PathBuf, bool)> = gone.iter().filter_map(|c| c.image_path().map(|p| (p.to_path_buf(), c.kind == Kind::Image))).collect();
    if images.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for (f, saved) in images {
            if let Some(t) = cached_thumb(&f) {
                let _ = std::fs::remove_file(t);
            }
            if saved && f.starts_with(&dir) {
                let _ = std::fs::remove_file(f);
            }
        }
    });
}

/// Put the entry back on the pasteboard, in its own type (text, PNG or file URLs).
pub fn write_clip(clip: &Clip, cx: &mut App) {
    match clip.kind {
        Kind::Image => match clip.path().and_then(|p| std::fs::read(p).ok()) {
            Some(png) => cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, png))),
            None => cx.write_to_clipboard(gpui::ClipboardItem::new_string(clip.text.clone())),
        },
        Kind::File => unsafe { write_files(&clip.files) },
        _ => cx.write_to_clipboard(gpui::ClipboardItem::new_string(clip.text.clone())),
    }
}

/// Copy the entry and, when allowed, paste it into `target` (the app that was in front; the
/// one in front now when `None`).
pub fn paste_clip(clip: &Clip, target: Option<i32>, cx: &mut App) {
    write_clip(clip, cx);
    if !plugins::setting(CLIPBOARD, "paste_on_pick") || !accessibility_trusted() {
        return;
    }
    if let Some(pid) = target.filter(|p| *p != std::process::id() as i32) {
        unsafe { activate_pid(pid) };
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(90));
        unsafe { post_cmd_v() };
    });
}

/// Copy `text` and, when allowed (setting + Accessibility permission), paste it into the app
/// in front with a synthetic ⌘V.
pub fn paste(text: String, cx: &mut App) {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
    if !plugins::setting(CLIPBOARD, "paste_on_pick") || !accessibility_trusted() {
        return;
    }
    std::thread::spawn(|| {
        // Let the launcher close and the previous app take the keyboard back.
        std::thread::sleep(Duration::from_millis(120));
        unsafe { post_cmd_v() };
    });
}

// ---- macOS -------------------------------------------------------------------------------

#[cfg(target_os = "macos")]
use objc::runtime::Object;
#[cfg(target_os = "macos")]
use objc::{class, msg_send, sel, sel_impl};

#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn CGEventCreateKeyboardEvent(source: *const std::ffi::c_void, key: u16, down: bool) -> *mut std::ffi::c_void;
    fn CGEventSetFlags(event: *mut std::ffi::c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut std::ffi::c_void);
    fn CFRelease(cf: *const std::ffi::c_void);
}

#[cfg(target_os = "macos")]
pub fn accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}
#[cfg(not(target_os = "macos"))]
// No permission gate for synthetic input on other OSes.
pub fn accessibility_trusted() -> bool {
    true
}

/// System Settings › Privacy & Security › Accessibility.
#[cfg(target_os = "macos")]
pub fn open_accessibility_settings() {
    let _ = std::process::Command::new("/usr/bin/open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility").spawn();
}
#[cfg(not(target_os = "macos"))]
pub fn open_accessibility_settings() {}

#[cfg(target_os = "macos")]
unsafe fn post_cmd_v() {
    const KVK_V: u16 = 9;
    const CMD: u64 = 1 << 20;
    const HID_TAP: u32 = 0;
    unsafe {
        for down in [true, false] {
            let e = CGEventCreateKeyboardEvent(std::ptr::null(), KVK_V, down);
            if e.is_null() {
                return;
            }
            CGEventSetFlags(e, CMD);
            CGEventPost(HID_TAP, e);
            CFRelease(e);
        }
    }
}
#[cfg(windows)]
unsafe fn post_cmd_v() {
    crate::winclip::send_ctrl_v();
}
#[cfg(all(not(windows), not(target_os = "macos")))]
unsafe fn post_cmd_v() {}

#[cfg(target_os = "macos")]
unsafe fn general() -> *mut Object {
    unsafe { msg_send![class!(NSPasteboard), generalPasteboard] }
}

#[cfg(target_os = "macos")]
unsafe fn change_count() -> i64 {
    unsafe {
        let pb = general();
        if pb.is_null() {
            return 0;
        }
        msg_send![pb, changeCount]
    }
}
#[cfg(windows)]
unsafe fn change_count() -> i64 {
    crate::winclip::sequence()
}
#[cfg(all(not(windows), not(target_os = "macos")))]
unsafe fn change_count() -> i64 {
    0
}

#[cfg(target_os = "macos")]
unsafe fn ns_string(s: &str) -> *mut Object {
    let c = std::ffi::CString::new(s).unwrap_or_default();
    unsafe { msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()] }
}

#[cfg(target_os = "macos")]
unsafe fn rust_string(ns: *mut Object) -> Option<String> {
    if ns.is_null() {
        return None;
    }
    unsafe {
        let p: *const std::os::raw::c_char = msg_send![ns, UTF8String];
        (!p.is_null()).then(|| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned())
    }
}

pub enum Copied {
    Text(String),
    /// PNG bytes.
    Image(Vec<u8>),
    /// File paths.
    Files(Vec<String>),
}

#[cfg(target_os = "macos")]
unsafe fn ns_data_bytes(data: *mut Object) -> Option<Vec<u8>> {
    if data.is_null() {
        return None;
    }
    unsafe {
        let len: usize = msg_send![data, length];
        let ptr: *const u8 = msg_send![data, bytes];
        (!ptr.is_null() && len > 0).then(|| std::slice::from_raw_parts(ptr, len).to_vec())
    }
}

/// (what was copied, app in front, its bundle path), or None for concealed copies (password
/// managers) and types we don't keep.
#[cfg(target_os = "macos")]
unsafe fn read_pasteboard() -> Option<(Copied, String, String)> {
    unsafe {
        let pb = general();
        if pb.is_null() {
            return None;
        }
        let types: *mut Object = msg_send![pb, types];
        if types.is_null() {
            return None;
        }
        let n: usize = msg_send![types, count];
        let mut names = Vec::with_capacity(n);
        for i in 0..n {
            let t: *mut Object = msg_send![types, objectAtIndex: i];
            let name = rust_string(t).unwrap_or_default();
            if name.starts_with("org.nspasteboard.Concealed") || name.starts_with("org.nspasteboard.Transient") || name.starts_with("org.nspasteboard.AutoGenerated") || name.starts_with("com.agilebits") {
                return None;
            }
            names.push(name);
        }
        let has = |t: &str| names.iter().any(|n| n == t);
        let copied = if has("public.file-url") {
            // Finder files: NSURLs → paths.
            let classes: *mut Object = msg_send![class!(NSArray), arrayWithObject: class!(NSURL)];
            let urls: *mut Object = msg_send![pb, readObjectsForClasses: classes options: std::ptr::null_mut::<Object>()];
            let mut files = Vec::new();
            if !urls.is_null() {
                let n: usize = msg_send![urls, count];
                for i in 0..n {
                    let u: *mut Object = msg_send![urls, objectAtIndex: i];
                    let is_file: objc::runtime::BOOL = msg_send![u, isFileURL];
                    if is_file == objc::runtime::YES {
                        if let Some(p) = rust_string(msg_send![u, path]) {
                            files.push(p);
                        }
                    }
                }
            }
            if files.is_empty() {
                return None;
            }
            Copied::Files(files)
        } else if let Some(text) = rust_string(msg_send![pb, stringForType: ns_string("public.utf8-plain-text")]).filter(|t| !t.trim().is_empty()) {
            Copied::Text(text)
        } else if has("public.png") {
            Copied::Image(ns_data_bytes(msg_send![pb, dataForType: ns_string("public.png")])?)
        } else if has("public.tiff") {
            // TIFF (screenshots from some apps, Preview…) → PNG.
            let data: *mut Object = msg_send![pb, dataForType: ns_string("public.tiff")];
            if data.is_null() {
                return None;
            }
            let rep: *mut Object = msg_send![class!(NSBitmapImageRep), imageRepWithData: data];
            if rep.is_null() {
                return None;
            }
            let props: *mut Object = msg_send![class!(NSDictionary), dictionary];
            Copied::Image(ns_data_bytes(msg_send![rep, representationUsingType: 4u64 properties: props])?)
        } else {
            return None;
        };
        let ws: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        let front: *mut Object = if ws.is_null() { std::ptr::null_mut() } else { msg_send![ws, frontmostApplication] };
        let (app, app_path) = if front.is_null() {
            (String::new(), String::new())
        } else {
            let url: *mut Object = msg_send![front, bundleURL];
            let path = if url.is_null() { String::new() } else { rust_string(msg_send![url, path]).unwrap_or_default() };
            (rust_string(msg_send![front, localizedName]).unwrap_or_default(), path)
        };
        Some((copied, app, app_path))
    }
}
/// Text and Explorer files (images: TODO), plus the app in front.
#[cfg(windows)]
unsafe fn read_pasteboard() -> Option<(Copied, String, String)> {
    let copied = match crate::winclip::read()? {
        crate::winclip::Content::Text(t) => Copied::Text(t),
        crate::winclip::Content::Files(f) => Copied::Files(f),
    };
    let (_, app, path) = crate::winclip::foreground_app().unwrap_or_default();
    Some((copied, app, path))
}
#[cfg(all(not(windows), not(target_os = "macos")))]
unsafe fn read_pasteboard() -> Option<(Copied, String, String)> {
    None
}

/// Put file URLs on the pasteboard (pastes the files in Finder, attaches them in mail…).
#[cfg(target_os = "macos")]
unsafe fn write_files(files: &[String]) {
    unsafe {
        let pb = general();
        if pb.is_null() {
            return;
        }
        let arr: *mut Object = msg_send![class!(NSMutableArray), array];
        for f in files {
            let url: *mut Object = msg_send![class!(NSURL), fileURLWithPath: ns_string(f)];
            if !url.is_null() {
                let _: () = msg_send![arr, addObject: url];
            }
        }
        let _: i64 = msg_send![pb, clearContents];
        let _: objc::runtime::BOOL = msg_send![pb, writeObjects: arr];
    }
}
#[cfg(windows)]
unsafe fn write_files(files: &[String]) {
    crate::winclip::write_files(files);
}
#[cfg(all(not(windows), not(target_os = "macos")))]
unsafe fn write_files(_files: &[String]) {}

/// Pid of the app in front (to paste back into it).
#[cfg(target_os = "macos")]
pub fn frontmost_pid() -> Option<i32> {
    unsafe {
        let ws: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws.is_null() {
            return None;
        }
        let front: *mut Object = msg_send![ws, frontmostApplication];
        if front.is_null() {
            return None;
        }
        let pid: i32 = msg_send![front, processIdentifier];
        Some(pid)
    }
}
#[cfg(windows)]
pub fn frontmost_pid() -> Option<i32> {
    crate::winclip::foreground_app().map(|a| a.0)
}
#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn frontmost_pid() -> Option<i32> {
    None
}

#[cfg(target_os = "macos")]
unsafe fn activate_pid(pid: i32) {
    unsafe {
        let app: *mut Object = msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
        if !app.is_null() {
            // NSApplicationActivateIgnoringOtherApps
            let _: objc::runtime::BOOL = msg_send![app, activateWithOptions: 2u64];
        }
    }
}
#[cfg(windows)]
unsafe fn activate_pid(pid: i32) {
    crate::winclip::activate(pid);
}
#[cfg(all(not(windows), not(target_os = "macos")))]
unsafe fn activate_pid(_pid: i32) {}

/// Reveal in Finder.
pub fn reveal(path: &Path) {
    platform::reveal(path);
}

/// Open with the default app (files) or browser (links).
pub fn open(target: &str) {
    platform::open(target);
}

/// "5 min", "2 h", "ayer"… (cards).
pub fn ago_short(t: i64) -> String {
    let d = (now() - t).max(0);
    match d {
        0..60 => "ahora".into(),
        60..3600 => format!("{} min", d / 60),
        3600..86_400 => format!("{} h", d / 3600),
        86_400..172_800 => "ayer".into(),
        _ => format!("{} d", d / 86_400),
    }
}

/// "hace 5 min", "ayer"…
pub fn ago(t: i64) -> String {
    let d = (now() - t).max(0);
    match d {
        0..60 => "ahora".into(),
        60..3600 => format!("hace {} min", d / 60),
        3600..86_400 => format!("hace {} h", d / 3600),
        86_400..172_800 => "ayer".into(),
        _ => format!("hace {} días", d / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("#C19AFA"), Some((0xc1, 0x9a, 0xfa, 1.)));
        assert_eq!(parse_color("#fff"), Some((255, 255, 255, 1.)));
        assert_eq!(parse_color("rgb(193, 154, 250)"), Some((193, 154, 250, 1.)));
        assert_eq!(parse_color("hsl(0, 100%, 50%)"), Some((255, 0, 0, 1.)));
        assert_eq!(parse_color("#hello"), None);
        assert_eq!(parse_color("rgb(1,2)"), None);
        let f = color_formats(193, 154, 250, 1.);
        assert_eq!(f[0].1, "#C19AFA");
        assert_eq!(f[1].1, "rgb(193, 154, 250)");
        assert_eq!(f[2].1, "hsl(264, 91%, 79%)");
        assert_eq!(f[3].1, "cmyk(23%, 38%, 0%, 2%)");
    }

    #[test]
    fn kinds() {
        assert_eq!(classify("#0080FF"), Kind::Color);
        assert_eq!(classify("https://macapp.supply/"), Kind::Link);
        assert_eq!(classify("see https://x.dev now"), Kind::Text);
        assert_eq!(classify("Minneapolis 55410"), Kind::Text);
    }
}
