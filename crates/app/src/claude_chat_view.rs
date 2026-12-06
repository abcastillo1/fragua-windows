//! Claude Code as a chat page (D17): the conversation of a `claude` running in stream-json mode,
//! locally or on a server over ssh. Protocol, transcript and process: crate `claude_chat`.
//!
//! Composer modeled on the VS Code extension: attachment chips, the text, and a toolbar with
//! + (actions), / (slash commands), the model, the permission mode and send / stop.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use claude_chat::{Event, Image, Item, Session, Transcript};
use futures::StreamExt;
use gpui::{ClickEvent, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, PathPromptOptions, ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*, px};

use crate::text_area::{TextArea, TextAreaEvent};
use crate::theme;

/// Where `claude` runs.
#[derive(Clone)]
pub enum Target {
    Local { cwd: PathBuf },
    Remote { server: workspace_state::SshServer, dir: String },
}

impl Target {
    pub fn label(&self) -> String {
        match self {
            Target::Local { cwd } => cwd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| cwd.display().to_string()),
            Target::Remote { server, dir } => format!("{} · {dir}", server.name),
        }
    }
}

/// Numbers new chats' page keys (`claude-chat:new-N`) so each opens its own tab.
/// Saved lines read when resuming a session on a server.
const SAVED_LINES: usize = 1000;

/// The last [`SAVED_LINES`] message lines of a saved session (all the page shows).
fn last_messages(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| l.contains(r#""type":"user""#) || l.contains(r#""type":"assistant""#)).collect();
    lines[lines.len().saturating_sub(SAVED_LINES)..].join("
")
}

/// A server's answer, compressed (`gz` line, then gzip as base64; JSON shrinks ~4x) or plain.
fn unpack(out: String) -> String {
    use base64::Engine as _;
    use std::io::Read as _;
    let Some(packed) = out.strip_prefix("gz
") else { return out };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(packed.trim()) else { return String::new() };
    let mut text = String::new();
    let _ = flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut text);
    text
}
/// Messages kept from a saved session: the page must open fast, older ones are rarely needed.
const SAVED_ITEMS: usize = 400;

/// A saved session (`.jsonl` text) as shown when resuming: its last [`SAVED_ITEMS`] items.
fn saved_transcript(text: &str) -> Transcript {
    let mut t = Transcript::from_saved(text);
    let extra = t.items.len().saturating_sub(SAVED_ITEMS);
    t.items.drain(..extra);
    t
}

pub fn next_chat_number() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Models offered in the model menu (`set_model` aliases).
const MODELS: &[(&str, &str)] = &[("Opus", "opus"), ("Sonnet", "sonnet"), ("Haiku", "haiku")];
/// Permission modes offered (Claude Code's own names).
const MODES: &[(&str, &str, &str)] = &[
    ("Preguntar", "default", "pide permiso antes de editar o ejecutar"),
    ("Aceptar ediciones", "acceptEdits", "edita archivos sin preguntar; los comandos sí preguntan"),
    ("Ejecutar sin preguntar", AUTO, "edita y ejecuta comandos sin pedir permiso; sus preguntas sí te las hace"),
    ("Plan", "plan", "solo investiga y propone un plan"),
];

/// Fragua's own mode: Claude runs in `acceptEdits` and every other permission request
/// (commands, web…) is allowed here at once, except its questions and plan approval, which
/// still wait for the user.
const AUTO: &str = "fragua-auto";

/// The mode Claude itself is told for a mode of the menu.
fn claude_mode(mode: &str) -> &str {
    if mode == AUTO { "acceptEdits" } else { mode }
}

/// Requests "Ejecutar sin preguntar" never answers by itself.
fn needs_user(tool: &str) -> bool {
    matches!(tool, "AskUserQuestion" | "ExitPlanMode")
}

/// The free-text choice of a question: its answer is what the user typed in the composer.
const OTHER: &str = "Otro…";

/// One question of an AskUserQuestion call.
#[derive(Clone, Debug, PartialEq)]
struct Question {
    header: String,
    question: String,
    options: Vec<(String, String)>,
    multi: bool,
}

fn questions_of(input: &serde_json::Value) -> Vec<Question> {
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    input["questions"]
        .as_array()
        .map(|qs| {
            qs.iter()
                .map(|q| Question {
                    header: s(q, "header"),
                    question: s(q, "question"),
                    options: q["options"].as_array().map(|o| o.iter().map(|o| (s(o, "label"), s(o, "description"))).collect()).unwrap_or_default(),
                    multi: q["multiSelect"] == true,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A file added to the next message.
#[derive(Clone)]
struct Attachment {
    path: PathBuf,
    /// Images go inside the message; other files are referenced (`@path`) for Claude to read.
    image: Option<(u32, u32)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Actions,
    Slash,
    Model,
    Mode,
}

pub enum ChatEvent {
    /// The session started or its first message was sent: the tab title may follow.
    Titled,
    /// A link to a file in an answer was clicked: open it in a tab.
    OpenPath(PathBuf),
}

pub struct ClaudeChat {
    pub target: Target,
    /// Title the session already has (Claude's AI title, from the history list).
    pub title_hint: Option<String>,
    /// Account the process was started with (local chats; D16).
    account: String,
    model: Option<String>,
    permission_mode: String,
    /// The mode the user picked in this chat, re-applied to every new session.
    chosen_mode: Option<String>,
    /// Slash commands and models from the `initialize` answer (before the first message).
    commands: Vec<claude_chat::SlashCommand>,
    models: Vec<claude_chat::ModelInfo>,
    /// Highlighted row of the slash list (index into [`Self::slash_matches`]).
    slash_sel: usize,
    menu_scroll: ScrollHandle,
    transcript: Transcript,
    session: Option<Session>,
    composer: Entity<TextArea>,
    attachments: Vec<Attachment>,
    menu: Option<Menu>,
    /// The menu a click outside just closed: that click landing on its own button must not
    /// open it again.
    closed_by_click: Option<(Menu, std::time::Instant)>,
    /// Tool rows unfolded by the user (item index).
    open_tools: HashSet<usize>,
    scroll: ScrollHandle,
    /// Follow new output while the user is at the bottom.
    stick: bool,
    /// The scrollbar thumb being dragged.
    scroll_drag: crate::scroll_bar::Drag,
    error: Option<SharedString>,
    /// Links in answers (files under the chat folder, URLs).
    links: crate::claude_chat_md::Links,
    on_open: crate::claude_chat_md::OnOpen,
    /// Choices for the pending AskUserQuestion, per question index.
    picked: Vec<Vec<String>>,
    /// Answers given to earlier questions, by request id (shown in the conversation).
    answered: std::collections::HashMap<String, String>,
    focus: FocusHandle,
    /// The conversation view (cached; see [`ChatLog`]).
    log: Option<Entity<ChatLog>>,
    /// (session id, item count) at the last render: tells when the conversation was replaced.
    sel_seen: (String, usize),
    _listen: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ChatEvent> for ClaudeChat {}

impl Drop for ClaudeChat {
    fn drop(&mut self) {
        // The page closed: its text selection state goes too.
        if let Some(log) = &self.log {
            crate::selectable_text::remove(log.entity_id());
        }
    }
}

impl Focusable for ClaudeChat {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ClaudeChat {
    /// A new conversation, or `resume` a saved one (its earlier messages are shown first).
    pub fn new(target: Target, resume: Option<String>, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            let mut t = TextArea::new("Escribe a Claude…  Enter envía · Shift+Enter nueva línea · pega o adjunta archivos", 2, 12, cx);
            t.submit_on_enter = true;
            t
        });
        let sub = cx.subscribe(&composer, |this, _, e: &TextAreaEvent, cx| match e {
            TextAreaEvent::Submit => match this.slash_matches(cx).get(this.slash_sel).map(|c| c.name.clone()) {
                Some(name) if this.menu == Some(Menu::Slash) => this.complete_slash(&name, cx),
                _ => this.send(cx),
            },
            TextAreaEvent::PastedImage(p) => this.attach(vec![p.clone()], cx),
            TextAreaEvent::Cancel => {
                if this.menu.is_some() {
                    this.close_menu(cx);
                } else {
                    this.stop(cx);
                }
                cx.notify();
            }
            TextAreaEvent::Changed => this.composing(cx),
            TextAreaEvent::Navigate { down } => this.move_slash(*down, cx),
        });
        // Resuming: the saved messages load in the background (big sessions take a while to
        // read and parse; over SSH they come through the project's connection), so the page
        // opens at once and fills in.
        let mut transcript = Transcript::default();
        if let Some(id) = resume.as_ref().filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))) {
            transcript.session_id = id.clone();
            let load: Box<dyn FnOnce() -> Option<String> + Send> = match &target {
                Target::Local { cwd } => {
                    let file = crate::claude_sessions::projects_dir().join(crate::claude_sessions::encode_dir(cwd)).join(format!("{id}.jsonl"));
                    Box::new(move || std::fs::read_to_string(file).ok().map(|text| last_messages(&text)))
                }
                Target::Remote { server, dir } => {
                    let enc = crate::claude_sessions::encode_dir(std::path::Path::new(dir));
                    // Only what the page shows, and its tail: whole sessions can be many MB (pasted
                    // images are base64 inside, dropped here; the page only counts them).
                    let script = format!(
                        r#"grep -E '"type":"(user|assistant)"' "${{CLAUDE_CONFIG_DIR:-$HOME/.claude}}/projects/{enc}/{id}.jsonl" | tail -n {SAVED_LINES} | sed -E 's/"data":"[A-Za-z0-9+\/=]{{256,}}"/"data":""/g' | if command -v gzip >/dev/null && command -v base64 >/dev/null; then printf 'gz
'; gzip -1 | base64 | tr -d '
'; else cat; fi"#
                    );
                    let server = server.clone();
                    Box::new(move || crate::remote_project::conn(&server).ok()?.run(&script).ok().filter(|r| r.code == 0).map(|r| unpack(r.stdout)))
                }
            };
            cx.spawn(async move |this, cx| {
                let saved = cx.background_executor().spawn(async move { load().map(|text| saved_transcript(&text)) }).await;
                if let Some(saved) = saved {
                    let _ = this.update(cx, |this, cx| {
                        if this.transcript.items.is_empty() {
                            let id = std::mem::take(&mut this.transcript.session_id);
                            this.transcript = saved;
                            this.transcript.session_id = id;
                            this.scroll.scroll_to_bottom();
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        let base = match &target {
            Target::Local { cwd } => Some(cwd.clone()),
            Target::Remote { .. } => None,
        };
        let weak = cx.weak_entity();
        let on_open: crate::claude_chat_md::OnOpen = std::rc::Rc::new(move |t, _, cx| match t {
            crate::claude_chat_md::Target::File(p) => {
                let _ = weak.update(cx, |_, cx| cx.emit(ChatEvent::OpenPath(p)));
            }
            crate::claude_chat_md::Target::Url(u) => cx.open_url(&u),
            crate::claude_chat_md::Target::Copy { id, text } => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                crate::claude_chat_md::mark_copied(id);
                let _ = weak.update(cx, |_, cx| cx.notify());
                // Back to the copy icon afterwards.
                let weak = weak.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(crate::claude_chat_md::COPIED_FOR).await;
                    let _ = weak.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
        });
        let mut this = ClaudeChat {
            target,
            title_hint: None,
            account: crate::claude_account::active(),
            model: None,
            permission_mode: "default".into(),
            chosen_mode: None,
            commands: Vec::new(),
            models: Vec::new(),
            slash_sel: 0,
            menu_scroll: ScrollHandle::new(),
            transcript,
            session: None,
            composer,
            attachments: Vec::new(),
            menu: None,
            closed_by_click: None,
            open_tools: HashSet::new(),
            scroll: ScrollHandle::new(),
            stick: true,
            scroll_drag: Default::default(),
            error: None,
            links: crate::claude_chat_md::Links::new(base),
            on_open,
            picked: Vec::new(),
            answered: std::collections::HashMap::new(),
            focus: cx.focus_handle(),
            log: None,
            sel_seen: (String::new(), 0),
            _listen: None,
            _subs: vec![sub],
        };
        this.start(resume, cx);
        this
    }

    pub fn title(&self) -> String {
        let first = self.transcript.items.iter().find_map(|i| match i {
            Item::User { text, .. } if !text.is_empty() => Some(text.lines().next().unwrap_or_default().to_string()),
            _ => None,
        });
        match self.title_hint.clone().or(first) {
            Some(t) if t.chars().count() > 40 => format!("{}…", t.chars().take(40).collect::<String>()),
            Some(t) => t,
            None => format!("Claude · {}", self.target.label()),
        }
    }

    /// Focused when the page's tab is selected: typing goes straight to the composer.
    pub fn composer_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.composer.focus_handle(cx)
    }

    fn command(&self, resume: Option<&str>) -> std::process::Command {
        let args = claude_chat::claude_args(resume, self.model.as_deref());
        match &self.target {
            Target::Local { cwd } => {
                let mut cmd = platform::command(crate::moli::claude_bin().unwrap_or_else(|| PathBuf::from("claude")));
                cmd.args(&args).current_dir(cwd);
                if let Some((k, v)) = crate::claude_account::env() {
                    cmd.env(k, v);
                }
                cmd
            }
            Target::Remote { server, dir } => {
                // A login shell on the server, so `claude` is found where the user installed it.
                let cd = if dir.is_empty() || dir == "~" { String::new() } else { format!("cd {} && ", ssh_remote::shell_quote(dir)) };
                let inner = format!("{cd}exec claude {}", args.join(" "));
                // Windows has no shared connection: log in with the session's password (if the
                // server wanted one) instead of BatchMode, which failed at once.
                let auth = crate::remote_project::auth_for(server, true);
                let mut cmd = platform::command("ssh");
                cmd.args(ssh_remote::base_options(server, auth.is_batch()))
                    .args(["-p".to_string(), server.port_or_default().to_string(), server.destination()])
                    .arg(format!("exec \"$SHELL\" -lc {}", ssh_remote::shell_quote(&inner)));
                auth.apply(&mut cmd);
                cmd
            }
        }
    }

    /// (Re)start the process; `resume` continues that saved session.
    fn start(&mut self, resume: Option<String>, cx: &mut Context<Self>) {
        self.session = None;
        match Session::start(self.command(resume.as_deref())) {
            Ok((session, mut rx)) => {
                self.session = Some(session);
                self.error = None;
                self._listen = Some(cx.spawn(async move |this, cx| {
                    while let Some(ev) = rx.next().await {
                        if this.update(cx, |this, cx| this.on_event(ev, cx)).is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(e) => {
                self.error = Some(match &self.target {
                    Target::Local { .. } => format!("No se pudo iniciar claude: {e}. Instálalo con: irm https://claude.ai/install.ps1 | iex").into(),
                    Target::Remote { .. } => format!("No se pudo abrir ssh: {e}").into(),
                });
            }
        }
        cx.notify();
    }

    fn on_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        match &ev {
            Event::Init { permission_mode, slash_commands, .. } => {
                self.sync_mode(permission_mode);
                // Older Claude versions only list names here; keep the described ones.
                for name in slash_commands {
                    if !self.commands.iter().any(|c| &c.name == name) {
                        self.commands.push(claude_chat::SlashCommand { name: name.clone(), description: String::new(), argument_hint: String::new() });
                    }
                }
            }
            Event::Ready { commands, models, permission_mode } => {
                self.commands = commands.clone();
                self.models = models.clone();
                self.sync_mode(permission_mode);
            }
            Event::RateLimit { five_hour, seven_day } => {
                // Remote chats count against the server's Claude login, kept under its own name.
                let account = match &self.target {
                    Target::Local { .. } => self.account.clone(),
                    Target::Remote { server, .. } => crate::claude_board::remote_account_key(server),
                };
                crate::claude_account::note_usage(&account, *five_hour, *seven_day);
                cx.defer(|cx| cx.refresh_windows());
            }
            Event::Closed(_) => self.session = None,
            _ => {}
        }
        let titled = matches!(ev, Event::Init { .. });
        // "Ejecutar sin preguntar": allow it right away (questions and the plan still wait).
        let auto_allow = match &ev {
            Event::Permission { request_id, tool, .. } if self.permission_mode == AUTO && !needs_user(tool) => Some(request_id.clone()),
            _ => None,
        };
        let changed = self.transcript.apply(ev);
        if let Some(id) = auto_allow {
            self.answer(id, true, cx);
        }
        if changed {
            if self.stick {
                self.scroll.scroll_to_bottom();
            }
            if titled {
                cx.emit(ChatEvent::Titled);
            }
        }
        cx.notify();
    }

    // ---- composer actions -----------------------------------------------------------------

    fn attach(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if self.attachments.iter().any(|a| a.path == path) {
                continue;
            }
            let image = image_size(&path);
            self.attachments.push(Attachment { path, image });
        }
        cx.notify();
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Adjuntar".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update(cx, |this, cx| this.attach(paths, cx));
        })
        .detach();
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let mut text = self.composer.read(cx).content.trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        if self.transcript.busy || self.transcript.pending_permission().is_some() {
            return;
        }
        if self.session.is_none() {
            let resume = Some(self.transcript.session_id.clone()).filter(|s| !s.is_empty());
            self.start(resume, cx);
        }
        let mut images = Vec::new();
        let mut files = Vec::new();
        for a in &self.attachments {
            match a.image.and_then(|_| image_of(&a.path)) {
                Some(img) => images.push(img),
                None => match self.file_reference(&a.path) {
                    Ok(r) => files.push(r),
                    Err(e) => {
                        self.error = Some(format!("No se pudo adjuntar {}: {e}", a.path.display()).into());
                        cx.notify();
                        return;
                    }
                },
            }
        }
        // Other files go as `@path` references: Claude reads them with its Read tool (text,
        // code, PDF, notebooks…) instead of us guessing how to inline each format.
        if !files.is_empty() {
            let refs = files.iter().map(|f| format!("@{f}")).collect::<Vec<_>>().join(" ");
            text = if text.is_empty() { format!("Analiza estos archivos: {refs}") } else { format!("{text}\n\n{refs}") };
        }
        let Some(session) = &self.session else { return };
        match session.send(&text, &images) {
            Ok(()) => {
                let first = self.transcript.items.is_empty();
                self.transcript.push_user(&text, images.len());
                self.attachments.clear();
                self.close_menu(cx);
                self.composer.update(cx, |c, cx| c.set_text("", cx));
                self.stick = true;
                self.scroll.scroll_to_bottom();
                if first {
                    cx.emit(ChatEvent::Titled);
                }
            }
            Err(e) => self.error = Some(format!("No se pudo enviar: {e}").into()),
        }
        cx.notify();
    }

    /// Start (or continue) the conversation with `prompt` while the transcript shows only
    /// `shown`: Fragua's own long instructions (the security audit) stay out of the way.
    pub fn use_model(&mut self, model: &str) {
        self.model = Some(model.to_string());
    }

    pub fn send_prompt(&mut self, prompt: &str, shown: &str, cx: &mut Context<Self>) {
        if self.transcript.busy || self.transcript.pending_permission().is_some() {
            return;
        }
        if self.session.is_none() {
            let resume = Some(self.transcript.session_id.clone()).filter(|s| !s.is_empty());
            self.start(resume, cx);
        }
        let Some(session) = &self.session else { return };
        match session.send(prompt, &[]) {
            Ok(()) => {
                let first = self.transcript.items.is_empty();
                self.transcript.push_user(shown, 0);
                self.stick = true;
                self.scroll.scroll_to_bottom();
                if first {
                    cx.emit(ChatEvent::Titled);
                }
            }
            Err(e) => self.error = Some(format!("No se pudo enviar: {e}").into()),
        }
        cx.notify();
    }

    /// Path Claude can read: the local path, or a copy uploaded to the server's /tmp.
    fn file_reference(&self, path: &Path) -> Result<String, String> {
        match &self.target {
            Target::Local { .. } => Ok(path.display().to_string()),
            Target::Remote { server, .. } => {
                let name = path.file_name().map(|n| n.to_string_lossy().replace(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_'), "_")).unwrap_or_else(|| "file".into());
                let remote = format!("/tmp/fragua-{}-{name}", std::process::id());
                ssh_remote::upload(server, path, &remote).map_err(|e| format!("{e:#}"))?;
                Ok(remote)
            }
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let (true, Some(s)) = (self.transcript.busy, &self.session) {
            let _ = s.interrupt();
        }
        cx.notify();
    }

    fn answer(&mut self, request_id: String, allow: bool, cx: &mut Context<Self>) {
        let input = self.transcript.items.iter().find_map(|i| match i {
            Item::Permission { request_id: r, input, .. } if *r == request_id => Some(input.clone()),
            _ => None,
        });
        if let (Some(s), Some(input)) = (&self.session, input) {
            if s.answer_permission(&request_id, allow, &input).is_ok() {
                self.transcript.answer_permission(&request_id, allow);
            }
        }
        cx.notify();
    }

    /// Claude's pending AskUserQuestion: its request id, input and questions.
    fn pending_question(&self) -> Option<(String, serde_json::Value, Vec<Question>)> {
        self.transcript.items.iter().rev().find_map(|i| match i {
            Item::Permission { request_id, tool, input, answer: None, .. } if tool == "AskUserQuestion" => Some((request_id.clone(), input.clone(), questions_of(input))),
            _ => None,
        })
    }

    fn toggle_choice(&mut self, q: usize, label: String, multi: bool, cx: &mut Context<Self>) {
        if self.picked.len() <= q {
            self.picked.resize(q + 1, Vec::new());
        }
        let p = &mut self.picked[q];
        match (multi, p.iter().position(|l| *l == label)) {
            (_, Some(i)) => {
                p.remove(i);
            }
            (true, None) => p.push(label),
            (false, None) => *p = vec![label],
        }
        cx.notify();
    }

    /// Answer the pending question with the picked options ("Otro" takes the composer's text).
    fn submit_answers(&mut self, cx: &mut Context<Self>) {
        let Some((request_id, input, questions)) = self.pending_question() else { return };
        let other = self.composer.read(cx).content.trim().to_string();
        let mut answers = serde_json::Map::new();
        let mut summary = Vec::new();
        for (i, q) in questions.iter().enumerate() {
            let chosen: Vec<String> = self.picked.get(i).cloned().unwrap_or_default().into_iter().map(|l| if l == OTHER { other.clone() } else { l }).filter(|l| !l.is_empty()).collect();
            if chosen.is_empty() {
                self.error = Some(format!("Falta responder: {}", q.question).into());
                cx.notify();
                return;
            }
            let joined = chosen.join(", ");
            summary.push(joined.clone());
            answers.insert(q.question.clone(), serde_json::Value::String(joined));
        }
        let used_other = self.picked.iter().flatten().any(|l| l == OTHER);
        let mut updated = input;
        updated["answers"] = serde_json::Value::Object(answers);
        if let Some(s) = &self.session {
            if s.answer_permission(&request_id, true, &updated).is_ok() {
                self.transcript.answer_permission(&request_id, true);
                self.answered.insert(request_id, summary.join(" · "));
                self.picked.clear();
                self.error = None;
                if used_other {
                    self.composer.update(cx, |c, cx| c.set_text("", cx));
                }
            }
        }
        cx.notify();
    }

    fn pick_model(&mut self, model: &str, cx: &mut Context<Self>) {
        self.model = Some(model.to_string());
        self.close_menu(cx);
        if let Some(s) = &self.session {
            let _ = s.set_model(model);
        }
        cx.notify();
    }

    fn pick_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        self.close_menu(cx);
        // Kept for the next sessions too (the first message or a reconnect starts a new one).
        self.chosen_mode = Some(mode.to_string());
        self.permission_mode = mode.to_string();
        if let Some(s) = &self.session {
            let _ = s.set_permission_mode(claude_mode(mode));
        }
        if mode == AUTO {
            // What was already waiting goes ahead too.
            let waiting: Vec<String> = self
                .transcript
                .items
                .iter()
                .filter_map(|i| match i {
                    Item::Permission { request_id, tool, answer: None, .. } if !needs_user(tool) => Some(request_id.clone()),
                    _ => None,
                })
                .collect();
            for id in waiting {
                self.answer(id, true, cx);
            }
        }
        cx.notify();
    }

    /// Claude reported its permission mode (a session started or resumed): keep the user's
    /// choice, telling Claude again if it came back with another one.
    fn sync_mode(&mut self, reported: &str) {
        match self.chosen_mode.clone() {
            Some(chosen) => {
                if !reported.is_empty() && reported != claude_mode(&chosen)
                    && let Some(s) = &self.session
                {
                    let _ = s.set_permission_mode(claude_mode(&chosen));
                }
                self.permission_mode = chosen;
            }
            None if !reported.is_empty() => self.permission_mode = reported.to_string(),
            None => {}
        }
    }

    /// Commands matching what follows `/` in the composer: name prefix first, then the rest
    /// containing it. Empty when the composer is not a bare `/word`.
    fn slash_matches(&self, cx: &gpui::App) -> Vec<&claude_chat::SlashCommand> {
        let Some(q) = slash_query(&self.composer.read(cx).content).map(str::to_lowercase) else { return Vec::new() };
        let (mut first, mut rest): (Vec<_>, Vec<_>) = (Vec::new(), Vec::new());
        for c in &self.commands {
            let n = c.name.to_lowercase();
            if n.starts_with(&q) {
                first.push(c);
            } else if n.contains(&q) {
                rest.push(c);
            }
        }
        first.extend(rest);
        first
    }

    /// Typing `/...` opens the command list (like the VS Code extension); anything else closes it.
    fn composing(&mut self, cx: &mut Context<Self>) {
        // Plain typing touches nothing here: only the composer re-renders.
        if slash_query(&self.composer.read(cx).content).is_some() {
            self.slash_sel = 0;
            self.menu_scroll.scroll_to_item(0);
            self.set_menu(Some(Menu::Slash), cx);
        } else if self.menu == Some(Menu::Slash) {
            self.close_menu(cx);
        }
    }

    fn move_slash(&mut self, down: bool, cx: &mut Context<Self>) {
        let n = self.slash_matches(cx).len();
        if self.menu != Some(Menu::Slash) || n == 0 {
            return;
        }
        self.slash_sel = if down { (self.slash_sel + 1) % n } else { (self.slash_sel + n - 1) % n };
        // Row 0 of the list is its header.
        self.menu_scroll.scroll_to_item(self.slash_sel + 1);
        cx.notify();
    }

    /// Put `/name ` in the composer; Enter again sends it (with any arguments typed after).
    fn complete_slash(&mut self, name: &str, cx: &mut Context<Self>) {
        let cmd = format!("/{name} ");
        self.composer.update(cx, |c, cx| c.set_text(&cmd, cx));
        self.close_menu(cx);
    }

    fn insert_slash(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.complete_slash(name, cx);
        window.focus(&self.composer.focus_handle(cx));
    }

    /// The `/` button: start a command in the composer, or take the `/` back out.
    fn slash_button(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).content.clone();
        // The press on this button already closed the list (click outside): that's the toggle.
        let just_closed = self.closed_by_click.take().is_some_and(|(m, at)| m == Menu::Slash && at.elapsed() < std::time::Duration::from_millis(400));
        if just_closed {
            if text == "/" {
                self.composer.update(cx, |c, cx| c.set_text("", cx));
            }
            window.focus(&self.composer.focus_handle(cx));
            return;
        }
        if self.menu == Some(Menu::Slash) {
            if text == "/" {
                self.composer.update(cx, |c, cx| c.set_text("", cx));
            }
            self.close_menu(cx);
        } else if text.trim().is_empty() {
            self.composer.update(cx, |c, cx| c.set_text("/", cx));
        } else {
            self.set_menu(Some(Menu::Slash), cx);
        }
        window.focus(&self.composer.focus_handle(cx));
    }

    fn set_menu(&mut self, m: Option<Menu>, cx: &mut Context<Self>) {
        self.menu = m;
        let popup = m == Some(Menu::Slash);
        if self.composer.read(cx).popup != popup {
            self.composer.update(cx, |c, _| c.popup = popup);
        }
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.set_menu(None, cx);
    }

    /// The model chip: the picked one, else what Claude reported, else the account's default.
    fn model_name(&self) -> String {
        let find = |v: &str| self.models.iter().find(|m| m.value == v);
        let reported = match self.model.as_deref() {
            Some(p) => find(p).map(|m| m.resolved.clone()).filter(|r| !r.is_empty()).unwrap_or_else(|| p.to_string()),
            None if !self.transcript.model.is_empty() => self.transcript.model.clone(),
            None => find("default").map(|m| m.resolved.clone()).unwrap_or_default(),
        };
        model_label(None, &reported)
    }

    /// A fresh conversation in the same place (the old one stays in the history).
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        self.transcript = Transcript::default();
        self.open_tools.clear();
        self.start(None, cx);
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        cx.write_to_clipboard(ClipboardItem::new_string(transcript_markdown(&self.transcript)));
        self.error = Some("Conversación copiada al portapapeles (Markdown).".into());
        cx.notify();
    }

    fn reconnect(&mut self, cx: &mut Context<Self>) {
        let resume = Some(self.transcript.session_id.clone()).filter(|s| !s.is_empty());
        self.start(resume, cx);
    }

    fn toggle_menu(&mut self, m: Menu, cx: &mut Context<Self>) {
        if self.menu.is_none() && self.closed_by_click.take().is_some_and(|(c, at)| c == m && at.elapsed() < std::time::Duration::from_millis(400)) {
            return;
        }
        self.set_menu(if self.menu == Some(m) { None } else { Some(m) }, cx);
    }

    // ---- rendering ------------------------------------------------------------------------

    fn render_item(&self, ix: usize, item: &Item, cx: &mut Context<Self>) -> gpui::AnyElement {
        match item {
            Item::User { text, images } => user_card(text, *images, None, Some(format!("chat-user-{ix}").into())).into_any_element(),
            Item::Assistant { text } => step(0x8b8d93, div().w_full().min_w_0().flex().flex_col().gap(px(8.)).children(crate::claude_chat_md::render(text, &self.links, ix, &self.on_open))).into_any_element(),
            Item::Tool { name, summary, input, result, is_error, .. } => {
                let open = self.open_tools.contains(&ix);
                let dot = if result.is_none() { theme::INFO } else if *is_error { 0xe06c75 } else { 0x98c379 };
                let mut row = div().flex().flex_col().gap(px(6.)).child(
                    div()
                        .id(("chat-tool", ix))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(name.clone()))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_family(theme::MONO_FONT).text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(summary.clone()))
                        .child(gpui::svg().path(if open { "icons/chevron-up.svg" } else { "icons/chevron-down.svg" }).size(px(9.)).text_color(theme::rgb(theme::TEXT_FAINT)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.open_tools.remove(&ix) {
                                this.open_tools.insert(ix);
                            }
                            cx.notify();
                        })),
                );
                if open {
                    row = row.child(tool_io(tool_detail(name, input), result.as_ref().map(|r| clip_lines(r, 40))));
                }
                step(dot, row).into_any_element()
            }
            Item::Permission { request_id, tool, input, answer, .. } if tool == "AskUserQuestion" => {
                let qs = questions_of(input);
                let asked = qs.iter().map(|q| q.question.clone()).collect::<Vec<_>>().join(" · ");
                let status = match (answer, self.answered.get(request_id)) {
                    (None, _) => "Responde abajo, sobre la caja de texto.".to_string(),
                    (Some(true), Some(a)) => format!("Respondiste: {a}"),
                    (Some(true), None) => "Respondida".to_string(),
                    (Some(false), _) => "Omitida".to_string(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .pl(px(10.))
                    .border_l_2()
                    .border_color(theme::rgb(theme::ACCENT))
                    .child(div().text_size(px(13.)).text_color(theme::rgb(theme::TEXT)).child(format!("Claude pregunta: {asked}")))
                    .child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(status))
                    .into_any_element()
            }
            Item::Permission { request_id, tool, summary, input, answer } => {
                let card = div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::rgb(if answer.is_none() { theme::ACCENT } else { theme::BORDER }))
                    .bg(theme::rgb(theme::SIDEBAR_BG))
                    .child(div().text_size(px(13.)).text_color(theme::rgb(theme::TEXT)).child(format!("Claude quiere usar {tool}{}", if summary.is_empty() { String::new() } else { format!(" · {summary}") })))
                    .child(code_box(clip_lines(&tool_detail(tool, input), 30)));
                match answer {
                    Some(a) => card.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(if *a { "Permitido" } else { "Denegado" })).into_any_element(),
                    None => {
                        let (r1, r2) = (request_id.clone(), request_id.clone());
                        card.child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(text_button(("chat-allow", ix), "Permitir", true).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer(r1.clone(), true, cx))))
                                .child(text_button(("chat-deny", ix), "Denegar", false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer(r2.clone(), false, cx)))),
                        )
                        .into_any_element()
                    }
                }
            }
            Item::Error(e) => div().text_size(px(12.5)).text_color(theme::rgb(0xe06c75)).child(crate::selectable_text::SelectableText::plain(format!("chat-err-{ix}"), e.clone())).into_any_element(),
        }
    }

    fn render_menu(&self, menu: Menu, cx: &mut Context<Self>) -> gpui::AnyElement {
        // Above the box, as wide as it (like the VS Code extension): the text stays visible.
        let mut p = div()
            .absolute()
            .bottom(gpui::relative(1.))
            .mb(px(6.))
            .left_0()
            .right_0()
            .max_h(px(320.))
            .id("chat-menu")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .py(px(4.))
            .rounded(px(8.))
            .bg(theme::rgb(0x202227))
            .border_1()
            .border_color(theme::rgb(0x33363d))
            .shadow_lg()
            .occlude()
            // A click anywhere else closes it.
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                if this.menu == Some(menu) {
                    this.closed_by_click = Some((menu, std::time::Instant::now()));
                    this.close_menu(cx);
                }
            }));
        let header = |t: &'static str| div().px(px(10.)).pt(px(6.)).pb(px(2.)).text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(t);
        match menu {
            Menu::Actions => {
                p = p
                    .child(header("Contexto"))
                    .child(menu_item("m-attach", "Adjuntar archivo…", "imágenes, PDF, código…", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_files(cx))))
                    .child(menu_item("m-clear", "Nueva conversación", "", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear(cx))))
                    .child(menu_item("m-export", "Copiar conversación", "Markdown", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.export(cx))))
                    .child(header("Modelo"))
                    .child(menu_item("m-model", "Cambiar modelo…", &self.model_name(), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_menu(Menu::Model, cx))))
                    .child(menu_item("m-mode", "Modo de permisos…", mode_label(&self.permission_mode), false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_menu(Menu::Mode, cx))));
            }
            Menu::Slash => {
                p = p.track_scroll(&self.menu_scroll).child(header("Comandos"));
                let rows: Vec<(String, gpui::Stateful<gpui::Div>)> = self.slash_matches(cx).into_iter().enumerate().map(|(i, c)| (c.name.clone(), slash_item(i, c, i == self.slash_sel))).collect();
                if rows.is_empty() {
                    let msg = if self.commands.is_empty() {
                        if self.session.is_some() { "Cargando comandos…" } else { "Claude no está conectado." }
                    } else {
                        "Ningún comando coincide."
                    };
                    p = p.child(div().px(px(10.)).py(px(6.)).text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(msg));
                }
                for (name, row) in rows {
                    p = p.child(row.on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.insert_slash(&name, w, cx))));
                }
            }
            Menu::Model => {
                p = p.child(header("Modelo"));
                if self.models.is_empty() {
                    for (label, id) in MODELS {
                        let active = self.model.as_deref() == Some(*id) || (self.model.is_none() && self.transcript.model.contains(id));
                        p = p.child(menu_item(SharedString::from(format!("m-model-{id}")), label, "", active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_model(id, cx))));
                    }
                }
                for (i, m) in self.models.iter().enumerate() {
                    let active = match self.model.as_deref() {
                        Some(p) => p == m.value,
                        None => m.value == "default",
                    };
                    let value = m.value.clone();
                    let hint = m.description.split(" · ").next().unwrap_or_default();
                    p = p.child(menu_item(("m-model", i), &m.display_name, hint, active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_model(&value, cx))));
                }
            }
            Menu::Mode => {
                p = p.child(header("Modo de permisos"));
                for (label, id, hint) in MODES {
                    let active = self.permission_mode == *id;
                    p = p.child(menu_item(SharedString::from(format!("m-mode-{id}")), label, hint, active).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_mode(id, cx))));
                }
            }
        }
        p.into_any_element()
    }

    /// Claude's question, above the text box like the VS Code extension: each question with its
    /// options (one or several), "Otro…" to answer with the typed text, Responder / Omitir.
    fn render_question(&self, request_id: String, questions: Vec<Question>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut panel = div().flex().flex_col().gap(px(10.)).pb(px(4.));
        for (qi, q) in questions.iter().enumerate() {
            let picked = self.picked.get(qi).cloned().unwrap_or_default();
            let mut block = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .when(!q.header.is_empty(), |d| d.child(div().px(px(6.)).h(px(18.)).flex().items_center().rounded(px(4.)).bg(theme::rgb(theme::BRAND_TINT)).text_size(px(10.5)).text_color(theme::rgb(theme::ACCENT)).child(q.header.clone())))
                        .child(div().flex_1().min_w_0().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(q.question.clone()))
                        .when(q.multi, |d| d.child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child("varias"))),
                );
            let options = q.options.iter().cloned().chain(std::iter::once((OTHER.to_string(), "escribe tu respuesta en la caja".to_string())));
            for (oi, (label, desc)) in options.enumerate() {
                let on = picked.contains(&label);
                let (l2, multi) = (label.clone(), q.multi);
                block = block.child(
                    div()
                        .id(SharedString::from(format!("chat-q-{qi}-{oi}")))
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .border_1()
                        .border_color(theme::rgb(if on { theme::ACCENT } else { theme::BORDER }))
                        .when(on, |d| d.bg(theme::rgb(theme::BRAND_TINT)))
                        .hover(|s| s.bg(theme::rgb(theme::HOVER)))
                        .child(div().flex_none().pt(px(1.)).text_size(px(12.)).text_color(theme::rgb(theme::ACCENT)).child(match (multi, on) {
                            (true, true) => "☑",
                            (true, false) => "☐",
                            (false, true) => "●",
                            (false, false) => "○",
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT)).child(label))
                                .when(!desc.is_empty(), |d| d.child(div().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(desc))),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_choice(qi, l2.clone(), multi, cx))),
                );
            }
            panel = panel.child(block);
        }
        panel
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(text_button(("chat-q-send", 0), "Responder", true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit_answers(cx))))
                    .child(text_button(("chat-q-skip", 0), "Omitir", false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.picked.clear();
                        this.answer(request_id.clone(), false, cx)
                    }))),
            )
            .into_any_element()
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let busy = self.transcript.busy;
        let question = self.pending_question();
        let pending = self.transcript.pending_permission().is_some() && question.is_none();
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (i, a) in self.attachments.iter().enumerate() {
            let name = a.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            chips = chips.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(8.))
                    .pr(px(4.))
                    .h(px(24.))
                    .rounded(px(5.))
                    .bg(theme::rgb(theme::HOVER))
                    .text_size(px(11.5))
                    .child(gpui::svg().path(if a.image.is_some() { "icons/image.svg" } else { "icons/file.svg" }).size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(name))
                    .when_some(a.image, |d, (w, h)| d.child(div().text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("{w}×{h}"))))
                    .child(
                        div()
                            .id(("chat-att-rm", i))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::rgb(theme::SELECTED)))
                            .child(gpui::svg().path("icons/close.svg").size(px(9.)).text_color(theme::rgb(theme::TEXT_MUTED)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if i < this.attachments.len() {
                                    this.attachments.remove(i);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        let send = div()
            .id("chat-send")
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .bg(theme::rgb(theme::ACCENT))
            .hover(|s| s.opacity(0.85))
            .child(gpui::svg().path(if busy { "icons/action-stop.svg" } else { "icons/send.svg" }).size(px(14.)).text_color(gpui::white()))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| if busy { this.stop(cx) } else { this.send(cx) }));
        let toolbar = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(icon_button("chat-plus", "icons/plus.svg", self.menu == Some(Menu::Actions)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_menu(Menu::Actions, cx))))
            .child(text_chip("chat-slash", "/", self.menu == Some(Menu::Slash)).on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.slash_button(w, cx))))
            .child(text_chip("chat-model", &self.model_name(), self.menu == Some(Menu::Model)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_menu(Menu::Model, cx))))
            .when(matches!(self.target, Target::Local { .. }), |d| d.child(div().pl(px(4.)).text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(self.account.clone())))
            .when(matches!(self.target, Target::Remote { .. }), |d| d.child(div().pl(px(4.)).text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("ssh · {}", self.target.label()))))
            .child(div().flex_1())
            .when(self.transcript.cost_usd > 0., |d| d.child(div().pr(px(6.)).text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("${:.2}", self.transcript.cost_usd))))
            .child(text_chip("chat-mode", mode_label(&self.permission_mode), self.menu == Some(Menu::Mode)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_menu(Menu::Mode, cx))))
            .child(if self.session.is_none() && !busy {
                text_button(("chat-reconnect", 0), "Reconectar", true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reconnect(cx))).into_any_element()
            } else {
                send.into_any_element()
            });
        let mut boxed = div()
            .relative()
            .max_w(px(860.))
            .w_full()
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme::rgb(if pending { theme::ACCENT } else { 0x3a3d44 }))
            .bg(theme::rgb(theme::SIDEBAR_BG))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(e)))
            .when(pending, |d| d.child(div().text_size(px(12.)).text_color(theme::rgb(theme::ACCENT)).child("Claude espera tu permiso arriba.")))
            .when_some(question, |d, (id, _, qs)| d.child(self.render_question(id, qs, cx)))
            .when(!self.attachments.is_empty(), |d| d.child(chips))
            .child(self.composer.clone())
            .child(toolbar);
        if let Some(m) = self.menu {
            boxed = boxed.child(self.render_menu(m, cx));
        }
        div().flex_none().px(px(24.)).pb(px(16.)).child(boxed).into_any_element()
    }
}

fn icon_button(id: &'static str, icon: &'static str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .when(active, |d| d.bg(theme::rgb(theme::SELECTED)))
        .hover(|s| s.bg(theme::rgb(theme::HOVER)))
        .child(gpui::svg().path(icon).size(px(14.)).text_color(theme::rgb(theme::TEXT_MUTED)))
}

fn text_chip(id: &'static str, label: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(8.))
        .h(px(24.))
        .flex()
        .items_center()
        .rounded(px(12.))
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(theme::rgb(theme::TEXT_MUTED))
        .bg(theme::rgb(if active { theme::SELECTED } else { theme::HOVER }))
        .hover(|s| s.text_color(theme::rgb(theme::TEXT)))
        .child(label.to_string())
}

fn text_button(id: (&'static str, usize), label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(12.))
        .h(px(26.))
        .flex()
        .items_center()
        .rounded(px(5.))
        .cursor_pointer()
        .text_size(px(12.))
        .when(primary, |d| d.bg(theme::rgb(theme::ACCENT)).text_color(gpui::white()))
        .when(!primary, |d| d.border_1().border_color(theme::rgb(theme::BORDER)).text_color(theme::rgb(theme::TEXT_MUTED)))
        .hover(|s| s.opacity(0.85))
        .child(label)
}

/// What follows `/` when the composer is a bare command being typed (`/comp`), else None.
fn slash_query(text: &str) -> Option<&str> {
    text.strip_prefix('/').filter(|q| !q.contains(char::is_whitespace))
}

/// A row of the slash list: `/name <hint>` and its description on one line, cut to fit.
fn slash_item(i: usize, c: &claude_chat::SlashCommand, selected: bool) -> gpui::Stateful<gpui::Div> {
    let desc = c.description.trim_end_matches(" (user)").trim_end_matches(" (project)").to_string();
    div()
        .id(("m-slash", i))
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .h(px(28.))
        .cursor_pointer()
        .when(selected, |d| d.bg(theme::rgb(theme::HOVER)))
        .hover(|s| s.bg(theme::rgb(theme::HOVER)))
        .child(
            div()
                .flex_none()
                .flex()
                .gap(px(4.))
                .text_size(px(12.5))
                .child(div().text_color(theme::rgb(theme::TEXT)).child(format!("/{}", c.name)))
                .when(!c.argument_hint.is_empty(), |d| d.child(div().text_color(theme::rgb(theme::TEXT_FAINT)).child(c.argument_hint.clone()))),
        )
        .child(div().flex_1().min_w_0().truncate().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(desc))
}

fn menu_item(id: impl Into<gpui::ElementId>, label: &str, hint: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(10.))
        .h(px(28.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::rgb(theme::HOVER)))
        .child(div().w(px(10.)).text_size(px(10.)).text_color(theme::rgb(theme::ACCENT)).child(if active { "●" } else { "" }))
        .child(div().flex_1().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT)).child(label.to_string()))
        .child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(hint.to_string()))
}

/// "Opus 5.5" from `claude-opus-5-5` (or the alias the user picked).
fn model_label(picked: Option<&str>, reported: &str) -> String {
    if let Some(p) = picked {
        if let Some((label, _)) = MODELS.iter().find(|m| m.1 == p) {
            return label.to_string();
        }
    }
    let m = reported.trim_start_matches("claude-");
    let mut parts = m.split(['-', '[']).filter(|p| !p.is_empty());
    let Some(family) = parts.next() else { return "Modelo".into() };
    let version: Vec<&str> = parts.take_while(|p| p.chars().all(|c| c.is_ascii_digit()) && p.len() <= 2).collect();
    let mut f = family.to_string();
    if let Some(c) = f.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    if version.is_empty() { f } else { format!("{f} {}", version.join(".")) }
}

fn mode_label(mode: &str) -> &'static str {
    match mode {
        "acceptEdits" => "Aceptar ediciones",
        AUTO => "Ejecutar sin preguntar",
        "plan" => "Plan",
        "bypassPermissions" => "Sin preguntar",
        _ => "Preguntar",
    }
}

/// The user's message: a full-width card (as in the VS Code extension). `max_lines`: cut it
/// (the pinned copy at the top).
/// `select`: the full card's text is selectable, under this id.
fn user_card(text: &str, images: usize, max_lines: Option<usize>, select: Option<SharedString>) -> gpui::Div {
    let lines: Vec<&str> = text.lines().collect();
    let cut = max_lines.is_some_and(|m| lines.len() > m);
    let shown = max_lines.map_or(lines.len(), |m| m.min(lines.len()));
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::rgb(theme::BORDER))
        .bg(theme::rgb(theme::SIDEBAR_BG))
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(theme::rgb(theme::TEXT))
        .when(images > 0, |d| {
            d.child(
                div().flex().child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(theme::rgb(theme::HOVER))
                        .text_size(px(11.5))
                        .text_color(theme::rgb(theme::TEXT_MUTED))
                        .child(gpui::svg().path("icons/image.svg").size(px(11.)).text_color(theme::rgb(theme::TEXT_MUTED)))
                        .child(format!("{images} imagen{}", if images == 1 { "" } else { "es" })),
                ),
            )
        })
        .when_some(select.filter(|_| !text.is_empty()), |d, id| d.child(div().min_w_0().child(crate::selectable_text::SelectableText::plain(id, text.to_string()))))
        .when(max_lines.is_some(), |d| d.child(
            div()
                .min_w_0()
                .children(lines[..shown].iter().enumerate().map(|(i, l)| {
                    let l = if l.is_empty() { " ".to_string() } else if cut && i + 1 == shown { format!("{l} …") } else { l.to_string() };
                    div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(l)
                })),
        ))
}

/// One step of Claude's answer on the timeline: a dot and a line down the left side.
fn step(dot: u32, content: impl IntoElement) -> gpui::Div {
    div()
        .relative()
        .w_full()
        .min_w_0()
        .pl(px(20.))
        .child(div().absolute().left(px(3.)).top(px(14.)).bottom(px(-14.)).w(px(1.)).bg(theme::rgb(theme::BORDER)))
        .child(div().absolute().left(px(0.)).top(px(6.)).size(px(7.)).rounded_full().bg(theme::rgb(dot)))
        .child(content)
}

/// A tool's input and output, labelled IN / OUT like the VS Code extension.
fn tool_io(input: String, output: Option<String>) -> gpui::Div {
    let part = |label: &'static str, text: String| {
        div()
            .flex()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .child(div().w(px(28.)).flex_none().text_size(px(10.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(label))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(11.5))
                    .line_height(px(16.))
                    .text_color(theme::rgb(theme::TEXT_MUTED))
                    .children(text.lines().map(|l| div().min_w_0().child(if l.is_empty() { " ".to_string() } else { l.to_string() }))),
            )
    };
    let mut card = div().w_full().min_w_0().flex().flex_col().rounded(px(6.)).border_1().border_color(theme::rgb(theme::BORDER)).bg(theme::rgb(theme::SIDEBAR_BG)).child(part("IN", input));
    if let Some(out) = output {
        card = card.child(div().h(px(1.)).bg(theme::rgb(theme::BORDER))).child(part("OUT", out));
    }
    card
}

/// The user message to pin at the top: the last one that starts above the visible area, with
/// `top` = (first visible item, how far it is scrolled past). None while it is still in view.
fn pinned_question(items: &[Item], top: (usize, gpui::Pixels)) -> Option<usize> {
    let (first, off) = top;
    let ix = items.iter().take(first + 1).rposition(|i| matches!(i, Item::User { .. }))?;
    (ix < first || off > px(24.)).then_some(ix)
}

fn code_box(text: String) -> gpui::Div {
    div()
        .p(px(8.))
        .rounded(px(6.))
        .bg(theme::rgb(theme::HOVER))
        .font_family(theme::MONO_FONT)
        .text_size(px(11.5))
        .line_height(px(16.))
        .text_color(theme::rgb(theme::TEXT_MUTED))
        .children(text.lines().map(|l| div().child(if l.is_empty() { " ".to_string() } else { l.to_string() })).collect::<Vec<_>>())
}

fn clip_lines(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max {
        return text.to_string();
    }
    format!("{}\n… {} líneas más", lines[..max].join("\n"), lines.len() - max)
}

/// What a tool will do, readable: the command, the edit (old → new), the file written…
fn tool_detail(name: &str, input: &serde_json::Value) -> String {
    let s = |k: &str| input.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
    match name {
        "Bash" | "PowerShell" => s("command"),
        "Edit" => format!("{}\n- {}\n+ {}", s("file_path"), s("old_string").replace('\n', "\n- "), s("new_string").replace('\n', "\n+ ")),
        "Write" => format!("{}\n{}", s("file_path"), clip_lines(&s("content"), 20)),
        "Read" => s("file_path"),
        _ => serde_json::to_string_pretty(input).unwrap_or_default(),
    }
}

/// The conversation as Markdown (Copy conversation).
fn transcript_markdown(t: &Transcript) -> String {
    let mut out = String::new();
    for i in &t.items {
        match i {
            Item::User { text, .. } => out.push_str(&format!("**Tú:** {text}\n\n")),
            Item::Assistant { text } => out.push_str(&format!("{text}\n\n")),
            Item::Tool { name, summary, .. } => out.push_str(&format!("> {name} · {summary}\n\n")),
            Item::Permission { tool, answer, .. } => out.push_str(&format!("> permiso {tool}: {}\n\n", if *answer == Some(true) { "permitido" } else { "denegado" })),
            Item::Error(e) => out.push_str(&format!("> error: {e}\n\n")),
        }
    }
    out
}

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

/// Width × height of a PNG / JPEG / GIF / WebP from its header; `None` for other files.
fn image_size(path: &Path) -> Option<(u32, u32)> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    if !IMAGE_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let b = std::fs::read(path).ok()?;
    let be16 = |i: usize| Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as u32);
    if b.starts_with(b"\x89PNG") {
        return Some((u32::from_be_bytes(b.get(16..20)?.try_into().ok()?), u32::from_be_bytes(b.get(20..24)?.try_into().ok()?)));
    }
    if b.starts_with(b"GIF") {
        return Some((u16::from_le_bytes([b[6], b[7]]) as u32, u16::from_le_bytes([*b.get(8)?, *b.get(9)?]) as u32));
    }
    if b.starts_with(&[0xff, 0xd8]) {
        // Walk JPEG segments to the first SOFn.
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xff {
                return Some((0, 0));
            }
            let marker = b[i + 1];
            let len = be16(i + 2)? as usize;
            if (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                return Some((be16(i + 7)?, be16(i + 5)?));
            }
            i += 2 + len;
        }
    }
    Some((0, 0))
}

/// An image file as a base64 image block.
fn image_of(path: &Path) -> Option<Image> {
    use base64::Engine;
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    let media_type = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    let bytes = std::fs::read(path).ok()?;
    Some(Image { media_type: media_type.into(), base64: base64::engine::general_purpose::STANDARD.encode(bytes) })
}

/// The conversation, as its own view so GPUI can reuse its last frame: typing in the composer
/// re-renders the chat page but not every answer's markdown (that made typing lag in long
/// chats). It re-renders when the chat notifies (new output, a tool unfolded, scrolling).
pub struct ChatLog {
    chat: gpui::WeakEntity<ClaudeChat>,
    _observe: Subscription,
}

impl Render for ChatLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let log = self.chat.upgrade().map(|chat| chat.update(cx, |chat, cx| chat.render_log(cx)));
        log.unwrap_or_else(|| div().into_any_element())
    }
}

impl ClaudeChat {
    fn render_log(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        // Follow new output only while the view is at the bottom (scrollbar, keys and wheel
        // all move it; this is read before new content is laid out).
        let max = self.scroll.max_offset().height;
        if max > px(0.) {
            self.stick = -self.scroll.offset().y >= max - px(24.);
        }
        if let Some(log) = &self.log {
            let view = log.entity_id();
            // The conversation was replaced (new chat, a saved session loaded): no stale range.
            let seen = (self.transcript.session_id.clone(), self.transcript.items.len());
            if seen.1 < self.sel_seen.1 || (!self.sel_seen.0.is_empty() && seen.0 != self.sel_seen.0) {
                crate::selectable_text::reset(view);
            }
            self.sel_seen = seen;
            crate::selectable_text::begin_frame(view);
        }
        let items: Vec<Item> = self.transcript.items.clone();
        let waiting = self.transcript.busy && !matches!(items.last(), Some(Item::Assistant { .. }));
        let pending = self.transcript.pending_permission().is_some();
        let mut list = div().id("chat-list").size_full().overflow_y_scroll().track_scroll(&self.scroll).px(px(24.)).py(px(16.));
        let row = |e: gpui::AnyElement| div().w_full().pb(px(14.)).child(div().max_w(px(860.)).w_full().mx_auto().child(e));
        if items.is_empty() {
            list = list.child(
                div()
                    .pt(px(80.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(gpui::svg().path("icons/claude.svg").size(px(28.)).text_color(theme::rgb(theme::ACCENT)))
                    .child(div().text_size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(format!("Claude en {}", self.target.label()))),
            );
        }
        let mut turn_start = 0;
        for (ix, item) in items.iter().enumerate() {
            if matches!(item, Item::User { .. }) {
                turn_start = ix + 1;
            }
            list = list.child(row(self.render_item(ix, item, cx)));
            // End of an answer (the next item is the user's, or it is the last one and the turn is
            // over): copy all the answer's text, like VS Code.
            let ends_turn = match items.get(ix + 1) {
                Some(next) => matches!(next, Item::User { .. }),
                None => !self.transcript.busy,
            };
            if ends_turn && matches!(item, Item::Assistant { .. }) {
                let text = items[turn_start..=ix]
                    .iter()
                    .filter_map(|i| match i {
                        Item::Assistant { text } => Some(text.trim()),
                        _ => None,
                    })
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<_>>()
                    .join("

");
                let copy = crate::claude_chat_md::copy_button(format!("chat-copy-{ix}").into(), text, "Copiar respuesta", &self.on_open);
                list = list.child(div().w_full().pb(px(10.)).mt(px(-10.)).child(div().max_w(px(860.)).w_full().mx_auto().pl(px(14.)).child(copy)));
            }
        }
        if waiting && !pending {
            list = list.child(row(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(theme::rgb(theme::TEXT_MUTED))
                    .child(div().text_color(theme::rgb(theme::ACCENT)).child("✻"))
                    .child("Trabajando…")
                    .into_any_element(),
            ));
        }
        // The question being answered stays at the top while its answer scrolls by (VS Code).
        let pinned = if items.is_empty() { None } else { pinned_question(&items, self.scroll.logical_scroll_top()) };
        let mut area = div().relative().size_full().child(list);
        if let Some(ix) = pinned
            && let Item::User { text, images } = &items[ix]
        {
            let scroll = self.scroll.clone();
            area = area.child(
                div().absolute().top_0().left_0().right_0().px(px(24.)).pt(px(6.)).pb(px(8.)).bg(theme::rgb(theme::EDITOR_BG)).occlude().child(
                    div()
                        .id("chat-pinned")
                        // Clicks stop here: no link or selection in the text underneath.
                        .occlude()
                        .max_w(px(860.))
                        .w_full()
                        .mx_auto()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            scroll.scroll_to_top_of_item(ix);
                            this.stick = false;
                            cx.notify();
                        }))
                        .child(user_card(text, *images, Some(2), None)),
                ),
            );
        }
        // Over everything else: the scrollbar (drag / click the track), and a click anywhere in
        // the conversation gives it the keyboard (arrows, page keys scroll; Ctrl+C copies).
        area = area
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, window, _| window.focus(&this.focus)))
            .child(crate::scroll_bar::scroll_bar(self.scroll.clone(), self.scroll_drag.clone()));
        area.into_any_element()
    }
}

impl Render for ClaudeChat {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let log = match &self.log {
            Some(l) => l.clone(),
            None => {
                let chat = cx.entity();
                let weak = chat.downgrade();
                let l = cx.new(|cx| ChatLog { chat: weak, _observe: cx.observe(&chat, |_, _, cx| cx.notify()) });
                self.log = Some(l.clone());
                l
            }
        };
        div()
            .id("claude-chat")
            .key_context("ClaudeChat")
            .track_focus(&self.focus)
            // Selecting text in the conversation takes the keyboard from the composer, so
            // Ctrl/Cmd+C copies it.
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, window, _| {
                if this.log.as_ref().is_some_and(|l| crate::selectable_text::hovered(l.entity_id(), window)) {
                    window.focus(&this.focus);
                }
            }))
            // The conversation has the keyboard (clicked): arrows, page keys, Home / End scroll.
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if !this.focus.is_focused(window) {
                    return;
                }
                let page = f32::from(this.scroll.bounds().size.height) * 0.9;
                let dy = match e.keystroke.key.as_str() {
                    "up" => -40.,
                    "down" => 40.,
                    "pageup" => -page,
                    "pagedown" | "space" => page,
                    "home" => f32::MIN / 4.,
                    "end" => f32::MAX / 4.,
                    _ => return,
                };
                crate::scroll_bar::scroll_by(&this.scroll, dy);
                cx.stop_propagation();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &crate::text_area::Copy, _, cx| {
                if let Some(text) = this.log.as_ref().and_then(|l| crate::selectable_text::selected_text(l.entity_id())) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
            // Files dragged in from Explorer / Finder become attachments (not tabs).
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                cx.stop_propagation();
                if !paths.paths().is_empty() {
                    this.attach(paths.paths().to_vec(), cx);
                    window.focus(&this.composer.focus_handle(cx));
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::EDITOR_BG))
            .on_scroll_wheel(cx.listener(|this, _: &gpui::ScrollWheelEvent, _, cx| {
                // Stop following output when the user scrolls up; follow again at the bottom.
                let (off, max) = (this.scroll.offset().y, this.scroll.max_offset().height);
                this.stick = -off >= max - px(24.);
                // The pinned question depends on the scroll position.
                cx.notify();
            }))
            .child(div().flex_1().min_h_0().child(gpui::AnyView::from(log).cached(gpui::StyleRefinement::default().size_full())))
            .child(self.render_composer(cx))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn auto_mode_runs_commands_but_not_questions() {
        assert_eq!(super::claude_mode(super::AUTO), "acceptEdits");
        assert_eq!(super::claude_mode("plan"), "plan");
        assert!(super::needs_user("AskUserQuestion") && super::needs_user("ExitPlanMode"));
        assert!(!super::needs_user("Bash") && !super::needs_user("WebFetch"));
    }

    #[test]
    fn unpacks_a_compressed_answer() {
        use base64::Engine as _;
        use std::io::Write as _;
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all("{\"type\":\"user\"}
".as_bytes()).unwrap();
        let packed = format!("gz
{}", base64::engine::general_purpose::STANDARD.encode(gz.finish().unwrap()));
        assert_eq!(super::unpack(packed), "{\"type\":\"user\"}
");
        assert_eq!(super::unpack("plain".into()), "plain");
    }

    use super::*;

    #[test]
    fn slash_query_only_while_typing_the_command() {
        assert_eq!(slash_query("/"), Some(""));
        assert_eq!(slash_query("/comp"), Some("comp"));
        assert_eq!(slash_query("/compact keep todos"), None);
        assert_eq!(slash_query("hola /x"), None);
        assert_eq!(slash_query(""), None);
    }

    #[test]
    fn pins_the_question_scrolled_out_of_view() {
        let user = || Item::User { text: "hola".into(), images: 0 };
        let answer = || Item::Assistant { text: "x".into() };
        let items = vec![user(), answer(), answer(), user(), answer()];
        assert_eq!(pinned_question(&items, (0, px(0.))), None);
        assert_eq!(pinned_question(&items, (1, px(0.))), Some(0));
        assert_eq!(pinned_question(&items, (3, px(5.))), None);
        assert_eq!(pinned_question(&items, (3, px(40.))), Some(3));
        assert_eq!(pinned_question(&items, (4, px(0.))), Some(3));
    }

    #[test]
    fn model_labels() {
        assert_eq!(model_label(None, "claude-opus-5-5"), "Opus 5.5");
        assert_eq!(model_label(None, "claude-haiku-5-5"), "Haiku 5.5");
        assert_eq!(model_label(None, "claude-sonnet-5-5[1m]"), "Sonnet 5.5");
        assert_eq!(model_label(Some("haiku"), "claude-opus-5-5"), "Haiku");
        assert_eq!(model_label(None, ""), "Modelo");
    }

    #[test]
    fn ask_user_question_input() {
        let input = serde_json::json!({"questions": [
            {"question": "¿Dónde?", "header": "Lugar", "multiSelect": false, "options": [{"label": "Aquí", "description": "en esta rama"}, {"label": "Allá", "description": ""}]},
            {"question": "¿Qué?", "header": "Partes", "multiSelect": true, "options": [{"label": "A", "description": "a"}]}
        ]});
        let qs = questions_of(&input);
        assert_eq!(qs.len(), 2);
        assert_eq!((qs[0].header.as_str(), qs[0].question.as_str(), qs[0].multi), ("Lugar", "¿Dónde?", false));
        assert_eq!(qs[0].options[0], ("Aquí".to_string(), "en esta rama".to_string()));
        assert!(qs[1].multi);
        assert!(questions_of(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn image_headers() {
        let dir = std::env::temp_dir().join(format!("jt-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(833u32.to_be_bytes());
        b.extend(129u32.to_be_bytes());
        std::fs::write(&png, &b).unwrap();
        assert_eq!(image_size(&png), Some((833, 129)));
        let txt = dir.join("a.pdf");
        std::fs::write(&txt, b"%PDF").unwrap();
        assert_eq!(image_size(&txt), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
