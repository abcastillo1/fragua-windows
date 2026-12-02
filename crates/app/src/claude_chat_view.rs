//! Claude Code as a chat page (D17): the conversation of a `claude` running in stream-json mode,
//! locally or on a server over ssh. Protocol, transcript and process: crate `claude_chat`.

use std::collections::HashSet;
use std::path::PathBuf;

use claude_chat::{Event, Image, Item, Session, Transcript};
use futures::StreamExt;
use gpui::{ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*, px};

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
pub fn next_chat_number() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Models offered in the chat's model chip (`--model` / `set_model` aliases).
const MODELS: &[(&str, &str)] = &[("Opus", "opus"), ("Sonnet", "sonnet"), ("Haiku", "haiku")];

pub enum ChatEvent {
    /// The session id is known (new chat) or changed: the tab title may follow.
    Titled,
}

pub struct ClaudeChat {
    pub target: Target,
    /// Account the process was started with (local chats; D16).
    account: String,
    model: Option<String>,
    transcript: Transcript,
    session: Option<Session>,
    composer: Entity<TextArea>,
    attachments: Vec<PathBuf>,
    /// Tool rows unfolded by the user (item index).
    open_tools: HashSet<usize>,
    scroll: ScrollHandle,
    /// Follow new output while the user is at the bottom.
    stick: bool,
    error: Option<SharedString>,
    focus: FocusHandle,
    _listen: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ChatEvent> for ClaudeChat {}

impl Focusable for ClaudeChat {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ClaudeChat {
    /// A new conversation, or `resume` a saved one (its earlier messages are shown first).
    pub fn new(target: Target, resume: Option<String>, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            let mut t = TextArea::new("Escribe a Claude… (Enter envía, Shift+Enter salto de línea, pega imágenes)", 2, 12, cx);
            t.submit_on_enter = true;
            t
        });
        let sub = cx.subscribe(&composer, |this, _, e: &TextAreaEvent, cx| match e {
            TextAreaEvent::Submit => this.send(cx),
            TextAreaEvent::PastedImage(p) => {
                this.attachments.push(p.clone());
                cx.notify();
            }
            TextAreaEvent::Cancel => this.stop(cx),
            TextAreaEvent::Changed => {}
        });
        let mut transcript = Transcript::default();
        if let (Some(id), Target::Local { cwd }) = (&resume, &target) {
            let file = crate::claude_sessions::projects_dir().join(crate::claude_sessions::encode_dir(cwd)).join(format!("{id}.jsonl"));
            if let Ok(text) = std::fs::read_to_string(file) {
                transcript = Transcript::from_saved(&text);
            }
            transcript.session_id = id.clone();
        }
        let mut this = ClaudeChat {
            target,
            account: crate::claude_account::active(),
            model: None,
            transcript,
            session: None,
            composer,
            attachments: Vec::new(),
            open_tools: HashSet::new(),
            scroll: ScrollHandle::new(),
            stick: true,
            error: None,
            focus: cx.focus_handle(),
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
        match first {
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
                let mut cmd = platform::command(code_quality::which("claude").unwrap_or_else(|| PathBuf::from("claude")));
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
                let mut cmd = platform::command("ssh");
                cmd.args(ssh_remote::base_options(server, true))
                    .args(["-p".to_string(), server.port_or_default().to_string(), server.destination()])
                    .arg(format!("exec \"$SHELL\" -lc {}", ssh_remote::shell_quote(&inner)));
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
            Event::RateLimit { five_hour, seven_day } if matches!(self.target, Target::Local { .. }) => {
                crate::claude_account::note_usage(&self.account, *five_hour, *seven_day);
                cx.defer(|cx| cx.refresh_windows());
            }
            Event::Closed(_) => self.session = None,
            _ => {}
        }
        let titled = matches!(ev, Event::Init { .. });
        if self.transcript.apply(ev) {
            if self.stick {
                self.scroll.scroll_to_bottom();
            }
            if titled {
                cx.emit(ChatEvent::Titled);
            }
            cx.notify();
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).content.trim().to_string();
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
        let images: Vec<Image> = self.attachments.iter().filter_map(|p| image_of(p)).collect();
        let Some(session) = &self.session else { return };
        match session.send(&text, &images) {
            Ok(()) => {
                let first = self.transcript.items.is_empty();
                self.transcript.push_user(&text, images.len());
                self.attachments.clear();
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

    fn pick_model(&mut self, model: &str, cx: &mut Context<Self>) {
        self.model = Some(model.to_string());
        if let Some(s) = &self.session {
            let _ = s.set_model(model);
        }
        cx.notify();
    }

    fn reconnect(&mut self, cx: &mut Context<Self>) {
        let resume = Some(self.transcript.session_id.clone()).filter(|s| !s.is_empty());
        self.start(resume, cx);
    }

    // ---- rendering ------------------------------------------------------------------------

    fn render_item(&self, ix: usize, item: &Item, cx: &mut Context<Self>) -> gpui::AnyElement {
        match item {
            Item::User { text, images } => div()
                .flex()
                .justify_end()
                .child(
                    div()
                        .max_w(px(640.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .bg(theme::rgb(theme::HOVER))
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(theme::rgb(theme::TEXT))
                        .when(*images > 0, |d| d.child(div().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(format!("{images} imagen{}", if *images == 1 { "" } else { "es" }))))
                        .children(text.lines().map(|l| div().child(if l.is_empty() { " ".to_string() } else { l.to_string() }))),
                )
                .into_any_element(),
            Item::Assistant { text } => div().flex().flex_col().gap(px(8.)).children(crate::plugins::detail::markdown(text)).into_any_element(),
            Item::Tool { name, summary, input, result, is_error, .. } => {
                let open = self.open_tools.contains(&ix);
                let running = result.is_none();
                let dot = if running { theme::INFO } else if *is_error { 0xe06c75 } else { 0x98c379 };
                let mut row = div().flex().flex_col().gap(px(4.)).child(
                    div()
                        .id(("chat-tool", ix))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .child(div().size(px(7.)).flex_none().rounded_full().bg(theme::rgb(dot)))
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(name.clone()))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_family(theme::MONO_FONT).text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(summary.clone()))
                        .child(gpui::svg().path("icons/chevron-down.svg").size(px(9.)).text_color(theme::rgb(theme::TEXT_FAINT)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.open_tools.remove(&ix) {
                                this.open_tools.insert(ix);
                            }
                            cx.notify();
                        })),
                );
                if open {
                    row = row.child(code_box(tool_detail(name, input)));
                    if let Some(r) = result {
                        row = row.child(code_box(clip_lines(r, 40)));
                    }
                }
                row.into_any_element()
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
                    .bg(theme::rgb(theme::EDITOR_BG))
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
                                .child(button(("chat-allow", ix), "Permitir", true).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer(r1.clone(), true, cx))))
                                .child(button(("chat-deny", ix), "Denegar", false).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.answer(r2.clone(), false, cx)))),
                        )
                        .into_any_element()
                    }
                }
            }
            Item::Error(e) => div().text_size(px(12.5)).text_color(theme::rgb(0xe06c75)).child(e.clone()).into_any_element(),
        }
    }
}

fn button(id: (&'static str, usize), label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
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

/// A pasted image file as a base64 image block.
fn image_of(path: &PathBuf) -> Option<Image> {
    use base64::Engine;
    let bytes = std::fs::read(path).ok()?;
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    let media_type = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    Some(Image { media_type: media_type.into(), base64: base64::engine::general_purpose::STANDARD.encode(bytes) })
}

impl Render for ClaudeChat {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items: Vec<Item> = self.transcript.items.clone();
        let busy = self.transcript.busy;
        let waiting = busy && !matches!(items.last(), Some(Item::Assistant { .. }));
        let pending = self.transcript.pending_permission().is_some();
        let mut list = div().id("chat-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).px(px(24.)).py(px(16.));
        let mut col = div().flex().flex_col().gap(px(14.)).max_w(px(860.)).w_full().mx_auto();
        if items.is_empty() {
            col = col.child(div().pt(px(80.)).flex().flex_col().items_center().gap(px(8.)).child(gpui::svg().path("icons/claude.svg").size(px(28.)).text_color(theme::rgb(theme::ACCENT))).child(div().text_size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(format!("Claude en {}", self.target.label()))));
        }
        for (ix, item) in items.iter().enumerate() {
            col = col.child(self.render_item(ix, item, cx));
        }
        if waiting && !pending {
            col = col.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child("Claude está trabajando…"));
        }
        list = list.child(col);

        let mut chips = div().flex().items_center().gap(px(6.)).text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_FAINT));
        for (label, id) in MODELS {
            let active = self.model.as_deref() == Some(*id) || (self.model.is_none() && self.transcript.model.contains(id));
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("chat-model-{id}")))
                    .px(px(7.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(theme::rgb(theme::SELECTED)).text_color(theme::rgb(theme::TEXT)))
                    .hover(|s| s.bg(theme::rgb(theme::HOVER)))
                    .child(*label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_model(id, cx))),
            );
        }
        if let Target::Local { .. } = self.target {
            chips = chips.child(div().pl(px(6.)).child(format!("cuenta: {}", self.account)));
        }
        if self.transcript.cost_usd > 0. {
            chips = chips.child(div().pl(px(6.)).child(format!("${:.2}", self.transcript.cost_usd)));
        }

        let action = if busy {
            button(("chat-stop", 0), "Detener", false).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop(cx))).into_any_element()
        } else if self.session.is_none() {
            button(("chat-reconnect", 0), "Reconectar", true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reconnect(cx))).into_any_element()
        } else {
            button(("chat-send", 0), "Enviar", true).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send(cx))).into_any_element()
        };
        let composer = div()
            .flex_none()
            .px(px(24.))
            .pb(px(16.))
            .child(
                div()
                    .max_w(px(860.))
                    .w_full()
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme::rgb(if pending { theme::ACCENT } else { theme::BORDER }))
                    .bg(theme::rgb(theme::SIDEBAR_BG))
                    .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(12.)).text_color(theme::rgb(0xe06c75)).child(e)))
                    .when(!self.attachments.is_empty(), |d| d.child(div().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(format!("{} imagen(es) adjunta(s)", self.attachments.len()))))
                    .when(pending, |d| d.child(div().text_size(px(12.)).text_color(theme::rgb(theme::ACCENT)).child("Claude espera tu permiso arriba.")))
                    .child(self.composer.clone())
                    .child(div().flex().items_center().child(chips).child(div().flex_1()).child(action)),
            );
        div()
            .id("claude-chat")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::EDITOR_BG))
            .on_scroll_wheel(cx.listener(|this, _: &gpui::ScrollWheelEvent, _, _| {
                // Stop following output when the user scrolls up; follow again at the bottom.
                let (off, max) = (this.scroll.offset().y, this.scroll.max_offset().height);
                this.stick = -off >= max - px(24.);
            }))
            .child(list)
            .child(composer)
    }
}
