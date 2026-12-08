//! Jobs of a video root: renders (the stale parts, then the project's join.mjs), edits sent to a
//! Claude terminal (files and frames saved before, changes detected after, undo), reviews and
//! voice retakes. State: `<root>/.studio/jobs.json` and one folder per job.
//!
//! Nothing here talks to Claude directly: an edit or a review writes a prompt file and the editor
//! sends it to a real Claude Code terminal (`Job::prompt_file`, `sent`). Claude's work is seen
//! through the files it changes (and `suggestions.json` for a review).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use futures::channel::mpsc::UnboundedSender;
use serde::{Deserialize, Serialize};

use super::model::{self, Mark, Part, Project, Suggestion, VideoRoot};
use super::render::{self, Ctx};
use super::server::FileServer;
use super::tools::Tools;

/// What jobs and the preview need of a root: its tools, the engine folder and the file server.
pub struct Backend {
    pub root: VideoRoot,
    pub tools: Tools,
    pub engine: PathBuf,
    pub server: FileServer,
}

impl Backend {
    pub fn new(root: VideoRoot) -> Result<Arc<Backend>, String> {
        let engine = super::engine::ensure();
        let tools = Tools::locate();
        let server = FileServer::start(root.path.clone(), engine.clone(), tools.clone()).map_err(|e| format!("servidor local: {e}"))?;
        Ok(Arc::new(Backend { root, tools, engine, server }))
    }

    pub fn project(&self, name: &str) -> Result<Project, String> {
        model::project(&self.root, name, &self.tools, &self.engine)
    }

    fn render_part(&self, p: &Part) -> render::Part {
        render::Part { dir: self.root.path.join(&p.folder), page: p.page_file.clone(), name: p.mp4_name.clone(), size: p.size, fps: p.fps, duration: p.duration }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Render,
    Claude,
    Review,
    Voice,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    pub mark: usize,
    pub part: String,
    pub t: f64,
    /// Relative to the root.
    pub before: String,
    pub after: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: Kind,
    pub project: String,
    pub status: Status,
    #[serde(default)]
    pub log: Vec<String>,
    pub created_at: f64,
    #[serde(default)]
    pub started_at: Option<f64>,
    #[serde(default)]
    pub ended_at: Option<f64>,
    #[serde(default)]
    pub error: Option<String>,
    // render
    #[serde(default)]
    pub parts: Option<Vec<String>>,
    #[serde(default)]
    pub final_: bool,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub step: usize,
    #[serde(default)]
    pub progress: Option<f64>,
    #[serde(default)]
    pub output: Option<String>,
    // claude / review
    #[serde(default)]
    pub marks: Vec<Mark>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub changed: Vec<String>,
    #[serde(default)]
    pub frames: Vec<Frame>,
    #[serde(default)]
    pub undone: Option<f64>,
    #[serde(default)]
    pub snapshot: Vec<String>,
    /// Prompt written for the Claude terminal, and whether it was sent.
    #[serde(default)]
    pub prompt_file: Option<PathBuf>,
    #[serde(default)]
    pub sent: bool,
    // review
    #[serde(default)]
    pub part: Option<String>,
    #[serde(default)]
    pub suggestions: Vec<Suggestion>,
    // voice
    #[serde(default)]
    pub line: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub voice_backup: Option<(String, String)>,
}

impl Job {
    pub fn live(&self) -> bool {
        matches!(self.status, Status::Queued | Status::Running)
    }

    fn new(kind: Kind, project: &str) -> Job {
        Job {
            id: model::new_id(),
            kind,
            project: project.to_string(),
            status: Status::Queued,
            log: Vec::new(),
            created_at: now_ms(),
            started_at: None,
            ended_at: None,
            error: None,
            parts: None,
            final_: false,
            steps: Vec::new(),
            step: 0,
            progress: None,
            output: None,
            marks: Vec::new(),
            note: String::new(),
            model: String::new(),
            changed: Vec::new(),
            frames: Vec::new(),
            undone: None,
            snapshot: Vec::new(),
            prompt_file: None,
            sent: false,
            part: None,
            suggestions: Vec::new(),
            line: None,
            text: None,
            before: None,
            voice_backup: None,
        }
    }
}

pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.).unwrap_or(0.)
}

#[derive(Clone)]
pub struct Jobs {
    backend: Arc<Backend>,
    jobs: Arc<Mutex<Vec<Job>>>,
    cancels: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    render_busy: Arc<AtomicBool>,
    /// One voice take at a time.
    voice_lock: Arc<Mutex<()>>,
    ping: UnboundedSender<()>,
}

const TEXT_EXTS: &[&str] = &["html", "mjs", "js", "md", "json", "css"];
const SKIP: &[&str] = &["shared", "studio", "out", "node_modules", "audio", "avatars", "footage", "stills"];

impl Jobs {
    pub fn load(backend: Arc<Backend>, ping: UnboundedSender<()>) -> Jobs {
        let path = backend.root.state_dir().join("jobs.json");
        let mut jobs: Vec<Job> = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        for j in &mut jobs {
            if j.live() {
                j.status = Status::Stopped;
            }
        }
        Jobs { backend, jobs: Arc::new(Mutex::new(jobs)), cancels: Arc::default(), render_busy: Arc::default(), voice_lock: Arc::default(), ping }
    }

    pub fn backend(&self) -> &Arc<Backend> {
        &self.backend
    }

    /// Jobs of a project, newest first.
    pub fn list(&self, project: &str) -> Vec<Job> {
        let mut v: Vec<Job> = self.lock().iter().filter(|j| j.project == project).cloned().collect();
        v.sort_by(|a, b| b.created_at.partial_cmp(&a.created_at).unwrap_or(std::cmp::Ordering::Equal));
        v
    }

    pub fn get(&self, id: &str) -> Option<Job> {
        self.lock().iter().find(|j| j.id == id).cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Job>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes a job and tells the editor (and saves, keeping the last 80).
    fn update(&self, id: &str, f: impl FnOnce(&mut Job)) {
        {
            let mut g = self.lock();
            if let Some(j) = g.iter_mut().find(|j| j.id == id) {
                f(j);
            }
            let n = g.len();
            if n > 80 {
                g.drain(..n - 80);
            }
            let _ = std::fs::create_dir_all(self.backend.root.state_dir());
            let _ = std::fs::write(self.backend.root.state_dir().join("jobs.json"), serde_json::to_string(&*g).unwrap_or_default());
        }
        let _ = self.ping.unbounded_send(());
    }

    fn log(&self, id: &str, line: impl Into<String>) {
        let line = line.into();
        self.update(id, move |j| {
            j.log.push(line);
            if j.log.len() > 400 {
                j.log.remove(0);
            }
        });
    }

    fn insert(&self, job: Job) -> String {
        let id = job.id.clone();
        self.lock().push(job);
        self.update(&id, |_| {});
        id
    }

    fn cancel_flag(&self, id: &str) -> Arc<AtomicBool> {
        self.cancels.lock().unwrap_or_else(|e| e.into_inner()).entry(id.to_string()).or_default().clone()
    }

    fn stopped(&self, id: &str) -> bool {
        self.cancel_flag(id).load(Ordering::Relaxed)
    }

    fn begin(&self, id: &str) {
        self.update(id, |j| {
            j.status = Status::Running;
            j.started_at = Some(now_ms());
        });
    }

    fn finish(&self, id: &str, result: Result<(), String>) {
        let stopped = self.stopped(id);
        self.update(id, |j| {
            j.ended_at = Some(now_ms());
            match result {
                _ if stopped => j.status = Status::Stopped,
                Ok(()) => j.status = Status::Done,
                Err(e) => {
                    j.status = Status::Failed;
                    j.log.push(format!("✕ {e}"));
                    j.error = Some(e);
                }
            }
        });
    }

    pub fn stop(&self, id: &str) {
        self.cancel_flag(id).store(true, Ordering::Relaxed);
        self.update(id, |j| {
            if j.live() {
                j.status = Status::Stopped;
                j.ended_at = Some(now_ms());
            }
        });
    }

    /// Hides a finished job from the history.
    pub fn dismiss(&self, id: &str) {
        self.lock().retain(|j| j.id != id || j.live());
        self.update("", |_| {});
    }

    fn ctx<'a>(&'a self, cancel: &'a AtomicBool) -> Ctx<'a> {
        Ctx { server: &self.backend.server, root: &self.backend.root.path, engine: &self.backend.engine, tools: &self.backend.tools, cancel }
    }

    // ── render ─────────────────────────────────────────────────────────────────────────────────

    /// Renders `parts` (None: the stale ones) and, with `final_`, joins them.
    pub fn render(&self, project: &str, parts: Option<Vec<String>>, final_: bool) -> String {
        let mut job = Job::new(Kind::Render, project);
        job.parts = parts;
        job.final_ = final_;
        let id = self.insert(job);
        self.pump_render();
        id
    }

    /// Starts the oldest queued render when the lane is free.
    fn pump_render(&self) {
        if self.render_busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let next = self.lock().iter().find(|j| j.kind == Kind::Render && j.status == Status::Queued).map(|j| j.id.clone());
        let Some(id) = next else {
            self.render_busy.store(false, Ordering::SeqCst);
            return;
        };
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("video-render".into()).spawn(move || {
            me.begin(&id);
            let r = me.run_render(&id);
            me.finish(&id, r);
            me.render_busy.store(false, Ordering::SeqCst);
            me.pump_render();
        });
        if spawned.is_err() {
            self.render_busy.store(false, Ordering::SeqCst);
        }
    }

    fn run_render(&self, id: &str) -> Result<(), String> {
        let job = self.get(id).ok_or("trabajo perdido")?;
        let cancel = self.cancel_flag(id);
        let b = &self.backend;
        let project = b.project(&job.project)?;
        let parts: Vec<&Part> = match &job.parts {
            Some(ids) => project.parts.iter().filter(|p| ids.contains(&p.dir)).collect(),
            None => project.parts.iter().filter(|p| p.stale).collect(),
        };
        let join = job.final_ && project.final_.as_ref().is_some_and(|f| f.join);
        let steps: Vec<String> = parts.iter().map(|p| p.name.clone()).chain(join.then(|| "unir".to_string())).collect();
        self.update(id, |j| j.steps = steps);
        self.log(id, if parts.is_empty() { "Todas las partes están al día".to_string() } else { format!("Partes: {}", parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")) });
        let miss = b.tools.missing();
        if !miss.is_empty() && !parts.is_empty() {
            return Err(format!("falta instalar: {}", miss.join(", ")));
        }
        for (i, part) in parts.iter().enumerate() {
            self.update(id, |j| {
                j.step = i;
                j.progress = Some(0.);
            });
            self.log(id, format!("▸ {}", part.name));
            let line_ids: Vec<String> = part.lines.iter().map(|l| l.id.clone()).collect();
            let src = model::sources(&b.root.path, &b.engine, &part.dir, &part.page_file, &line_ids);
            let before = model::hashes_now(&src);
            let rp = b.render_part(part);
            let ctx = self.ctx(&cancel);
            let me = self.clone();
            let me2 = self.clone();
            let (id1, id2) = (id.to_string(), id.to_string());
            let mut last = 0u32;
            render::render(
                &ctx,
                &rp,
                &mut |done, total| {
                    if done == total || done >= last + 15 {
                        last = done;
                        me.update(&id1, |j| j.progress = Some(done as f64 / total.max(1) as f64));
                    }
                },
                &mut |l| {
                    if !l.trim().is_empty() && !l.contains("404") {
                        me2.log(&id2, l.trim());
                    }
                },
            )?;
            let made = model::mtime(&b.root.path.join(&part.folder).join(&part.mp4_name));
            model::record_render(&b.root, &b.engine, &part.dir, &src, &before, made);
        }
        if join {
            self.update(id, |j| {
                j.step = parts.len();
                j.progress = None;
            });
            self.log(id, "▸ unir las partes");
            let out = crate::sys::command(&b.tools.node).arg(Path::new(&job.project).join("join.mjs")).current_dir(&b.root.path).env("PATH", b.tools.path_env()).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
            if !out.status.success() {
                return Err(format!("join.mjs terminó con error: {}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")));
            }
        }
        let after = b.project(&job.project)?;
        let output = if job.final_ { after.final_.and_then(|f| f.file) } else { job.parts.as_ref().filter(|p| p.len() == 1).and_then(|p| after.parts.iter().find(|x| x.dir == p[0]).and_then(|x| x.mp4.clone())) };
        self.update(id, |j| {
            j.progress = Some(1.);
            j.output = output;
        });
        Ok(())
    }

    // ── stills ─────────────────────────────────────────────────────────────────────────────────

    fn stills(&self, id: &str, part: &Part, times: &[f64], into: &Path, numbered: bool) -> Result<(), String> {
        let cancel = self.cancel_flag(id);
        let ctx = self.ctx(&cancel);
        render::stills(&ctx, &self.backend.render_part(part), times, into, numbered).map(|_| ())
    }

    // ── edits sent to Claude ───────────────────────────────────────────────────────────────────

    /// Saves the files and the frames of the marks, writes the prompt; the editor sends it to the
    /// terminal when `prompt_file` shows up. Afterwards the files are watched for Claude's changes.
    pub fn edit(&self, project: &str, marks: Vec<Mark>, note: &str, model: &str) -> String {
        let mut job = Job::new(Kind::Claude, project);
        job.marks = marks;
        job.note = note.to_string();
        job.model = model.to_string();
        let id = self.insert(job);
        self.begin(&id);
        let me = self.clone();
        let id2 = id.clone();
        let _ = std::thread::Builder::new().name("video-edit".into()).spawn(move || {
            if let Err(e) = me.prepare_edit(&id2) {
                me.finish(&id2, Err(e));
                return;
            }
            me.watch(&id2);
        });
        id
    }

    fn state_of(&self, id: &str) -> PathBuf {
        self.backend.root.state_dir().join(id)
    }

    fn prepare_edit(&self, id: &str) -> Result<(), String> {
        let job = self.get(id).ok_or("trabajo perdido")?;
        let b = &self.backend;
        let project = b.project(&job.project)?;
        let dirs: Vec<String> = job.marks.iter().map(|m| model::folder_of(&m.part).to_string()).collect();
        let files = self.snapshot(id, &job.project, &dirs);
        self.update(id, |j| j.snapshot = files);
        self.log(id, "Sacando los cuadros de las marcas…");
        let frames = self.mark_frames(id, &project, &job.marks)?;
        self.update(id, |j| j.frames = frames);
        let prompt = self.edit_prompt(id, &project)?;
        self.write_prompt(id, &prompt)
    }

    fn write_prompt(&self, id: &str, text: &str) -> Result<(), String> {
        let dir = self.state_of(id);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = dir.join("prompt.md");
        std::fs::write(&file, text).map_err(|e| e.to_string())?;
        self.update(id, |j| j.prompt_file = Some(file));
        Ok(())
    }

    /// The editor sent the prompt to the terminal.
    pub fn mark_sent(&self, id: &str) {
        self.update(id, |j| {
            j.sent = true;
            j.log.push("Enviado a la terminal de Claude. Cuando cambie archivos, se sacan los cuadros de después.".into());
        });
    }

    /// Copies the text files Claude may touch (the parts, the project's own files, shared).
    fn snapshot(&self, id: &str, project: &str, dirs: &[String]) -> Vec<String> {
        let root = &self.backend.root.path;
        let keep = self.state_of(id).join("files");
        let mut files: Vec<String> = Vec::new();
        let take = |dir: &str, deep: bool, files: &mut Vec<String>| {
            fn walk(root: &Path, dir: &str, deep: bool, files: &mut Vec<String>) {
                for e in std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let rel = format!("{dir}/{name}");
                    let ft = e.file_type();
                    if ft.as_ref().is_ok_and(|t| t.is_file()) && Path::new(&name).extension().and_then(|x| x.to_str()).is_some_and(|x| TEXT_EXTS.contains(&x)) {
                        files.push(rel);
                    } else if deep && ft.is_ok_and(|t| t.is_dir()) && !SKIP.contains(&name.as_str()) && !name.starts_with('.') {
                        walk(root, &rel, false, files);
                    }
                }
            }
            walk(root, dir, deep, files);
        };
        let mut seen: Vec<&String> = Vec::new();
        for d in dirs {
            if !seen.contains(&d) {
                seen.push(d);
                take(d, true, &mut files);
            }
        }
        if !dirs.iter().any(|d| d == project) {
            take(project, false, &mut files);
        }
        if root.join("shared").is_dir() {
            take("shared", false, &mut files);
        }
        files.sort();
        files.dedup();
        files.retain(|f| {
            let to = keep.join(f);
            to.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) && std::fs::copy(root.join(f), to).is_ok()
        });
        files
    }

    fn changed_files(&self, job: &Job) -> Vec<String> {
        let root = &self.backend.root.path;
        let keep = self.state_of(&job.id).join("files");
        job.snapshot.iter().filter(|f| std::fs::read(root.join(f)).ok() != std::fs::read(keep.join(f)).ok()).cloned().collect()
    }

    /// Frames of every mark: when to look at a mark is a point, or the start, middle and end of a range.
    fn mark_frames(&self, id: &str, project: &Project, marks: &[Mark]) -> Result<Vec<Frame>, String> {
        let mut by_part: Vec<(String, Vec<f64>)> = Vec::new();
        for m in marks {
            for t in moments(m) {
                match by_part.iter_mut().find(|(p, _)| *p == m.part) {
                    Some((_, ts)) => {
                        if !ts.contains(&t) {
                            ts.push(t)
                        }
                    }
                    None => by_part.push((m.part.clone(), vec![t])),
                }
            }
        }
        for (pid, ts) in &by_part {
            let part = project.parts.iter().find(|p| &p.dir == pid).ok_or_else(|| format!("no existe la parte {pid}"))?;
            self.stills(id, part, ts, &self.state_of(id).join("before").join(pid), false)?;
        }
        Ok(marks.iter().enumerate().flat_map(|(i, m)| moments(m).into_iter().map(move |t| Frame { mark: i, part: m.part.clone(), t, before: format!(".studio/{id}/before/{}/{t:.2}.png", m.part), after: None })).collect())
    }

    /// Polls the files Claude edits; once they stop changing, takes the frames after and finishes.
    fn watch(&self, id: &str) {
        let mut quiet_since: Option<std::time::Instant> = None;
        let mut last: Vec<String> = Vec::new();
        loop {
            std::thread::sleep(Duration::from_secs(2));
            let Some(job) = self.get(id) else { return };
            if !job.live() || self.stopped(id) {
                return;
            }
            if !job.sent {
                continue;
            }
            let now = self.changed_files(&job);
            if now.is_empty() {
                continue;
            }
            if now != last {
                last = now;
                quiet_since = Some(std::time::Instant::now());
                continue;
            }
            if quiet_since.is_some_and(|q| q.elapsed() >= Duration::from_secs(10)) {
                break;
            }
        }
        self.finish_edit(id);
    }

    /// "Listo" (or the files settled): frames after the edit, and done.
    pub fn finish_edit(&self, id: &str) {
        let r = (|| -> Result<(), String> {
            let job = self.get(id).ok_or("trabajo perdido")?;
            let changed = self.changed_files(&job);
            self.update(id, |j| j.changed = changed.clone());
            if changed.is_empty() {
                self.log(id, "Claude no cambió archivos");
                return Ok(());
            }
            self.log(id, "Sacando los cuadros de después…");
            let project = self.backend.project(&job.project)?;
            let mut frames = job.frames.clone();
            for (pid, ts) in group(&frames) {
                let Some(part) = project.parts.iter().find(|p| p.dir == pid) else { continue };
                self.stills(id, part, &ts, &self.state_of(id).join("after").join(&pid), false)?;
            }
            let stamp = now_ms() as u64;
            for f in &mut frames {
                f.after = Some(format!(".studio/{id}/after/{}/{:.2}.png?v={stamp}", f.part, f.t));
            }
            self.update(id, |j| j.frames = frames);
            Ok(())
        })();
        self.finish(id, r);
    }

    /// Puts the files back as they were before the edit (or the voice line as it was).
    pub fn undo(&self, id: &str) -> Result<(), String> {
        let job = self.get(id).ok_or("trabajo perdido")?;
        let root = &self.backend.root.path;
        match (&job.kind, &job.voice_backup) {
            (Kind::Claude, _) if !job.snapshot.is_empty() => {
                let keep = self.state_of(id).join("files");
                for f in &job.snapshot {
                    if std::fs::read(root.join(f)).ok() != std::fs::read(keep.join(f)).ok() {
                        std::fs::copy(keep.join(f), root.join(f)).map_err(|e| e.to_string())?;
                    }
                }
            }
            (Kind::Voice, Some((dir, file))) => {
                let keep = self.state_of(id).join("voice");
                std::fs::copy(keep.join("voices.mjs"), root.join(file)).map_err(|e| e.to_string())?;
                let line = job.line.clone().unwrap_or_default();
                for ext in ["mp3", "json"] {
                    let from = keep.join(format!("{line}.{ext}"));
                    if from.exists() {
                        let _ = std::fs::copy(from, root.join(dir).join(format!("{line}.{ext}")));
                    }
                }
            }
            _ => return Err("este trabajo no se deshace".into()),
        }
        self.update(id, |j| {
            j.undone = Some(now_ms());
            j.log.push("↶ Deshecho: los archivos volvieron a como estaban".into());
        });
        Ok(())
    }

    // ── review ─────────────────────────────────────────────────────────────────────────────────

    /// A contact sheet of the part; Claude (in the terminal) writes what to fix in `suggestions.json`.
    pub fn review(&self, project: &str, part: &str, note: &str, model: &str) -> String {
        let mut job = Job::new(Kind::Review, project);
        job.part = Some(part.to_string());
        job.note = note.to_string();
        job.model = model.to_string();
        let id = self.insert(job);
        self.begin(&id);
        let me = self.clone();
        let id2 = id.clone();
        let _ = std::thread::Builder::new().name("video-review".into()).spawn(move || {
            if let Err(e) = me.prepare_review(&id2) {
                return me.finish(&id2, Err(e));
            }
            let out = me.state_of(&id2).join("suggestions.json");
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let Some(job) = me.get(&id2) else { return };
                if !job.live() || me.stopped(&id2) {
                    return;
                }
                if let Ok(text) = std::fs::read_to_string(&out) {
                    if let Some(list) = parse_suggestions(&text, job.part.as_deref().unwrap_or("")) {
                        me.log(&id2, if list.is_empty() { "No encontró nada que arreglar".to_string() } else { format!("{} cosas por mejorar", list.len()) });
                        me.update(&id2, |j| j.suggestions = list);
                        return me.finish(&id2, Ok(()));
                    }
                }
            }
        });
        id
    }

    fn prepare_review(&self, id: &str) -> Result<(), String> {
        let job = self.get(id).ok_or("trabajo perdido")?;
        let b = &self.backend;
        let project = b.project(&job.project)?;
        let pid = job.part.clone().unwrap_or_default();
        let part = project.parts.iter().find(|p| p.dir == pid).ok_or("no existe esa parte")?;
        let (w, h) = part.size;
        let cols: u32 = if h > w { 6 } else { 5 };
        let rows = ((part.duration / 3. / cols as f64).round() as u32).clamp(2, 6);
        let n = cols * rows;
        let times: Vec<f64> = (0..n).map(|i| ((i as f64 + 0.5) * part.duration / n as f64 * 100.).round() / 100.).collect();
        self.log(id, format!("Sacando {n} cuadros de {}…", part.name));
        let dir = self.state_of(id).join("sheet");
        self.stills(id, part, &times, &dir, true)?;
        let sheet = self.state_of(id).join("sheet.png");
        let scale = if h > w { 270 } else { 384 };
        let ok = crate::sys::command(&b.tools.ffmpeg)
            .args(["-y", "-v", "error", "-framerate", "1", "-i"])
            .arg(dir.join("%03d.png"))
            .args(["-vf", &format!("scale={scale}:-2,tile={cols}x{rows}:padding=6:color=white"), "-frames:v", "1"])
            .arg(&sheet)
            .env("PATH", b.tools.path_env())
            .stdin(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return Err("ffmpeg no pudo armar la hoja de contacto".into());
        }
        let script: String = part.lines.iter().map(|l| format!("{} {}–{}: {}\n", l.id, secs(l.start), secs(l.end), l.text)).collect();
        let rel = format!(".studio/{id}");
        let still = self.still_command(part, &format!("{rel}/extra"));
        let prompt = format!(
            "Revisa la parte {pid} de un video ({w}×{h}, dura {} s) como un editor exigente antes de publicarlo.\n\nCarpeta de trabajo: {root}\nLee ~/.claude/videos.md (reglas, zona segura). Página: {page}.\nHoja de contacto: {rel}/sheet.png — {n} cuadros en {cols} columnas, de izquierda a derecha y de arriba abajo, en estos segundos: {times}.\nCada cuadro a tamaño real está en {rel}/sheet/001.png, 002.png… (mismo orden): míralos cuando necesites detalle. Puedes sacar otros con: {still} <t>…\n\nGuion con tiempos:\n{script}\nBusca lo que un espectador notaría: texto fuera de la zona segura, cortado, superpuesto o ilegible; pantallas vacías o momentos lentos; lo que se ve no corresponde a lo que se dice o llega tarde; errores de texto o cifras; transiciones bruscas; algo que se ve barato.\n{extra}No edites ningún archivo del video.\n\nCuando termines, escribe el resultado en el archivo {rel}/suggestions.json (solo JSON, sin texto alrededor): una lista (máximo 8, lo más importante primero) de objetos {{\"from\": segundos, \"to\": segundos, \"note\": \"qué cambiar, en una frase de máximo 14 palabras\", \"level\": \"alto\" | \"medio\" | \"bajo\"}}. Si todo está bien, escribe [].\nDespués responde en una frase.\n",
            part.duration,
            root = b.root.path.display(),
            page = part.page,
            times = times.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", "),
            extra = if job.note.trim().is_empty() { String::new() } else { format!("Pon atención especial a: {}\n", job.note.trim()) },
        );
        self.write_prompt(id, &prompt)
    }

    // ── voice retake ───────────────────────────────────────────────────────────────────────────

    /// Rewrites a narrator line in voices.mjs and takes it again (`node voices.mjs <line>`).
    pub fn voice(&self, project: &str, part: &str, line: &str, text: &str) -> String {
        let mut job = Job::new(Kind::Voice, project);
        job.part = Some(part.to_string());
        job.line = Some(line.to_string());
        job.text = Some(text.to_string());
        let id = self.insert(job);
        let me = self.clone();
        let id2 = id.clone();
        let _ = std::thread::Builder::new().name("video-voice".into()).spawn(move || {
            let _lane = me.voice_lock.lock().unwrap_or_else(|e| e.into_inner());
            me.begin(&id2);
            let r = me.run_voice(&id2);
            me.finish(&id2, r);
        });
        id
    }

    fn run_voice(&self, id: &str) -> Result<(), String> {
        let job = self.get(id).ok_or("trabajo perdido")?;
        let b = &self.backend;
        let root = &b.root.path;
        let folder = model::folder_of(job.part.as_deref().unwrap_or("")).to_string();
        let line = job.line.clone().unwrap_or_default();
        let text = job.text.clone().unwrap_or_default();
        let file = model::voices_file(root, &folder).ok_or("esta parte no tiene voices.mjs")?;
        let keep = self.state_of(id).join("voice");
        std::fs::create_dir_all(&keep).map_err(|e| e.to_string())?;
        std::fs::copy(&file, keep.join("voices.mjs")).map_err(|e| e.to_string())?;
        let (_, before) = model::set_voice_text(root, &folder, &line, &text)?;
        let audio = [root.join(&folder).join("audio"), root.join(&folder).join("../audio")].into_iter().find(|d| d.is_dir());
        if let Some(a) = &audio {
            for ext in ["mp3", "json"] {
                let f = a.join(format!("{line}.{ext}"));
                if f.exists() {
                    let _ = std::fs::copy(&f, keep.join(format!("{line}.{ext}")));
                    let _ = std::fs::remove_file(&f);
                }
            }
        }
        let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).display().to_string();
        self.update(id, |j| {
            j.before = Some(before.clone());
            j.voice_backup = Some((audio.as_ref().map(|a| rel(a)).unwrap_or_default(), rel(&file)));
        });
        self.log(id, format!("«{text}»"));
        let out = crate::sys::command(&b.tools.node).arg(&file).arg(&line).current_dir(root).env("PATH", b.tools.path_env()).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
        for l in String::from_utf8_lossy(&out.stdout).lines().chain(String::from_utf8_lossy(&out.stderr).lines()) {
            if !l.trim().is_empty() {
                self.log(id, l.trim());
            }
        }
        if !out.status.success() {
            return Err("voices.mjs terminó con error".into());
        }
        Ok(())
    }

    // ── prompts ────────────────────────────────────────────────────────────────────────────────

    /// The command Claude runs to take still frames of a part (this app, in CLI mode).
    fn still_command(&self, part: &Part, into: &str) -> String {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "juan-terminal".into());
        let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let page = if part.dir.contains('@') { format!(" --page {}", part.page_file) } else { String::new() };
        format!("{} --video-still {}{page} --into {}", q(&exe), q(&part.folder), q(into))
    }

    fn edit_prompt(&self, id: &str, project: &Project) -> Result<String, String> {
        let job = self.get(id).ok_or("trabajo perdido")?;
        let root = &self.backend.root.path;
        let mut groups: Vec<(String, Vec<(usize, &Mark)>)> = Vec::new();
        for (i, m) in job.marks.iter().enumerate() {
            match groups.iter_mut().find(|(p, _)| *p == m.part) {
                Some((_, v)) => v.push((i + 1, m)),
                None => groups.push((m.part.clone(), vec![(i + 1, m)])),
            }
        }
        let mut blocks = Vec::new();
        for (dir, marks) in &groups {
            let part = project.parts.iter().find(|p| &p.dir == dir).ok_or_else(|| format!("no existe la parte {dir}"))?;
            let folder = model::folder_of(dir);
            let mut s = format!(
                "### {dir} · {}×{} · dura {} s\nArchivos: {} (escena), {folder}/timeline.mjs (voz y momentos clave), {folder}/music.mjs (música)\nCuadros fijos: {} <t> <t>… (quedan en <carpeta de --into>/<t>.png; usa --into {folder}/out/stills)\n\n",
                part.size.0, part.size.1, part.duration, part.page, self.still_command(part, &format!("{folder}/out/stills"))
            );
            let items: Vec<String> = marks
                .iter()
                .map(|(n, m)| {
                    let said: Vec<(&str, &str)> = part.lines.iter().flat_map(|l| l.words.iter().map(move |w| (l.id.as_str(), w.word.as_str(), w.start, w.end))).filter(|(_, _, s, e)| *e >= m.from - 0.25 && *s <= m.to.unwrap_or(m.from) + 0.25).map(|(l, w, _, _)| (l, w)).collect();
                    let mut lines = vec![format!("{n}. {}", match m.to {
                        Some(to) => format!("de {} a {}", secs(m.from), secs(to)),
                        None => format!("en {}", secs(m.from)),
                    })];
                    match (&m.element, m.x, m.y) {
                        (Some(e), Some(x), Some(y)) => lines.push(format!("   Señaló: {} (selector {}) en x={}, y={} del cuadro", e.label, e.selector, x.round(), y.round())),
                        (None, Some(x), Some(y)) => lines.push(format!("   Señaló el punto x={}, y={} del cuadro", x.round(), y.round())),
                        _ => {}
                    }
                    if said.is_empty() {
                        lines.push("   Sin narración en ese momento".into());
                    } else {
                        let mut ids: Vec<&str> = said.iter().map(|(l, _)| *l).collect();
                        ids.dedup();
                        lines.push(format!("   Narrador ({}): «{}»", ids.join(", "), said.iter().map(|(_, w)| *w).collect::<Vec<_>>().join(" ")));
                    }
                    lines.push(format!("   Cuadros de hoy: {}", moments(m).iter().map(|t| format!(".studio/{id}/before/{dir}/{t:.2}.png")).collect::<Vec<_>>().join(", ")));
                    let ask = if !m.note.trim().is_empty() { m.note.trim().to_string() } else if !job.note.trim().is_empty() { job.note.trim().to_string() } else { "revisa ese momento y mejóralo según las reglas".into() };
                    lines.push(format!("   Pedido: {ask}"));
                    lines.join("\n")
                })
                .collect();
            s.push_str(&items.join("\n\n"));
            blocks.push(s);
        }
        let shared = root.join("shared").join("README.md").exists();
        Ok(format!(
            "Editas un video hecho en HTML determinista: cada página expone seek(t), t en segundos desde el inicio de esa parte.\nCarpeta de trabajo: {root} (los caminos de abajo son relativos a ella).\n\nAntes de tocar nada lee ~/.claude/videos.md{brief}{shared_md}, y la página de cada parte marcada. El motor (engine.js, sound.mjs, fuentes) está en {engine}: las páginas lo cargan con /engine/…; no lo edites.\n\nReglas:\n- Cambia solo lo que se pide, en las partes marcadas. No toques otras partes ni archivos existentes de shared/ (sí puedes agregar uno nuevo si de verdad se reutiliza).\n- Si mueves tiempos, revisa que lo que viene después siga sincronizado con la voz (timeline.mjs: LINES, HITS).\n- Verifica con cuadros fijos (el comando de cada parte está arriba), una tanda chica a la vez, y míralos con Read. Revisa la zona segura y que nada se corte ni se superponga.\n- Nunca renderices el mp4, no corras music.mjs, no uses git: el render lo hace el editor de video.\n- Tienes red: si el pedido trae un link o una referencia, bájala con curl (o WebFetch) a la carpeta de la parte (p. ej. <parte>/assets/) y mírala con Read. Imágenes: ffmpeg o sips para convertir o recortar.\n- Al terminar responde en español, en una o dos frases sin títulos ni listas: qué cambiaste (con segundos) y lo que no pudiste resolver.\n\n{general}Marcas:\n\n{marks}\n",
            root = root.display(),
            engine = self.backend.engine.display(),
            brief = if project.brief { format!(", {}/BRIEF.md", job.project) } else { String::new() },
            shared_md = if shared { " y shared/README.md" } else { "" },
            general = if job.note.trim().is_empty() { String::new() } else { format!("Pedido general: {}\n\n", job.note.trim()) },
            marks = blocks.join("\n\n"),
        ))
    }
}

/// `12.34 s`
fn secs(t: f64) -> String {
    format!("{t:.2} s")
}

/// When to look at a mark: a point, or the start, middle and end of a range.
pub fn moments(m: &Mark) -> Vec<f64> {
    match m.to {
        Some(to) if to - m.from > 0.3 => vec![m.from, (m.from + to) / 2., to],
        _ => vec![m.from],
    }
}

fn group(frames: &[Frame]) -> Vec<(String, Vec<f64>)> {
    let mut out: Vec<(String, Vec<f64>)> = Vec::new();
    for f in frames {
        match out.iter_mut().find(|(p, _)| *p == f.part) {
            Some((_, ts)) => {
                if !ts.contains(&f.t) {
                    ts.push(f.t)
                }
            }
            None => out.push((f.part.clone(), vec![f.t])),
        }
    }
    out
}

/// The JSON list Claude wrote (maybe inside a ```json fence).
fn parse_suggestions(text: &str, part: &str) -> Option<Vec<Suggestion>> {
    let body = text.trim();
    let body = body.strip_prefix("```json").or_else(|| body.strip_prefix("```")).map(|b| b.trim_end_matches("```")).unwrap_or(body);
    let v: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    let list = v.as_array()?;
    Some(
        list.iter()
            .filter_map(|s| {
                let from = s["from"].as_f64()?;
                let to = s["to"].as_f64().filter(|t| *t > from);
                Some(Suggestion { part: part.to_string(), from, to, note: s["note"].as_str()?.to_string(), level: s["level"].as_str().unwrap_or("medio").to_string() })
            })
            .take(8)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_parse() {
        let t = "```json\n[{\"from\": 1.5, \"to\": 3, \"note\": \"más grande\", \"level\": \"alto\"}, {\"from\": 9, \"note\": \"x\"}]\n```";
        let l = parse_suggestions(t, "p").expect("list");
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].to, Some(3.));
        assert_eq!(l[1].level, "medio");
        assert!(parse_suggestions("nada", "p").is_none());
        assert_eq!(parse_suggestions("[]", "p").map(|l| l.len()), Some(0));
    }

    #[test]
    fn moments_of_a_range() {
        let m = Mark { id: "a".into(), part: "p".into(), from: 2., to: Some(4.), x: None, y: None, element: None, note: String::new(), review: false };
        assert_eq!(moments(&m), vec![2., 3., 4.]);
        assert_eq!(moments(&Mark { to: None, ..m }), vec![2.]);
    }
}
