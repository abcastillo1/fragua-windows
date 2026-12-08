//! The video editor view (Fragua's "video mode"): a library of the project's videos, and the
//! studio of one video: parts, the preview stage (native WKWebView), transport, timeline, script,
//! marks and the AI side. Edits and reviews go to a real Claude terminal through `EditorEvent`.
//! This file holds the state and the logic; `library_ui.rs` and `studio_ui.rs` draw it.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Subscription, Task, prelude::*};

use super::engine;
use super::jobs::{Backend, Job, Jobs};
use super::model::{self, LibraryItem, Mark, Part, Project, Saved, VideoRoot};
use super::tools::Tools;
use super::webview::Stage;
use crate::text_area::{TextArea, TextAreaEvent};
use crate::text_input::TextInput;

pub enum EditorEvent {
    /// Back to the IDE.
    Exit,
    /// A prompt for a Claude terminal (a file the terminal reads), to run in `cwd`.
    SendToClaude { prompt: PathBuf, cwd: PathBuf, model: String, label: String },
    Notice(String),
    /// A studio was opened: its panel (marks, AI) goes to the dock.
    StudioOpened,
}

impl EventEmitter<EditorEvent> for VideoEditor {}

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Edit,
    History,
}

pub enum Dialog {
    Trash { root: usize, name: String },
    Rename { root: usize, name: String, input: Entity<TextInput>, _sub: Subscription },
    Render { selected: HashSet<String>, join: bool },
    Compare(String),
    Shortcuts,
}

pub struct LibMenu {
    pub pos: gpui::Point<Pixels>,
    pub root: usize,
    pub item: LibraryItem,
}

pub struct MarkInput {
    pub input: Entity<TextInput>,
    pub(super) _sub: Subscription,
}

pub struct Studio {
    pub root: VideoRoot,
    pub backend: Arc<Backend>,
    pub jobs: Jobs,
    pub name: String,
    pub project: Option<Project>,
    pub error: Option<String>,
    pub part: usize,
    pub stage: Rc<Stage>,
    pub loaded: bool,
    pub loading: bool,
    pub playing: bool,
    pub t: f64,
    pub rate: f64,
    pub safe: bool,
    pub loop_on: bool,
    pub in_point: Option<f64>,
    pub saved: Saved,
    pub selected: Option<String>,
    pub tab: Tab,
    pub note: Entity<TextArea>,
    pub model: String,
    pub mark_inputs: HashMap<String, MarkInput>,
    pub retake: Option<(String, Entity<TextInput>, Subscription)>,
    pub job_list: Vec<Job>,
    /// Jobs whose prompt was already sent to the terminal / whose suggestions were imported.
    pub emitted: HashSet<String>,
    pub imported: HashSet<String>,
    pub part_thumbs: HashMap<String, PathBuf>,
    pub timeline: Rc<Cell<Bounds<Pixels>>>,
    pub drag: Option<(f64, f64, bool)>,
    pub drag_x0: f64,
    pub hover_t: Option<f64>,
    pub bust: u64,
    pub want_play: bool,
    pub pending_seek: Option<f64>,
    pub busy: bool,
    pub message: Option<String>,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

pub struct VideoEditor {
    pub focus: FocusHandle,
    pub project_name: String,
    pub paths: Vec<PathBuf>,
    pub tools: Tools,
    pub roots: Vec<VideoRoot>,
    pub library: Option<Vec<(VideoRoot, Vec<LibraryItem>)>>,
    pub thumbs: HashMap<(PathBuf, String), PathBuf>,
    pub studio: Option<Studio>,
    pub menu: Option<LibMenu>,
    pub dialog: Option<Dialog>,
    pub toast: Option<String>,
    lib_task: Option<Task<()>>,
    thumb_task: Option<Task<()>>,
    toast_task: Option<Task<()>>,
}

const MODELS: [(&str, &str); 2] = [("opus", "Opus"), ("sonnet", "Sonnet")];

pub fn models() -> &'static [(&'static str, &'static str)] {
    &MODELS
}

impl Focusable for VideoEditor {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

fn js_num(v: f64) -> String {
    if v.is_finite() { format!("{v}") } else { "0".into() }
}

impl VideoEditor {
    pub fn new(project_name: String, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Self {
        let roots = model::project_roots(&paths);
        let mut me = Self {
            focus: cx.focus_handle(),
            project_name,
            paths,
            tools: Tools::locate(),
            roots,
            library: None,
            thumbs: HashMap::new(),
            studio: None,
            menu: None,
            dialog: None,
            toast: None,
            lib_task: None,
            thumb_task: None,
            toast_task: None,
        };
        me.reload_library(cx);
        me
    }

    /// The window changed project: show that project's videos.
    pub fn set_project(&mut self, name: String, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.paths == paths {
            return;
        }
        self.project_name = name;
        self.roots = model::project_roots(&paths);
        self.paths = paths;
        self.close_studio();
        self.library = None;
        self.reload_library(cx);
        cx.notify();
    }

    /// A native view (preview) or a dialog is over the content: the preview must hide.
    pub fn has_overlay(&self) -> bool {
        self.dialog.is_some() || self.menu.is_some()
    }

    pub fn say(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(text.into());
        self.toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(3200)).await;
            let _ = this.update(cx, |this, cx| {
                this.toast = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ── library ────────────────────────────────────────────────────────────────────────────────

    pub fn reload_library(&mut self, cx: &mut Context<Self>) {
        let roots = self.roots.clone();
        let tools = self.tools.clone();
        self.lib_task = Some(cx.spawn(async move |this, cx| {
            let data = cx
                .background_executor()
                .spawn(async move {
                    let engine = engine::ensure();
                    roots.into_iter().map(|r| (r.clone(), model::library(&r, &tools, &engine))).collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.library = Some(data);
                this.request_thumbs(cx);
                cx.notify();
            });
        }));
    }

    fn request_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some(lib) = &self.library else { return };
        let todo: Vec<(VideoRoot, String)> = lib.iter().flat_map(|(r, items)| items.iter().filter_map(|i| i.thumb.clone()).map(|t| (r.clone(), t))).filter(|(r, t)| !self.thumbs.contains_key(&(r.path.clone(), t.clone()))).collect();
        if todo.is_empty() {
            return;
        }
        let tools = self.tools.clone();
        self.thumb_task = Some(cx.spawn(async move |this, cx| {
            for (root, rel) in todo {
                let (t, r2, rel2) = (tools.clone(), root.clone(), rel.clone());
                let path = cx.background_executor().spawn(async move { model::thumb(&r2, &t, &rel2, 0.3) }).await;
                let Some(path) = path else { continue };
                if this
                    .update(cx, |this, cx| {
                        this.thumbs.insert((root.path.clone(), rel), path);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    pub fn open_video(&mut self, root_ix: usize, name: &str, part: Option<usize>, cx: &mut Context<Self>) {
        let Some(root) = self.roots.get(root_ix).cloned() else { return };
        let backend = match self.backend_for(&root) {
            Ok(b) => b,
            Err(e) => return self.say(e, cx),
        };
        let (ping_tx, mut ping_rx) = unbounded::<()>();
        let (msg_tx, mut msg_rx) = unbounded::<String>();
        let jobs = Jobs::load(backend.clone(), ping_tx);
        let stage = Stage::new(msg_tx);
        let note = cx.new(|cx| TextArea::new("", 3, 8, cx));
        let subs = vec![cx.subscribe(&note, |this, _, e: &TextAreaEvent, cx| {
            if let TextAreaEvent::Submit = e {
                this.send(cx);
            }
        })];
        let saved = model::load_saved(&root, name);
        let model_choice = super::super::choice_value(super::super::VIDEO_EDITOR, "model");
        let mut tasks = Vec::new();
        tasks.push(cx.spawn(async move |this, cx| {
            while let Some(m) = msg_rx.next().await {
                if this.update(cx, |this, cx| this.on_stage_message(&m, cx)).is_err() {
                    return;
                }
            }
        }));
        tasks.push(cx.spawn(async move |this, cx| {
            while ping_rx.next().await.is_some() {
                if this.update(cx, |this, cx| this.on_jobs_changed(cx)).is_err() {
                    return;
                }
            }
        }));
        self.studio = Some(Studio {
            root,
            backend,
            jobs,
            name: name.to_string(),
            project: None,
            error: None,
            part: part.unwrap_or(0),
            stage,
            loaded: false,
            loading: true,
            playing: false,
            t: 0.,
            rate: 1.,
            safe: false,
            loop_on: false,
            in_point: None,
            saved,
            selected: None,
            tab: Tab::Edit,
            note,
            model: if model_choice.is_empty() { "opus".into() } else { model_choice },
            mark_inputs: HashMap::new(),
            retake: None,
            job_list: Vec::new(),
            emitted: HashSet::new(),
            imported: HashSet::new(),
            part_thumbs: HashMap::new(),
            timeline: Rc::new(Cell::new(Bounds::default())),
            drag: None,
            drag_x0: 0.,
            hover_t: None,
            bust: 0,
            want_play: false,
            pending_seek: None,
            busy: false,
            message: None,
            _tasks: tasks,
            _subs: subs,
        });
        self.sync_mark_inputs(cx);
        self.load_project(true, cx);
        cx.emit(EditorEvent::StudioOpened);
        self.on_jobs_changed(cx);
        cx.notify();
    }

    fn backend_for(&mut self, root: &VideoRoot) -> Result<Arc<Backend>, String> {
        Backend::new(root.clone())
    }

    pub fn has_studio(&self) -> bool {
        self.studio.is_some()
    }

    /// Shows the library of a folder that holds `video-studio.json` (even when it is outside the project's folders).
    pub fn show_folder(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if !self.roots.iter().any(|r| r.path == dir) {
            if let Some(r) = model::root_at(&dir) {
                self.roots.push(r);
            }
        }
        self.close_studio();
        self.reload_library(cx);
        cx.notify();
    }

    /// Opens the studio straight on a video folder (`<root>/<name>`).
    pub fn show_video(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some((root, name)) = model::video_at(&dir) else { return self.show_folder(dir, cx) };
        let ix = match self.roots.iter().position(|r| r.path == root.path) {
            Some(i) => i,
            None => {
                self.roots.push(root);
                self.roots.len() - 1
            }
        };
        self.open_video(ix, &name, None, cx);
    }

    pub fn close_studio(&mut self) {
        if let Some(s) = self.studio.take() {
            s.stage.blank();
        }
    }

    pub fn back_to_library(&mut self, cx: &mut Context<Self>) {
        self.close_studio();
        self.reload_library(cx);
        cx.notify();
    }

    // ── project ────────────────────────────────────────────────────────────────────────────────

    pub fn load_project(&mut self, first: bool, cx: &mut Context<Self>) {
        let Some(s) = &self.studio else { return };
        let (backend, name) = (s.backend.clone(), s.name.clone());
        let task = cx.spawn(async move |this, cx| {
            let (b, n) = (backend.clone(), name.clone());
            let res = cx.background_executor().spawn(async move { b.project(&n) }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(s) = this.studio.as_mut().filter(|s| s.name == name) else { return };
                match res {
                    Ok(p) => {
                        s.error = None;
                        let n = p.parts.len();
                        s.project = Some(p);
                        if s.part >= n {
                            s.part = 0;
                        }
                        if first {
                            let i = this.studio.as_ref().map(|s| s.part).unwrap_or(0);
                            this.go_part(i, 0., false, cx);
                        }
                        this.request_part_thumbs(cx);
                    }
                    Err(e) => {
                        s.error = Some(e);
                        s.loading = false;
                    }
                }
                cx.notify();
            });
        });
        if let Some(s) = self.studio.as_mut() {
            s._tasks.push(task);
        }
    }

    fn request_part_thumbs(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.studio else { return };
        let Some(p) = &s.project else { return };
        let todo: Vec<(String, String)> = p.parts.iter().filter_map(|x| x.mp4.clone().map(|m| (x.dir.clone(), m))).collect();
        let (root, tools) = (s.root.clone(), self.tools.clone());
        let task = cx.spawn(async move |this, cx| {
            for (dir, rel) in todo {
                let (t, r2) = (tools.clone(), root.clone());
                let path = cx.background_executor().spawn(async move { model::thumb(&r2, &t, &rel, 0.3) }).await;
                let Some(path) = path else { continue };
                if this
                    .update(cx, |this, cx| {
                        if let Some(s) = this.studio.as_mut() {
                            s.part_thumbs.insert(dir, path);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        if let Some(s) = self.studio.as_mut() {
            s._tasks.push(task);
        }
    }

    pub fn current_part(&self) -> Option<&Part> {
        let s = self.studio.as_ref()?;
        s.project.as_ref()?.parts.get(s.part)
    }

    /// Shows part `index` at time `t`.
    pub fn go_part(&mut self, index: usize, t: f64, play: bool, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        let Some(part) = s.project.as_ref().and_then(|p| p.parts.get(index)).cloned() else { return };
        s.part = index;
        s.loaded = false;
        s.loading = true;
        s.playing = false;
        s.t = t.clamp(0., part.duration);
        s.pending_seek = Some(s.t);
        s.want_play = play;
        s.bust += 1;
        s.error = None;
        s.in_point = None;
        let url = s.backend.server.url(&format!("{}?render&v={}", part.page, s.bust));
        s.stage.load(&url);
        cx.notify();
    }

    /// Files changed: load the page again where it was.
    pub fn reload_part(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.studio else { return };
        let (i, t) = (s.part, s.t);
        self.go_part(i, t, false, cx);
    }

    // ── messages from the page ─────────────────────────────────────────────────────────────────

    fn on_stage_message(&mut self, raw: &str, cx: &mut Context<Self>) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) else { return };
        let kind = v["k"].as_str().unwrap_or("");
        let Some(part) = self.current_part().cloned() else { return };
        let Some(s) = self.studio.as_mut() else { return };
        match kind {
            "loaded" => {
                s.loaded = true;
                s.loading = false;
                let (w, h) = part.size;
                s.stage.eval(&format!("__studio.cfg({{dur:{},W:{w},H:{h},rate:{},safe:{},k:{}}})", js_num(part.duration), js_num(s.rate), s.safe, js_num(s.stage.scale().max(0.05))));
                self.sync_marks();
                self.sync_loop();
                let Some(s) = self.studio.as_mut() else { return };
                if let Some(t) = s.pending_seek.take() {
                    s.stage.eval(&format!("__studio.seek({})", js_num(t)));
                }
                if std::mem::take(&mut s.want_play) {
                    s.stage.eval("__studio.play()");
                }
            }
            "time" => {
                s.t = v["t"].as_f64().unwrap_or(s.t);
                s.playing = v["playing"].as_bool().unwrap_or(false);
            }
            "ended" => {
                s.playing = false;
                let next = s.part + 1;
                if s.project.as_ref().is_some_and(|p| next < p.parts.len()) {
                    self.go_part(next, 0., true, cx);
                }
            }
            "pause" => {
                s.stage.eval("__studio.pause()");
            }
            "toggle" => self.toggle_play(),
            "point" => {
                let x = v["x"].as_f64();
                let y = v["y"].as_f64();
                let element = v["label"].as_str().map(|l| model::ElementRef { label: l.to_string(), selector: v["selector"].as_str().unwrap_or("").to_string() });
                let from = (s.t * 100.).round() / 100.;
                self.add_mark(Mark { id: model::new_id(), part: part.dir.clone(), from, to: None, x, y, element, note: String::new(), review: false }, cx);
            }
            "mark" => {
                if let Some(id) = v["id"].as_str() {
                    self.select_mark(id.to_string(), cx);
                }
            }
            "error" => {
                s.error = Some(v["m"].as_str().unwrap_or("error en la página").to_string());
                s.loading = false;
            }
            "log" => {
                s.message = v["m"].as_str().map(str::to_string);
            }
            _ => {}
        }
        cx.notify();
    }
}
