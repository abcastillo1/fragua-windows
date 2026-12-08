//! What the editor does: transport, marks, keys, jobs, sending to Claude, render, library actions.

use std::collections::HashSet;

use gpui::{Context, Entity, KeyDownEvent, Window, prelude::*};

use super::editor::{Dialog, EditorEvent, LibMenu, MarkInput, Tab, VideoEditor};
use super::jobs::{Job, Kind, Status};
use super::model::{self, Mark, Part, Suggestion};
use crate::text_input::{TextInput, TextInputEvent};

fn js_num(v: f64) -> String {
    if v.is_finite() { format!("{v}") } else { "0".into() }
}

fn round2(v: f64) -> f64 {
    (v * 100.).round() / 100.
}

impl VideoEditor {
    // ── transport ──────────────────────────────────────────────────────────────────────────────

    pub fn toggle_play(&mut self) {
        let Some(s) = self.studio.as_mut().filter(|s| s.loaded) else { return };
        s.stage.eval(if s.playing { "__studio.pause()" } else { "__studio.play()" });
    }

    pub fn seek(&mut self, t: f64, cx: &mut Context<Self>) {
        let dur = self.current_part().map(|p| p.duration).unwrap_or(0.);
        let Some(s) = self.studio.as_mut() else { return };
        let t = t.clamp(0., dur);
        s.t = t;
        if s.loaded {
            s.stage.eval(&format!("__studio.seek({})", js_num(t)));
        } else {
            s.pending_seek = Some(t);
        }
        cx.notify();
    }

    pub fn set_rate(&mut self, rate: f64, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        s.rate = rate;
        s.stage.eval(&format!("__studio.cfg({{rate:{}}})", js_num(rate)));
        cx.notify();
    }

    pub fn toggle_safe(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        s.safe = !s.safe;
        s.stage.eval(&format!("__studio.cfg({{safe:{}}})", s.safe));
        cx.notify();
    }

    pub fn toggle_loop(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.studio.as_mut() {
            s.loop_on = !s.loop_on;
        }
        self.sync_loop();
        cx.notify();
    }

    pub fn sync_loop(&mut self) {
        let part = self.current_part().map(|p| p.dir.clone());
        let Some(s) = self.studio.as_ref() else { return };
        let range = s.selected.as_ref().and_then(|id| s.saved.marks.iter().find(|m| &m.id == id)).filter(|m| s.loop_on && Some(&m.part) == part.as_ref()).map(|m| (m.from, m.to.unwrap_or(m.from + 2.)));
        s.stage.eval(&match range {
            Some((a, b)) => format!("__studio.cfg({{loop:[{},{}]}})", js_num(a), js_num(b)),
            None => "__studio.cfg({loop:null})".to_string(),
        });
    }

    /// Marks of the part on screen, for the overlay inside the page.
    pub fn sync_marks(&mut self) {
        let Some(part) = self.current_part().map(|p| p.dir.clone()) else { return };
        let Some(s) = self.studio.as_ref() else { return };
        let list: Vec<serde_json::Value> = s
            .saved
            .marks
            .iter()
            .enumerate()
            .filter(|(_, m)| m.part == part)
            .map(|(i, m)| serde_json::json!({"id": m.id, "n": i + 1, "x": m.x, "y": m.y, "from": m.from, "to": m.to, "sel": s.selected.as_deref() == Some(m.id.as_str())}))
            .collect();
        s.stage.eval(&format!("__studio.setMarks({})", serde_json::Value::Array(list)));
    }

    // ── marks ──────────────────────────────────────────────────────────────────────────────────

    fn persist_marks(&self) {
        if let Some(s) = &self.studio {
            model::save_saved(&s.root, &s.name, &s.saved);
        }
    }

    pub fn sync_mark_inputs(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        let ids: Vec<(String, String)> = s.saved.marks.iter().map(|m| (m.id.clone(), m.note.clone())).collect();
        s.mark_inputs.retain(|k, _| ids.iter().any(|(i, _)| i == k));
        for (id, note) in ids {
            if s.mark_inputs.contains_key(&id) {
                continue;
            }
            let input = cx.new(|cx| {
                let mut t = TextInput::new("¿Qué cambiarías aquí?", cx);
                t.set_text(&note, cx);
                t
            });
            let mid = id.clone();
            let sub = cx.subscribe(&input, move |this, input: Entity<TextInput>, e: &TextInputEvent, cx| {
                if let TextInputEvent::Changed = e {
                    let text = input.read(cx).content.clone();
                    if let Some(s) = this.studio.as_mut() {
                        if let Some(m) = s.saved.marks.iter_mut().find(|m| m.id == mid) {
                            m.note = text;
                        }
                    }
                    this.persist_marks();
                    cx.notify();
                }
            });
            s.mark_inputs.insert(id, MarkInput::new(input, sub));
        }
    }

    pub fn add_mark(&mut self, mark: Mark, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        s.selected = Some(mark.id.clone());
        s.saved.marks.push(mark);
        self.sync_mark_inputs(cx);
        self.persist_marks();
        self.sync_marks();
        self.sync_loop();
        if let Some(s) = self.studio.as_mut() {
            s.tab = Tab::Edit;
        }
        cx.notify();
    }

    pub fn mark_here(&mut self, cx: &mut Context<Self>) {
        let (Some(part), Some(t)) = (self.current_part().map(|p| p.dir.clone()), self.studio.as_ref().map(|s| s.t)) else { return };
        self.add_mark(Mark { id: model::new_id(), part, from: round2(t), to: None, x: None, y: None, element: None, note: String::new(), review: false }, cx);
    }

    pub fn mark_range(&mut self, from: f64, to: f64, cx: &mut Context<Self>) {
        let Some(part) = self.current_part().map(|p| p.dir.clone()) else { return };
        self.add_mark(Mark { id: model::new_id(), part, from: round2(from), to: Some(round2(to)), x: None, y: None, element: None, note: String::new(), review: false }, cx);
        self.seek(from, cx);
    }

    pub fn select_mark(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        let Some(m) = s.saved.marks.iter().find(|m| m.id == id).cloned() else { return };
        s.selected = Some(id);
        let idx = s.project.as_ref().and_then(|p| p.parts.iter().position(|x| x.dir == m.part));
        let cur = s.part;
        match idx {
            Some(i) if i != cur => self.go_part(i, m.from, false, cx),
            _ => self.seek(m.from, cx),
        }
        self.sync_marks();
        self.sync_loop();
        cx.notify();
    }

    pub fn remove_mark(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        s.saved.marks.retain(|m| m.id != id);
        if s.selected.as_deref() == Some(id) {
            s.selected = None;
        }
        s.mark_inputs.remove(id);
        self.persist_marks();
        self.sync_marks();
        self.sync_loop();
        cx.notify();
    }

    pub fn clear_marks(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        s.saved.marks.clear();
        s.mark_inputs.clear();
        s.selected = None;
        self.persist_marks();
        self.sync_marks();
        self.sync_loop();
        cx.notify();
    }

    pub fn accept_suggestions(&mut self, which: Vec<Suggestion>, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        for sg in &which {
            s.saved.suggestions.retain(|x| x != sg);
            s.saved.marks.push(Mark { id: model::new_id(), part: sg.part.clone(), from: sg.from, to: sg.to, x: None, y: None, element: None, note: sg.note.clone(), review: true });
        }
        self.sync_mark_inputs(cx);
        self.persist_marks();
        self.sync_marks();
        cx.notify();
    }

    pub fn dismiss_suggestion(&mut self, sg: &Suggestion, cx: &mut Context<Self>) {
        if let Some(s) = self.studio.as_mut() {
            s.saved.suggestions.retain(|x| x != sg);
        }
        self.persist_marks();
        cx.notify();
    }

    // ── keyboard ───────────────────────────────────────────────────────────────────────────────

    fn typing(&self, window: &Window, cx: &gpui::App) -> bool {
        let Some(s) = &self.studio else { return false };
        gpui::Focusable::focus_handle(s.note.read(cx), cx).is_focused(window)
            || s.mark_inputs.values().any(|m| gpui::Focusable::focus_handle(m.input.read(cx), cx).is_focused(window))
            || s.retake.as_ref().is_some_and(|(_, i, _)| gpui::Focusable::focus_handle(i.read(cx), cx).is_focused(window))
            || matches!(&self.dialog, Some(Dialog::Rename { input, .. }) if gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window))
    }

    pub fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = e.keystroke.key.as_str();
        let m = &e.keystroke.modifiers;
        if self.studio.is_none() || self.dialog.is_some() || m.platform || m.control || m.alt || self.typing(window, cx) {
            return;
        }
        let Some(t) = self.studio.as_ref().map(|s| s.t) else { return };
        let fps = self.current_part().map(|p| p.fps).unwrap_or(60.);
        let parts = self.studio.as_ref().and_then(|s| s.project.as_ref()).map(|p| p.parts.len()).unwrap_or(0);
        let cur = self.studio.as_ref().map(|s| s.part).unwrap_or(0);
        match k {
            "space" => self.toggle_play(),
            "m" => self.mark_here(cx),
            "i" => {
                if let Some(s) = self.studio.as_mut() {
                    s.in_point = Some(t);
                }
            }
            "o" => {
                let inp = self.studio.as_ref().and_then(|s| s.in_point);
                if let Some(a) = inp {
                    if (t - a).abs() > 0.1 {
                        self.mark_range(a.min(t), a.max(t), cx);
                    }
                    if let Some(s) = self.studio.as_mut() {
                        s.in_point = None;
                    }
                }
            }
            "right" => self.seek(t + if m.shift { 5. } else { 1. }, cx),
            "left" => self.seek(t - if m.shift { 5. } else { 1. }, cx),
            "." => self.seek(t + 1. / fps, cx),
            "," => self.seek(t - 1. / fps, cx),
            "]" if cur + 1 < parts => self.go_part(cur + 1, 0., false, cx),
            "[" if cur > 0 => self.go_part(cur - 1, 0., false, cx),
            "l" => self.toggle_loop(cx),
            "z" => self.toggle_safe(cx),
            "escape" => {
                if let Some(s) = self.studio.as_mut() {
                    s.selected = None;
                    s.in_point = None;
                }
                self.sync_marks();
                self.sync_loop();
            }
            "backspace" | "delete" => {
                if let Some(id) = self.studio.as_ref().and_then(|s| s.selected.clone()) {
                    self.remove_mark(&id, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    // ── jobs ───────────────────────────────────────────────────────────────────────────────────

    pub fn on_jobs_changed(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        let list = s.jobs.list(&s.name);
        let mut send: Vec<Job> = Vec::new();
        let mut reload_project = false;
        let mut reload_part = false;
        let mut import: Vec<Job> = Vec::new();
        for j in &list {
            if j.live() && !j.sent && j.prompt_file.is_some() && s.emitted.insert(j.id.clone()) {
                send.push(j.clone());
            }
            let old = s.job_list.iter().find(|o| o.id == j.id);
            let ended = old.is_some_and(|o| o.live()) && !j.live();
            let undone = old.is_some_and(|o| o.undone.is_none()) && j.undone.is_some();
            if ended || undone {
                reload_project = true;
                if matches!(j.kind, Kind::Claude | Kind::Voice) {
                    reload_part = true;
                }
            }
            if j.kind == Kind::Review && j.status == Status::Done && !j.suggestions.is_empty() && s.imported.insert(j.id.clone()) {
                import.push(j.clone());
            }
        }
        s.job_list = list;
        for j in import {
            for sg in j.suggestions {
                if !s.saved.suggestions.contains(&sg) {
                    s.saved.suggestions.push(sg);
                }
            }
        }
        let (root, model_name) = (s.root.path.clone(), s.model.clone());
        let name = s.name.clone();
        for j in send {
            let Some(prompt) = j.prompt_file.clone() else { continue };
            if let Some(s) = self.studio.as_ref() {
                s.jobs.mark_sent(&j.id);
            }
            let what = if j.kind == Kind::Review { "revisión" } else { "edición" };
            cx.emit(EditorEvent::SendToClaude { prompt, cwd: root.clone(), model: if j.model.is_empty() { model_name.clone() } else { j.model.clone() }, label: format!("Claude · Video · {what} {name}") });
        }
        self.persist_marks();
        if reload_project {
            self.load_project(false, cx);
        }
        if reload_part {
            self.reload_part(cx);
        }
        cx.notify();
    }

    pub fn send(&mut self, cx: &mut Context<Self>) {
        let Some(part) = self.current_part().cloned() else { return };
        let Some(s) = self.studio.as_mut() else { return };
        let note = s.note.read(cx).content.clone();
        let marks: Vec<Mark> = if s.saved.marks.is_empty() {
            if note.trim().is_empty() {
                return;
            }
            vec![Mark { id: model::new_id(), part: part.dir.clone(), from: 0., to: Some(part.duration), x: None, y: None, element: None, note: String::new(), review: false }]
        } else {
            s.saved.marks.clone()
        };
        s.jobs.edit(&s.name, marks, &note, &s.model);
        s.note.update(cx, |n, cx| n.set_text("", cx));
        s.tab = Tab::History;
        self.clear_marks(cx);
    }

    pub fn review(&mut self, cx: &mut Context<Self>) {
        let Some(part) = self.current_part().cloned() else { return };
        let Some(s) = self.studio.as_mut() else { return };
        let note = s.note.read(cx).content.clone();
        s.jobs.review(&s.name, &part.dir, &note, &s.model);
        s.note.update(cx, |n, cx| n.set_text("", cx));
        s.tab = Tab::History;
        cx.notify();
    }

    pub fn retake(&mut self, line: &str, text: &str, cx: &mut Context<Self>) {
        let Some(part) = self.current_part().cloned() else { return };
        let Some(s) = self.studio.as_mut() else { return };
        s.jobs.voice(&s.name, &part.dir, line, text);
        s.retake = None;
        s.tab = Tab::History;
        cx.notify();
    }

    pub fn render(&mut self, parts: Vec<String>, join: bool, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_ref() else { return };
        s.jobs.render(&s.name, Some(parts), join);
        self.dialog = None;
        if let Some(s) = self.studio.as_mut() {
            s.tab = Tab::History;
        }
        cx.notify();
    }

    pub fn open_render_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_ref() else { return };
        let Some(p) = &s.project else { return };
        let selected: HashSet<String> = p.parts.iter().filter(|x| x.stale).map(|x| x.dir.clone()).collect();
        let join = p.final_.as_ref().is_some_and(|f| f.join);
        self.dialog = Some(Dialog::Render { selected, join });
        cx.notify();
    }

    pub fn stop_job(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(s) = &self.studio {
            s.jobs.stop(id);
        }
        cx.notify();
    }

    pub fn finish_job(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(s) = &self.studio {
            let jobs = s.jobs.clone();
            let id = id.to_string();
            std::thread::spawn(move || jobs.finish_edit(&id));
        }
        cx.notify();
    }

    pub fn undo_job(&mut self, id: &str, cx: &mut Context<Self>) {
        let r = self.studio.as_ref().map(|s| s.jobs.undo(id));
        if let Some(Err(e)) = r {
            self.say(e, cx);
        }
        cx.notify();
    }

    pub fn dismiss_job(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(s) = &self.studio {
            s.jobs.dismiss(id);
        }
        cx.notify();
    }

    pub fn start_retake(&mut self, line: &str, text: &str, cx: &mut Context<Self>) {
        let Some(s) = self.studio.as_mut() else { return };
        let input = cx.new(|cx| {
            let mut t = TextInput::new("Nuevo texto de la línea…", cx);
            t.set_text(text, cx);
            t
        });
        let id = line.to_string();
        let sub = cx.subscribe(&input, move |this, input: Entity<TextInput>, e: &TextInputEvent, cx| match e {
            TextInputEvent::Submit { .. } => {
                let t = input.read(cx).content.trim().to_string();
                if !t.is_empty() {
                    this.retake(&id, &t, cx);
                }
            }
            TextInputEvent::Cancel => {
                if let Some(s) = this.studio.as_mut() {
                    s.retake = None;
                }
                cx.notify();
            }
            _ => {}
        });
        s.retake = Some((line.to_string(), input, sub));
        cx.notify();
    }

    pub fn current_part_index(&self) -> usize {
        self.studio.as_ref().map(|s| s.part).unwrap_or(0)
    }

    pub fn part_by_dir(&self, dir: &str) -> Option<&Part> {
        self.studio.as_ref()?.project.as_ref()?.parts.iter().find(|p| p.dir == dir)
    }

    // ── library actions ────────────────────────────────────────────────────────────────────────

    pub fn open_menu(&mut self, pos: gpui::Point<gpui::Pixels>, root: usize, item: model::LibraryItem, cx: &mut Context<Self>) {
        self.menu = Some(LibMenu { pos, root, item });
        cx.notify();
    }

    pub fn trash_video(&mut self, root: usize, name: &str, cx: &mut Context<Self>) {
        let Some(r) = self.roots.get(root) else { return };
        let path = r.path.join(name);
        let name = name.to_string();
        self.dialog = None;
        cx.spawn(async move |this, cx| {
            let ok = cx.background_executor().spawn(async move { crate::sys::command("/usr/bin/trash").arg(&path).output().is_ok_and(|o| o.status.success()) }).await;
            let _ = this.update(cx, |this, cx| {
                this.say(if ok { format!("{} está en la Papelera", model::title(&name)) } else { "No se pudo mover a la Papelera".to_string() }, cx);
                this.reload_library(cx);
            });
        })
        .detach();
    }

    pub fn rename_video(&mut self, root: usize, from: &str, to: &str, cx: &mut Context<Self>) {
        let to = to.trim();
        self.dialog = None;
        if to.is_empty() || to == from {
            return cx.notify();
        }
        let Some(r) = self.roots.get(root) else { return };
        if to.contains('/') || r.path.join(to).exists() {
            return self.say("Ese nombre no sirve o ya existe", cx);
        }
        match std::fs::rename(r.path.join(from), r.path.join(to)) {
            Ok(()) => {
                self.say(format!("Renombrado a {}", model::title(to)), cx);
                self.reload_library(cx);
            }
            Err(e) => self.say(e.to_string(), cx),
        }
    }

    pub fn ask_rename(&mut self, root: usize, name: &str, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut t = TextInput::new("Nombre de la carpeta", cx);
            t.set_text(name, cx);
            t
        });
        let from = name.to_string();
        let sub = cx.subscribe(&input, move |this, input: Entity<TextInput>, e: &TextInputEvent, cx| match e {
            TextInputEvent::Submit { .. } => {
                let to = input.read(cx).content.clone();
                this.rename_video(root, &from, &to, cx);
            }
            TextInputEvent::Cancel => {
                this.dialog = None;
                cx.notify();
            }
            _ => {}
        });
        self.dialog = Some(Dialog::Rename { root, name: name.to_string(), input, _sub: sub });
        cx.notify();
    }
}

impl MarkInput {
    fn new(input: Entity<TextInput>, sub: gpui::Subscription) -> Self {
        Self { input, _sub: sub }
    }
}
