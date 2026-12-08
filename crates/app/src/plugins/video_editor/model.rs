//! Video roots, library and project model. A *root* is a folder with a `video-studio.json`; each
//! sub-folder whose `timeline.mjs` exports NAME or OUTPUTS is a video (or a part of one). A *part*
//! is one output of such a folder (`<folder>` or `<folder>@<page>` for extra outputs).
//! State lives in `<root>/.studio/` (renders, thumbs, marks, jobs).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::tools::Tools;

pub const MARKER: &str = "video-studio.json";
const SKIP: &[&str] = &["shared", "studio", "out", "node_modules", "audio", "avatars", "footage"];
const NO_DESCEND: &[&str] = &["node_modules", ".git", "target", "dist", "build", ".studio", "out", ".next", "vendor", "Library"];

#[derive(Clone, Debug, PartialEq)]
pub struct VideoRoot {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
}

impl VideoRoot {
    pub fn state_dir(&self) -> PathBuf {
        self.path.join(".studio")
    }
}

pub fn root_at(dir: &Path) -> Option<VideoRoot> {
    let text = std::fs::read_to_string(dir.join(MARKER)).ok()?;
    let folder = dir.file_name()?.to_string_lossy().into_owned();
    let name = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v.get("name")?.as_str().map(str::to_string)).unwrap_or_else(|| folder.clone());
    let id: String = folder.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    Some(VideoRoot { id, name, path: dir.to_path_buf() })
}

/// Video roots touching `base`: itself, the folders above it and those below (4 levels).
pub fn roots_in(base: &Path) -> Vec<VideoRoot> {
    let mut out: Vec<VideoRoot> = Vec::new();
    let mut push = |r: VideoRoot| {
        if !out.iter().any(|o| o.path == r.path) {
            out.push(r);
        }
    };
    for a in base.ancestors().take(7) {
        if let Some(r) = root_at(a) {
            push(r);
        }
    }
    fn down(dir: &Path, depth: usize, push: &mut dyn FnMut(VideoRoot)) {
        if let Some(r) = root_at(dir) {
            push(r);
        }
        if depth == 0 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || NO_DESCEND.contains(&name.as_str()) || !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            down(&e.path(), depth - 1, push);
        }
    }
    down(base, 4, &mut push);
    out
}

/// Every video root of a project (its repositories and root folder).
pub fn project_roots(paths: &[PathBuf]) -> Vec<VideoRoot> {
    let mut out: Vec<VideoRoot> = Vec::new();
    for p in paths {
        for r in roots_in(p) {
            if !out.iter().any(|o| o.path == r.path) {
                out.push(r);
            }
        }
    }
    out
}

// ── timelines (read through node: they are the videos' own JS) ──────────────────────────────────

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Word {
    pub word: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Output {
    pub page: Option<String>,
    pub name: Option<String>,
    pub size: Option<(u32, u32)>,
    pub label: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LineSpec {
    pub id: String,
    pub at: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Timeline {
    #[serde(rename = "DURATION")]
    pub duration: Option<f64>,
    #[serde(rename = "FPS")]
    pub fps: Option<f64>,
    #[serde(rename = "NAME")]
    pub name: Option<String>,
    #[serde(rename = "SIZE")]
    pub size: Option<(u32, u32)>,
    #[serde(rename = "OUTPUTS")]
    pub outputs: Vec<Output>,
    #[serde(rename = "LINES")]
    pub lines: Vec<LineSpec>,
    #[serde(rename = "T")]
    pub t: BTreeMap<String, Vec<Word>>,
    #[serde(rename = "HITS")]
    pub hits: BTreeMap<String, serde_json::Value>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct OutputSpec {
    pub page: String,
    pub name: String,
    pub size: (u32, u32),
    pub label: Option<String>,
}

impl Timeline {
    /// What this timeline renders to: its OUTPUTS, or NAME + SIZE.
    pub fn outputs(&self) -> Vec<OutputSpec> {
        if !self.outputs.is_empty() {
            return self
                .outputs
                .iter()
                .map(|o| OutputSpec { page: o.page.clone().unwrap_or_else(|| "index.html".into()), name: o.name.clone().unwrap_or_default(), size: o.size.unwrap_or((1920, 1080)), label: o.label.clone().or_else(|| o.page.clone()) })
                .collect();
        }
        vec![OutputSpec { page: "index.html".into(), name: self.name.clone().unwrap_or_default(), size: self.size.unwrap_or((1920, 1080)), label: None }]
    }
}

const DUMP: &str = "const out={};for(const u of process.argv.slice(1)){try{const t=await import(u+'?v='+Date.now());out[u]={DURATION:t.DURATION,FPS:t.FPS,NAME:t.NAME,SIZE:t.SIZE,OUTPUTS:t.OUTPUTS,LINES:t.LINES,T:t.T,HITS:t.HITS}}catch(e){out[u]={error:String(e&&e.message||e)}}}console.log(JSON.stringify(out))";

fn file_url(p: &Path) -> String {
    let mut s = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

static TIMELINES: Mutex<Option<HashMap<PathBuf, (f64, Timeline)>>> = Mutex::new(None);

pub fn mtime(p: &Path) -> f64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64() * 1000.).unwrap_or(0.)
}

fn audio_dirs(folder: &Path) -> Vec<PathBuf> {
    [folder.join("audio"), folder.join("../audio")].into_iter().filter(|d| d.is_dir()).collect()
}

fn audio_files(folder: &Path) -> Vec<PathBuf> {
    audio_dirs(folder).into_iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path())).collect()
}

/// Version of a timeline: its file and the voice takes it reads.
fn timeline_version(folder: &Path) -> f64 {
    audio_files(folder).iter().map(|f| mtime(f)).chain([mtime(&folder.join("timeline.mjs"))]).fold(0., f64::max)
}

/// Reads the timelines of `folders` (cached by version); one node process for all the missing ones.
pub fn timelines(tools: &Tools, engine: &Path, folders: &[PathBuf]) -> HashMap<PathBuf, Timeline> {
    let mut result = HashMap::new();
    let mut missing: Vec<(PathBuf, f64)> = Vec::new();
    {
        let mut guard = TIMELINES.lock().unwrap_or_else(|e| e.into_inner());
        let cache = guard.get_or_insert_with(HashMap::new);
        for f in folders {
            let v = timeline_version(f);
            match cache.get(f) {
                Some((cv, t)) if *cv == v => {
                    result.insert(f.clone(), t.clone());
                }
                _ => missing.push((f.clone(), v)),
            }
        }
    }
    if missing.is_empty() {
        return result;
    }
    let urls: Vec<String> = missing.iter().map(|(f, _)| file_url(&f.join("timeline.mjs"))).collect();
    let out = crate::sys::command(&tools.node)
        .arg("--import")
        .arg(engine.join("hook.mjs"))
        .args(["--input-type=module", "-e", DUMP, "--"])
        .args(&urls)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let parsed: HashMap<String, Timeline> = out.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
    let mut guard = TIMELINES.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    for ((f, v), url) in missing.into_iter().zip(urls) {
        let t = parsed.get(&url).cloned().unwrap_or_else(|| Timeline { error: Some("node no pudo leer el timeline".into()), ..Default::default() });
        if t.error.is_none() {
            cache.insert(f.clone(), (v, t.clone()));
        }
        result.insert(f, t);
    }
    result
}

// ── the library ────────────────────────────────────────────────────────────────────────────────

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

/// A folder works with the editor when its timeline.mjs exports NAME or OUTPUTS.
fn fits(dir: &Path) -> bool {
    let t = read(&dir.join("timeline.mjs"));
    ["export const NAME", "export const OUTPUTS"].iter().any(|k| t.match_indices(k).any(|(i, _)| !t[i + k.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')))
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| -> Vec<(u64, String)> {
        let mut out = Vec::new();
        let (mut num, mut txt) = (String::new(), String::new());
        for c in s.chars() {
            if c.is_ascii_digit() {
                if !txt.is_empty() {
                    out.push((0, std::mem::take(&mut txt)));
                }
                num.push(c);
            } else {
                if !num.is_empty() {
                    out.push((num.parse().unwrap_or(0), String::new()));
                    num.clear();
                }
                txt.push(c);
            }
        }
        if !txt.is_empty() {
            out.push((0, txt));
        }
        if !num.is_empty() {
            out.push((num.parse().unwrap_or(0), String::new()));
        }
        out
    };
    key(a).cmp(&key(b))
}

fn folders(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !SKIP.contains(&n.as_str()) && !n.starts_with('.'))
        .collect();
    v.sort();
    v
}

/// Part folders of a project, relative to the root (the folder itself, or its sub-folders).
pub fn dirs_of(root: &Path, name: &str) -> Vec<String> {
    let dir = root.join(name);
    if fits(&dir) {
        return vec![name.to_string()];
    }
    let mut v: Vec<String> = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir() && fits(&e.path())).map(|e| format!("{name}/{}", e.file_name().to_string_lossy())).collect();
    v.sort_by(|a, b| natural_cmp(a, b));
    v
}

/// A video (studio project) folder: a direct child of a video root with its own timeline(s).
pub fn video_at(dir: &Path) -> Option<(VideoRoot, String)> {
    let name = dir.file_name()?.to_string_lossy().into_owned();
    if SKIP.contains(&name.as_str()) || name.starts_with('.') {
        return None;
    }
    let root = root_at(dir.parent()?)?;
    if dirs_of(&root.path, &name).is_empty() {
        return None;
    }
    Some((root, name))
}

fn mp4s(root: &Path, dir: &str) -> Vec<String> {
    let in_ = |d: String| -> Vec<String> {
        let abs = root.join(&d);
        if !abs.is_dir() {
            return Vec::new();
        }
        let mut v: Vec<String> = std::fs::read_dir(abs).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|f| f.ends_with(".mp4") && !f.ends_with("-prev.mp4")).map(|f| format!("{d}/{f}")).collect();
        v.sort();
        v
    };
    let top = in_(dir.to_string());
    if top.is_empty() { in_(format!("{dir}/out")) } else { top }
}

#[derive(Clone, Debug)]
pub struct LibraryItem {
    pub name: String,
    pub path: PathBuf,
    /// Made for the editor (open it); false: only an mp4 to watch.
    pub studio: bool,
    pub parts: usize,
    pub duration: f64,
    pub size: (u32, u32),
    pub final_file: Option<String>,
    pub stale: usize,
    pub final_stale: bool,
    pub rendered: usize,
    /// mp4 a thumbnail is taken from (relative to the root).
    pub thumb: Option<String>,
    pub updated_at: f64,
    pub files: Vec<String>,
}

static PROBES: Mutex<Option<HashMap<PathBuf, (f64, (f64, (u32, u32)))>>> = Mutex::new(None);

/// Duration and size of an mp4 (ffprobe, cached by mtime).
pub fn probe(tools: &Tools, file: &Path) -> Option<(f64, (u32, u32))> {
    let m = mtime(file);
    {
        let g = PROBES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cm, v)) = g.as_ref().and_then(|c| c.get(file)) {
            if *cm == m {
                return Some(*v);
            }
        }
    }
    let out = crate::sys::command(&tools.ffprobe).args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height:format=duration", "-of", "json"]).arg(file).stdin(std::process::Stdio::null()).output().ok()?;
    let j: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let duration = j["format"]["duration"].as_str()?.parse().ok()?;
    let s = j["streams"].get(0)?;
    let v = (duration, (s["width"].as_u64()? as u32, s["height"].as_u64()? as u32));
    PROBES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(file.to_path_buf(), (m, v));
    Some(v)
}

/// The videos of a root: the ones made for the editor first, then plain mp4 folders.
pub fn library(root: &VideoRoot, tools: &Tools, engine: &Path) -> Vec<LibraryItem> {
    let mut out = Vec::new();
    for name in folders(&root.path) {
        if !dirs_of(&root.path, &name).is_empty() {
            if let Ok(p) = project(root, &name, tools, engine) {
                out.push(LibraryItem {
                    name: name.clone(),
                    path: root.path.join(&name),
                    studio: true,
                    parts: p.parts.len(),
                    duration: p.parts.iter().filter(|x| !x.dir.contains('@')).map(|x| x.duration).sum(),
                    size: p.parts[0].size,
                    final_file: p.final_.as_ref().and_then(|f| f.file.clone()),
                    stale: p.parts.iter().filter(|x| x.stale).count(),
                    final_stale: p.final_.as_ref().is_some_and(|f| f.stale),
                    rendered: p.parts.iter().filter(|x| x.mp4.is_some()).count(),
                    thumb: p.final_.as_ref().and_then(|f| f.file.clone()).or_else(|| p.parts.iter().find_map(|x| x.mp4.clone())),
                    updated_at: p.parts.iter().map(|x| x.updated_at).fold(0., f64::max),
                    files: Vec::new(),
                });
            }
            continue;
        }
        let files = mp4s(&root.path, &name);
        let Some(main) = files.iter().find(|f| !f.contains("vertical")).or(files.first()).cloned() else { continue };
        let info = probe(tools, &root.path.join(&main));
        out.push(LibraryItem {
            name: name.clone(),
            path: root.path.join(&name),
            studio: false,
            parts: 0,
            duration: info.map(|i| i.0).unwrap_or(0.),
            size: info.map(|i| i.1).unwrap_or((1920, 1080)),
            final_file: Some(main.clone()),
            stale: 0,
            final_stale: false,
            rendered: 0,
            thumb: Some(main.clone()),
            updated_at: mtime(&root.path.join(&main)),
            files,
        });
    }
    out.sort_by(|a, b| b.studio.cmp(&a.studio).then(b.updated_at.partial_cmp(&a.updated_at).unwrap_or(std::cmp::Ordering::Equal)));
    out
}

/// A frame of an mp4 as a small jpg (ffmpeg), cached by file + mtime + where. Returns its path.
pub fn thumb(root: &VideoRoot, tools: &Tools, rel: &str, at: f64) -> Option<PathBuf> {
    let file = root.path.join(rel);
    let key = hex(&Sha256::digest(format!("{rel}:{}:{at}", mtime(&file)).as_bytes()))[..16].to_string();
    let dir = root.state_dir().join("thumbs");
    let out = dir.join(format!("{key}.jpg"));
    if out.exists() {
        return Some(out);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let (duration, _) = probe(tools, &file)?;
    let ok = crate::sys::command(&tools.ffmpeg)
        .args(["-y", "-v", "error", "-ss", &format!("{:.3}", (duration * at).max(0.))])
        .arg("-i")
        .arg(&file)
        .args(["-frames:v", "1", "-vf", "scale=640:-2", "-q:v", "4"])
        .arg(&out)
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    ok.then_some(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ── a project and its parts ────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct Line {
    pub id: String,
    pub text: String,
    pub editable: bool,
    pub start: f64,
    pub end: f64,
    pub words: Vec<Word>,
}

#[derive(Clone, Debug)]
pub struct Part {
    /// The part's id: its folder, plus `@<page>` for an extra output of the same folder.
    pub dir: String,
    pub folder: String,
    /// Page it plays, relative to the root.
    pub page: String,
    pub page_file: String,
    pub name: String,
    pub mp4_name: String,
    pub duration: f64,
    pub fps: f64,
    pub size: (u32, u32),
    pub mp4: Option<String>,
    pub rendered_at: Option<f64>,
    pub updated_at: f64,
    pub stale: bool,
    pub changed: Vec<String>,
    pub lines: Vec<Line>,
    pub hits: Vec<(String, f64)>,
}

#[derive(Clone, Debug)]
pub struct Final {
    pub file: Option<String>,
    pub stale: bool,
    pub join: bool,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub name: String,
    pub parts: Vec<Part>,
    pub final_: Option<Final>,
    pub brief: bool,
}

pub fn folder_of(id: &str) -> &str {
    id.split('@').next().unwrap_or(id)
}

pub fn page_of(id: &str) -> Option<&str> {
    id.split_once('@').map(|(_, p)| p)
}

pub fn voices_file(root: &Path, folder: &str) -> Option<PathBuf> {
    [root.join(folder).join("voices.mjs"), root.join(folder).join("../voices.mjs")].into_iter().find(|p| p.exists())
}

/// `id: 'text',` lines of a voices.mjs.
fn voice_lines(text: &str) -> Vec<(usize, String, String, String)> {
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim_end();
        let indent = &t[..t.len() - t.trim_start().len()];
        let body = t.trim_start();
        if let Some((id, rest)) = body.split_once(": '") {
            let rest = rest.strip_suffix("',").or_else(|| rest.strip_suffix('\'')).map(str::to_string);
            if let Some(txt) = rest {
                if !id.is_empty() && id.chars().all(|c| c.is_alphanumeric() || c == '_') && !txt.contains("',") {
                    out.push((at, indent.to_string(), id.to_string(), txt.replace("\\'", "'")));
                }
            }
        }
        at += line.len();
    }
    out
}

pub fn voice_texts(root: &Path, folder: &str) -> HashMap<String, String> {
    voices_file(root, folder).map(|f| voice_lines(&read(&f)).into_iter().map(|(_, _, id, t)| (id, t)).collect()).unwrap_or_default()
}

/// Rewrites one voice line of a voices.mjs; returns (file, previous text).
pub fn set_voice_text(root: &Path, folder: &str, line: &str, text: &str) -> Result<(PathBuf, String), String> {
    let file = voices_file(root, folder).ok_or("esta parte no tiene voices.mjs")?;
    let src = read(&file);
    let (start, indent, _, before) = voice_lines(&src).into_iter().find(|l| l.2 == line).ok_or_else(|| format!("no encontré {line} en voices.mjs"))?;
    let end = start + src[start..].find('\n').map(|i| i + 1).unwrap_or(src.len() - start);
    let tail = if src[start..end].trim_end().ends_with(',') { "," } else { "" };
    let new = format!("{indent}{line}: '{}'{tail}\n", text.replace('\\', "").replace('\'', "\\'"));
    let mut out = String::with_capacity(src.len() + new.len());
    out.push_str(&src[..start]);
    out.push_str(&new);
    out.push_str(&src[end..]);
    std::fs::write(&file, out).map_err(|e| e.to_string())?;
    Ok((file, before))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// Files a page or script imports from `shared/` (`../shared/x.js`) and from the engine (`/engine/x.js`).
fn imports(text: &str, root: &Path, engine: &Path, local: bool) -> Vec<PathBuf> {
    let name_after = |s: &str| -> Option<String> {
        let n: String = s.chars().take_while(|c| is_word(*c)).collect();
        (n.ends_with(".js") || n.ends_with(".mjs")).then_some(n)
    };
    let mut out = Vec::new();
    for (i, _) in text.match_indices("shared/") {
        if text[..i].ends_with("../") {
            if let Some(n) = name_after(&text[i + 7..]) {
                out.push(root.join("shared").join(n));
            }
        }
    }
    for (i, _) in text.match_indices("/engine/") {
        if text[..i].ends_with(['\'', '"', '`', '(']) {
            if let Some(n) = name_after(&text[i + 8..]) {
                out.push(engine.join(n));
            }
        }
    }
    if local {
        for (i, _) in text.match_indices("from './") {
            if let Some(n) = name_after(&text[i + 7..]) {
                out.push(PathBuf::from(format!("./{n}")));
            }
        }
    }
    out
}

/// What a part's mp4 is made of: the folder's page and scripts, the shared and engine files they
/// import (followed through imports) and the voice takes.
pub fn sources(root: &Path, engine: &Path, part_id: &str, page_file: &str, line_ids: &[String]) -> Vec<PathBuf> {
    let folder = root.join(folder_of(part_id));
    let own: Vec<PathBuf> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            p.is_file() && (if n.ends_with(".html") { n == page_file } else { [".mjs", ".js", ".css"].iter().any(|e| n.ends_with(e)) }) && !["voices.mjs", "join.mjs", "render.mjs"].contains(&n.as_str())
        })
        .collect();
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut queue: Vec<PathBuf> = own.clone();
    let mut i = 0;
    while i < queue.len() {
        let f = queue[i].clone();
        i += 1;
        let text = read(&f);
        let from_lib = f.starts_with(root.join("shared")) || f.starts_with(engine);
        for g in imports(&text, root, engine, from_lib) {
            let g = if g.starts_with("./") { f.parent().map(|p| p.join(g.strip_prefix("./").unwrap_or(&g))).unwrap_or(g) } else { g };
            if g.exists() && !seen.contains(&g) {
                seen.push(g.clone());
                queue.push(g);
            }
        }
    }
    let mut all = own;
    all.extend(seen);
    all.extend(audio_files(&folder).into_iter().filter(|f| {
        let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        line_ids.is_empty() || line_ids.contains(&stem)
    }));
    all
}

/// Where a source file is, for the records: relative to the root, or `engine/…`.
pub fn rel_of(root: &Path, engine: &Path, f: &Path) -> String {
    match f.strip_prefix(engine) {
        Ok(r) => format!("engine/{}", r.display()),
        Err(_) => f.strip_prefix(root).unwrap_or(f).display().to_string(),
    }
}

static HASHES: Mutex<Option<HashMap<PathBuf, (f64, String)>>> = Mutex::new(None);

pub fn hash_of(f: &Path) -> String {
    let m = mtime(f);
    let mut g = HASHES.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.get_or_insert_with(HashMap::new);
    if let Some((cm, h)) = c.get(f) {
        if *cm == m {
            return h.clone();
        }
    }
    let h = hex(&Sha256::digest(std::fs::read(f).unwrap_or_default()));
    c.insert(f.to_path_buf(), (m, h.clone()));
    h
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RenderRecord {
    pub made: f64,
    pub files: BTreeMap<String, String>,
}

fn renders_path(root: &VideoRoot) -> PathBuf {
    root.state_dir().join("renders.json")
}

pub fn load_renders(root: &VideoRoot) -> BTreeMap<String, RenderRecord> {
    serde_json::from_str(&read(&renders_path(root))).unwrap_or_default()
}

pub fn save_renders(root: &VideoRoot, r: &BTreeMap<String, RenderRecord>) {
    let _ = std::fs::create_dir_all(root.state_dir());
    let _ = std::fs::write(renders_path(root), serde_json::to_string_pretty(r).unwrap_or_default());
}

/// Records what `part` was rendered from (the hashes of its sources as they were when it started).
pub fn record_render(root: &VideoRoot, engine: &Path, part_id: &str, src: &[PathBuf], hashes: &HashMap<PathBuf, String>, made: f64) {
    let mut all = load_renders(root);
    all.insert(part_id.to_string(), RenderRecord { made, files: src.iter().map(|f| (rel_of(&root.path, engine, f), hashes.get(f).cloned().unwrap_or_else(|| hash_of(f)))).collect() });
    save_renders(root, &all);
}

/// Hashes of a part's sources right now (taken before a render, so an edit during it stays pending).
pub fn hashes_now(src: &[PathBuf]) -> HashMap<PathBuf, String> {
    src.iter().map(|f| (f.clone(), hash_of(f))).collect()
}

fn part_info(root: &VideoRoot, id: &str, tl: &Timeline, out: &OutputSpec, multi: bool, engine: &Path, records: &mut BTreeMap<String, RenderRecord>) -> Part {
    let folder = folder_of(id).to_string();
    let mp4 = root.path.join(&folder).join(&out.name);
    let made = if out.name.is_empty() { 0. } else { mtime(&mp4) };
    let line_ids: Vec<String> = tl.lines.iter().map(|l| l.id.clone()).collect();
    let src = sources(&root.path, engine, id, &out.page, &line_ids);
    let newest = src.iter().map(|f| mtime(f)).fold(0., f64::max);
    let texts = voice_texts(&root.path, &folder);
    let mut changed: Vec<String> = Vec::new();
    if made > 0. {
        let mut dirty = false;
        if records.get(id).map(|r| r.made) != Some(made) && made >= newest {
            records.insert(id.to_string(), RenderRecord { made, files: src.iter().map(|f| (rel_of(&root.path, engine, f), hash_of(f))).collect() });
            dirty = true;
        }
        changed = match records.get(id).filter(|r| r.made == made) {
            Some(r) => src.iter().filter(|f| r.files.get(&rel_of(&root.path, engine, f)) != Some(&hash_of(f))).map(|f| rel_of(&root.path, engine, f)).collect(),
            None => src.iter().filter(|f| mtime(f) > made).map(|f| rel_of(&root.path, engine, f)).collect(),
        };
        if dirty {
            save_renders(root, records);
        }
    }
    let short = folder.rsplit('/').next().unwrap_or(&folder).to_string();
    let first_word = |l: &LineSpec| tl.t.get(&l.id).and_then(|w| w.first()).map(|w| w.start);
    let lines = tl
        .lines
        .iter()
        .map(|l| {
            let words = tl.t.get(&l.id).cloned().unwrap_or_default();
            let start = first_word(l).or(l.at).unwrap_or(0.);
            let end = words.last().map(|w| w.end).or(l.at).unwrap_or(0.);
            Line { id: l.id.clone(), text: texts.get(&l.id).cloned().unwrap_or_else(|| words.iter().map(|w| w.word.as_str()).collect::<Vec<_>>().join(" ")), editable: texts.contains_key(&l.id), start, end, words }
        })
        .collect();
    let mut hits: Vec<(String, f64)> = tl.hits.iter().filter_map(|(k, v)| v.as_f64().filter(|t| t.is_finite()).map(|t| (k.clone(), t))).collect();
    hits.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    Part {
        dir: id.to_string(),
        folder: folder.clone(),
        page: format!("{folder}/{}", out.page),
        page_file: out.page.clone(),
        name: if multi { format!("{short} · {}", out.label.clone().unwrap_or_else(|| format!("{}×{}", out.size.0, out.size.1))) } else { short },
        mp4_name: out.name.clone(),
        duration: tl.duration.unwrap_or(0.),
        fps: tl.fps.unwrap_or(60.),
        size: out.size,
        mp4: (made > 0.).then(|| format!("{folder}/{}", out.name)),
        rendered_at: (made > 0.).then_some(made),
        updated_at: newest,
        stale: made == 0. || !changed.is_empty(),
        changed,
        lines,
        hits,
    }
}

/// The final file: join.mjs writes it; in a one-part project the part's mp4 is the final.
fn final_of(root: &Path, name: &str, parts: &[Part]) -> Option<Final> {
    let joiner = root.join(name).join("join.mjs");
    if !joiner.exists() {
        return (parts.len() == 1).then(|| Final { file: parts[0].mp4.clone(), stale: parts[0].stale, join: false });
    }
    let text = read(&joiner);
    let out = text.split(['\'', '"']).find(|s| s.ends_with(".mp4") && s.chars().all(is_word)).map(str::to_string);
    let file = out.map(|o| root.join(name).join(o));
    let made = file.as_ref().map(|f| mtime(f)).unwrap_or(0.);
    Some(Final { file: (made > 0.).then(|| file.as_ref().map(|f| f.strip_prefix(root).unwrap_or(f).display().to_string())).flatten(), stale: made == 0. || parts.iter().any(|p| p.stale || p.rendered_at.unwrap_or(0.) > made), join: true })
}

pub fn project(root: &VideoRoot, name: &str, tools: &Tools, engine: &Path) -> Result<Project, String> {
    let dirs = dirs_of(&root.path, name);
    if dirs.is_empty() {
        return Err(format!("{name} no se puede abrir en el editor (su timeline.mjs no exporta NAME ni OUTPUTS)"));
    }
    let tls = timelines(tools, engine, &dirs.iter().map(|d| root.path.join(d)).collect::<Vec<_>>());
    let mut records = load_renders(root);
    let mut parts = Vec::new();
    for d in &dirs {
        let tl = tls.get(&root.path.join(d)).cloned().unwrap_or_default();
        if let Some(e) = &tl.error {
            return Err(format!("{d}/timeline.mjs: {e}"));
        }
        let outs = tl.outputs();
        for (i, o) in outs.iter().enumerate() {
            let id = if i == 0 { d.clone() } else { format!("{d}@{}", o.page) };
            parts.push(part_info(root, &id, &tl, o, outs.len() > 1, engine, &mut records));
        }
    }
    let final_ = final_of(&root.path, name, &parts);
    Ok(Project { name: name.to_string(), parts, final_, brief: root.path.join(name).join("BRIEF.md").exists() })
}

pub fn title(name: &str) -> String {
    let t = name.replace(['-', '_'], " ");
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// `m:ss` (or `m:ss.d` with `decimals`).
pub fn clock(t: f64, decimals: usize) -> String {
    let t = t.max(0.);
    let m = (t / 60.).floor() as u64;
    let s = t - m as f64 * 60.;
    if decimals == 0 { format!("{m}:{:02}", s.floor() as u64) } else { format!("{m}:{:0w$.d$}", s, w = 3 + decimals, d = decimals) }
}

pub fn ratio(size: (u32, u32)) -> &'static str {
    let r = size.0 as f64 / size.1.max(1) as f64;
    if (r - 16. / 9.).abs() < 0.03 {
        "16:9"
    } else if (r - 9. / 16.).abs() < 0.03 {
        "9:16"
    } else if (r - 1.).abs() < 0.03 {
        "1:1"
    } else if (r - 4. / 5.).abs() < 0.03 {
        "4:5"
    } else if (r - 4. / 3.).abs() < 0.03 {
        "4:3"
    } else {
        "custom"
    }
}

// ── marks, suggestions, saved per root ─────────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ElementRef {
    pub label: String,
    pub selector: String,
}

/// A moment the user marked: a point or a range of a part, maybe an element pointed at, and what to change.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Mark {
    pub id: String,
    pub part: String,
    pub from: f64,
    pub to: Option<f64>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub element: Option<ElementRef>,
    #[serde(default)]
    pub note: String,
    /// Came from a review suggestion.
    #[serde(default)]
    pub review: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Suggestion {
    pub part: String,
    pub from: f64,
    pub to: Option<f64>,
    pub note: String,
    /// alto | medio | bajo
    pub level: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub marks: Vec<Mark>,
    /// Review suggestions not yet added or dismissed.
    #[serde(default)]
    pub suggestions: Vec<Suggestion>,
}

fn saved_path(root: &VideoRoot, name: &str) -> PathBuf {
    root.state_dir().join(format!("marks-{}.json", name.replace('/', "_")))
}

pub fn load_saved(root: &VideoRoot, name: &str) -> Saved {
    serde_json::from_str(&read(&saved_path(root, name))).unwrap_or_default()
}

pub fn save_saved(root: &VideoRoot, name: &str, s: &Saved) {
    let _ = std::fs::create_dir_all(root.state_dir());
    let _ = std::fs::write(saved_path(root, name), serde_json::to_string(s).unwrap_or_default());
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("{:x}{:x}", t, N.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats() {
        assert_eq!(clock(75.5, 0), "1:15");
        assert_eq!(clock(5.25, 1), "0:05.2");
        assert_eq!(clock(5.25, 2), "0:05.25");
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["p10", "p2", "p1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["p1", "p2", "p10"]);
    }

    #[test]
    fn voice_lines_roundtrip() {
        let src = "export const V = {\n  a: 'hola mundo',\n  b: 'it\\'s fine',\n}\n";
        let l = voice_lines(src);
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].3, "it's fine");
    }

    #[test]
    fn finds_imports() {
        let t = "import x from '../../shared/sound.mjs'; import('/engine/engine.js')";
        let found = imports(t, Path::new("/r"), Path::new("/e"), false);
        assert!(found.contains(&PathBuf::from("/r/shared/sound.mjs")));
        assert!(found.contains(&PathBuf::from("/e/engine.js")));
    }
}
