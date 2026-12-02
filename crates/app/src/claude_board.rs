//! Claude sessions board (sidebar "Claude" mode): every Claude Code terminal of every open
//! window, with what it is doing (from our hooks), how long, context and cost, and a click to
//! jump to it.

use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, ClickEvent, Context, FontWeight, SharedString, Window, WindowHandle, div, prelude::*, px};

use crate::terminal_view::{ClaudeStatus, TerminalView};
use crate::theme;
use crate::workspace::Workspace;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaudeState {
    /// Running a turn (prompt submitted, tools running).
    Working,
    /// Waiting for a permission or an answer.
    NeedsInput,
    /// Finished its turn.
    Done,
}

/// What Claude is doing in one terminal, built from hook events.
#[derive(Clone, Debug, Default)]
pub struct ClaudeActivity {
    pub state: Option<ClaudeState>,
    /// When `state` began.
    pub since: Option<Instant>,
    /// Start of the current (or last) turn.
    pub turn_start: Option<Instant>,
    /// Length of the last finished turn.
    pub last_turn: Option<Duration>,
    /// Last prompt the user sent.
    pub prompt: Option<String>,
    /// Last tool run in this turn ("Edit · lib.rs").
    pub tool: Option<String>,
    /// Tools run in this turn.
    pub tools: u32,
    /// Notification text while waiting ("Claude needs your permission to use Bash").
    pub message: Option<String>,
    pub turns: u32,
}

impl ClaudeActivity {
    /// Apply a hook event. Returns true when the state changed (worth repainting other windows).
    pub fn apply(&mut self, event: &str, prompt: Option<String>, tool: Option<String>, message: Option<String>) -> bool {
        let now = Instant::now();
        let before = self.state;
        match event {
            "UserPromptSubmit" => {
                self.state = Some(ClaudeState::Working);
                self.since = Some(now);
                self.turn_start = Some(now);
                self.prompt = prompt.filter(|p| !p.trim().is_empty()).or(self.prompt.take());
                self.tool = None;
                self.tools = 0;
                self.message = None;
                self.turns += 1;
            }
            "PreToolUse" => {
                if self.state != Some(ClaudeState::Working) {
                    self.state = Some(ClaudeState::Working);
                    self.since = Some(now);
                    self.turn_start.get_or_insert(now);
                }
                self.message = None;
                self.tool = tool.or(self.tool.take());
                self.tools += 1;
            }
            "Notification" => {
                self.state = Some(ClaudeState::NeedsInput);
                self.since = Some(now);
                self.message = message;
            }
            "Stop" => {
                self.state = Some(ClaudeState::Done);
                self.since = Some(now);
                self.last_turn = self.turn_start.map(|t| now - t);
                self.message = None;
            }
            "SessionEnd" => *self = Self::default(),
            _ => {}
        }
        self.state != before
    }
}

/// One session row, copied out of whichever window owns the terminal.
struct Row {
    window: WindowHandle<Workspace>,
    mine: bool,
    project: String,
    /// Project icon file (configured or by convention), if any.
    icon: Option<std::path::PathBuf>,
    terminal_id: String,
    title: SharedString,
    activity: ClaudeActivity,
    status: Option<ClaudeStatus>,
}

fn rows_of(ws: &Workspace, window: WindowHandle<Workspace>, mine: bool, cx: &App) -> Vec<Row> {
    let project = ws.active_project().map(|p| p.name.clone()).unwrap_or_else(|| "Sin proyecto".into());
    let icon = ws.active_project().and_then(|p| p.icon_path());
    ws.terminals
        .values()
        .flat_map(|t| t.tabs.iter())
        .map(|t| t.read(cx))
        .filter(|t: &&TerminalView| !t.has_exited() && (t.activity.state.is_some() || t.claude_status.is_some()))
        .map(|t| Row {
            window,
            mine,
            project: project.clone(),
            icon: icon.clone(),
            terminal_id: t.jt_id.clone(),
            title: t.repository.clone().map(SharedString::from).unwrap_or_else(|| t.title()),
            activity: t.activity.clone(),
            status: t.claude_status.clone(),
        })
        .collect()
}

fn rank(a: &ClaudeActivity) -> u8 {
    match a.state {
        Some(ClaudeState::NeedsInput) => 0,
        Some(ClaudeState::Working) => 1,
        Some(ClaudeState::Done) => 2,
        None => 3,
    }
}

/// "45s", "4m 12s", "1h 05m".
pub fn short_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    }
}

impl Workspace {
    fn board_rows(&self, window: &Window, cx: &App) -> Vec<Row> {
        let me = window.window_handle();
        let mut rows = Vec::new();
        if let Some(h) = me.downcast::<Workspace>() {
            rows.extend(rows_of(self, h, true, cx));
        }
        for w in crate::workspace::workspace_windows(cx) {
            if AnyWindowHandle::from(w) == me {
                continue;
            }
            if let Ok(ws) = w.read(cx) {
                rows.extend(rows_of(ws, w, false, cx));
            }
        }
        rows.sort_by(|a, b| rank(&a.activity).cmp(&rank(&b.activity)).then_with(|| b.mine.cmp(&a.mine)).then_with(|| a.project.cmp(&b.project)));
        rows
    }

    /// Sessions waiting for the user, across all windows (badge on the sidebar tab).
    pub(crate) fn claude_needs_you(&self, window: &Window, cx: &App) -> usize {
        self.board_rows(window, cx).iter().filter(|r| r.activity.state == Some(ClaudeState::NeedsInput)).count()
    }

    fn jump_to_session(&mut self, target: WindowHandle<Workspace>, mine: bool, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if mine {
            self.focus_terminal_id(&id, window, cx);
            return;
        }
        cx.defer(move |cx| {
            cx.activate(true);
            let _ = target.update(cx, |ws, window, cx| {
                window.activate_window();
                ws.focus_terminal_id(&id, window, cx);
            });
        });
    }

    /// Repaint every second while the board is on screen (elapsed times, other windows).
    pub(crate) fn ensure_board_tick(&mut self, cx: &mut Context<Self>) {
        if self.board_tick.is_some() {
            return;
        }
        self.board_tick = Some(cx.spawn(async move |this, cx| {
            loop {
                gpui::Timer::after(Duration::from_secs(1)).await;
                let keep = this
                    .update(cx, |this, cx| {
                        let on = this.claude_board_visible();
                        if on {
                            cx.notify();
                        } else {
                            this.board_tick = None;
                        }
                        on
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }

    pub(crate) fn render_claude_board(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        // Just opened (no tick yet): pick up sessions saved since last time.
        if self.board_tick.is_none() {
            self.reload_claude_history(cx);
        }
        self.ensure_board_tick(cx);
        let rows = self.board_rows(window, cx);
        let count = |s: ClaudeState| rows.iter().filter(|r| r.activity.state == Some(s)).count();
        let (needs, working, done) = (count(ClaudeState::NeedsInput), count(ClaudeState::Working), count(ClaudeState::Done));
        let mut summary = Vec::new();
        if needs > 0 {
            summary.push(format!("{needs} te necesita{}", if needs == 1 { "" } else { "n" }));
        }
        if working > 0 {
            summary.push(format!("{working} trabajando"));
        }
        if done > 0 {
            summary.push(format!("{done} listo{}", if done == 1 { "" } else { "s" }));
        }
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .pt(px(6.))
            .pb(px(8.))
            .child(div().flex_1().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT_FAINT)).child("CLAUDE SESSIONS"))
            .child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(summary.join(" · ")))
            .child(
                div()
                    .id("claude-new-chat")
                    .px(px(8.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_size(px(11.))
                    .border_1()
                    .border_color(theme::rgb(theme::BORDER))
                    .text_color(theme::rgb(theme::TEXT_MUTED))
                    .hover(|s| s.bg(theme::rgb(theme::HOVER)).text_color(theme::rgb(theme::TEXT)))
                    .child("+ Nuevo chat")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.new_claude_chat(window, cx))),
            );
        let mut list = div().flex().flex_col().gap(px(8.)).px(px(10.)).pb(px(8.));
        if rows.is_empty() {
            list = list.child(
                div()
                    .px(px(6.))
                    .py(px(10.))
                    .text_size(px(12.5))
                    .text_color(theme::rgb(theme::TEXT_FAINT))
                    .child("No hay sesiones de Claude abiertas. Abre una con ⌘⇧C o desde el + de las terminales; aquí verás qué hace cada una, cuánto lleva y cuándo te necesita."),
            );
        }
        let now = Instant::now();
        for (i, r) in rows.into_iter().enumerate() {
            list = list.child(self.render_session_card(i, r, now, cx));
        }
        let accounts = self.render_claude_accounts(cx);
        let history = self.render_claude_history(cx);
        div().id("claude-board").flex().flex_col().size_full().overflow_y_scroll().child(accounts).child(header).child(list).child(history).into_any_element()
    }

    /// Account & usage (D16): the active account with its last seen usage; the others fold
    /// out under it.
    fn render_claude_accounts(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        // Remote project: the Claude login of the server (its own ~/.claude), read-only here.
        if let Some((_, root)) = self.active_remote() {
            let me = match (&self.claude_remote_email, self.claude_history_task.is_some()) {
                (Some(e), _) => e.clone(),
                (None, true) => "Cargando…".into(),
                (None, false) => "Claude no ha iniciado sesión en el servidor".into(),
            };
            let usage = crate::claude_account::usage(&remote_account_key(&root.server)).unwrap_or_default();
            return div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(8.))
                .px(px(14.))
                .pt(px(6.))
                .pb(px(14.))
                .child(div().flex().gap(px(6.)).child(section_title("CUENTA Y USO")).child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("· ssh {}", root.server.name))))
                .child(div().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(me))
                .child(usage_row("Sesión (5h)", usage.five_hour))
                .child(usage_row("Semanal (7 días)", usage.seven_day))
                .into_any_element();
        }
        let active = crate::claude_account::active();
        let list = crate::claude_account::list();
        let label = |a: &claude_accounts::Account| a.email.clone().unwrap_or_else(|| a.name.clone());
        let me = list.iter().find(|a| a.name == active).map(label).unwrap_or_else(|| active.clone());
        let open = self.claude_accounts_open;
        let mut col = div().flex().flex_col().flex_none().gap(px(8.)).px(px(14.)).pt(px(6.)).pb(px(14.)).child(section_title("CUENTA Y USO")).child(
            div()
                .id("claude-acc-me")
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(theme::rgb(theme::TEXT))
                .hover(|s| s.text_color(theme::rgb(theme::ACCENT)))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(me))
                .child(gpui::svg().path("icons/chevron-down.svg").size(px(9.)).text_color(theme::rgb(theme::TEXT_FAINT)))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.claude_accounts_open = !this.claude_accounts_open;
                    if this.claude_accounts_open {
                        crate::claude_account::refresh();
                    }
                    cx.notify();
                })),
        );
        if open {
            let mut menu = div().flex().flex_col().py(px(2.)).rounded(px(6.)).border_1().border_color(theme::rgb(theme::BORDER));
            for acc in list.iter().filter(|a| a.name != active) {
                let name = acc.name.clone();
                let hint = if acc.logged_in { crate::claude_account::usage_hint(&acc.name) } else { "iniciar sesión".into() };
                menu = menu.child(menu_row(SharedString::from(format!("claude-acc-{}", acc.name)), label(acc), hint).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.claude_accounts_open = false;
                    if crate::claude_account::is_logged_in(&name) {
                        this.use_claude_account(&name, cx);
                    } else {
                        let cwd = this.active_project().and_then(|p| p.default_cwd());
                        this.login_claude_account(&name, cwd, None, window, cx);
                    }
                })));
            }
            menu = menu.child(menu_row("claude-acc-add".into(), "+ Agregar cuenta".into(), String::new()).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.claude_accounts_open = false;
                let cwd = this.active_project().and_then(|p| p.default_cwd());
                this.new_claude_account(cwd, None, window, cx);
            })));
            col = col.child(menu);
        }
        let usage = crate::claude_account::usage(&active).unwrap_or_default();
        col = col.child(usage_row("Sesión (5h)", usage.five_hour)).child(usage_row("Semanal (7 días)", usage.seven_day));
        col.into_any_element()
    }

    /// Saved sessions of every project, newest first; a click resumes one in a new terminal.
    fn render_claude_history(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut col = div().flex().flex_col().flex_none().px(px(14.)).pt(px(10.)).pb(px(16.)).child(div().pb(px(6.)).child(section_title("HISTORIAL")));
        // Remote project: sessions saved on the server; a click resumes one there.
        if let Some((_, root)) = self.active_remote() {
            if self.claude_remote_history.is_empty() {
                col = col.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(if self.claude_history_task.is_some() { "Cargando…" } else { "Sin sesiones guardadas en el servidor." }));
            }
            for (i, s) in self.claude_remote_history.iter().enumerate() {
                let (id, dir, server, title) = (s.info.id.clone(), s.cwd.clone().unwrap_or_else(|| root.path.clone()), root.server.clone(), s.info.title.clone());
                col = col.child(
                    history_row(("claude-rhist", i), s.info.title.clone(), crate::claude_sessions::ago(s.info.modified), s.info.modified.elapsed().is_ok_and(|d| d.as_secs() < 120)).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.open_claude_chat(crate::claude_chat_view::Target::Remote { server: server.clone(), dir: dir.clone() }, Some(id.clone()), Some(title.clone()), window, cx);
                    })),
                );
            }
            return col.into_any_element();
        }
        if self.claude_history.is_empty() {
            col = col.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(if self.claude_history_task.is_some() { "Cargando…" } else { "Sin sesiones guardadas." }));
        }
        for (i, s) in self.claude_history.iter().enumerate() {
            let (id, cwd, title) = (s.info.id.clone(), s.cwd.clone(), s.info.title.clone());
            col = col.child(
                div()
                    .id(("claude-hist", i))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .px(px(6.))
                    .mx(px(-6.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::rgb(theme::HOVER)))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(s.info.title.clone()))
                    .child(div().flex_none().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(crate::claude_sessions::ago(s.info.modified)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_claude_session(cwd.clone(), id.clone(), Some(title.clone()), window, cx))),
            );
        }
        col.into_any_element()
    }

    /// Re-read the history in the background (on opening the board, not on a timer).
    pub(crate) fn reload_claude_history(&mut self, cx: &mut Context<Self>) {
        if let Some((_, root)) = self.active_remote() {
            let (server, script) = (root.server.clone(), crate::claude_sessions::remote_listing(&root.path));
            let task = cx.background_executor().spawn(async move {
                let conn = crate::remote_project::conn(&server)?;
                let list = conn.run(&script).map(|r| crate::claude_sessions::parse_remote_listing(&r.stdout, 30)).unwrap_or_default();
                let email = conn.run(REMOTE_EMAIL).ok().map(|r| r.stdout.trim().to_string()).filter(|e| e.contains('@'));
                if let Some((five, week)) = conn.run(REMOTE_USAGE).ok().and_then(|r| parse_usage(&r.stdout)) {
                    crate::claude_account::note_usage(&remote_account_key(&server), five, week);
                }
                Ok::<_, String>((list, email, server))
            });
            self.claude_history_task = Some(cx.spawn(async move |this, cx| {
                let res = task.await;
                let server = match res {
                    Ok((list, email, server)) => {
                        let _ = this.update(cx, |this, cx| {
                            this.claude_remote_history = list;
                            this.claude_remote_email = email;
                            cx.notify();
                        });
                        Some(server)
                    }
                    Err(_) => None,
                };
                let _ = this.update(cx, |this, cx| {
                    this.claude_history_task = None;
                    cx.notify();
                });
                // The usage refreshed in the background on the server: read it once it is there.
                let Some(server) = server else { return };
                cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
                let usage = cx
                    .background_executor()
                    .spawn(async move {
                        let r = crate::remote_project::conn(&server).ok()?.run(REMOTE_USAGE_READ).ok()?;
                        parse_usage(&r.stdout).map(|u| (server, u))
                    })
                    .await;
                if let Some((server, (five, week))) = usage {
                    crate::claude_account::note_usage(&remote_account_key(&server), five, week);
                    let _ = this.update(cx, |_, cx| cx.notify());
                }
            }));
            return;
        }
        let task = cx.background_executor().spawn(async { crate::claude_sessions::recent_sessions(30) });
        self.claude_history_task = Some(cx.spawn(async move |this, cx| {
            let list = task.await;
            let _ = this.update(cx, |this, cx| {
                this.claude_history = list;
                this.claude_history_task = None;
                cx.notify();
            });
        }));
    }
}

/// The server's Claude login, from `.claude.json` (only the email field; never credentials).
const REMOTE_EMAIL: &str = r#"grep -o '"emailAddress": *"[^"]*"' "${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json" 2>/dev/null | head -n 1 | sed 's/.*"\([^"]*\)"$/\1/'"#;

/// The server's plan usage, asked of its own `claude` (`get_usage`: no message sent, no tokens
/// spent). Starting `claude` takes seconds and the project's connection is shared (opening a
/// chat, the file tree), so this answers at once with the last value kept on the server and
/// refreshes it in the background when older than a minute; [`REMOTE_USAGE_READ`] picks it up.
/// `claude` comes from the login shell's PATH when it is not on the plain one.
const REMOTE_USAGE: &str = r#"f="${XDG_CACHE_HOME:-$HOME/.cache}/fragua/claude-usage"; cat "$f" 2>/dev/null; [ -n "$(find "$f" -mmin -1 2>/dev/null)" ] && exit 0; mkdir -p "${f%/*}"; ( c=$(command -v claude || "$SHELL" -lc 'command -v claude' 2>/dev/null | tail -n 1); [ -n "$c" ] || exit 0; printf '%s
%s
' '{"type":"control_request","request_id":"i1","request":{"subtype":"initialize"}}' '{"type":"control_request","request_id":"u1","request":{"subtype":"get_usage","skip_behaviors":true}}' | timeout 40 "$c" -p --input-format stream-json --output-format stream-json --verbose 2>/dev/null | grep -m 1 '"request_id":"u1"' > "$f.tmp" && mv "$f.tmp" "$f" ) >/dev/null 2>&1 </dev/null &"#;
const REMOTE_USAGE_READ: &str = r#"cat "${XDG_CACHE_HOME:-$HOME/.cache}/fragua/claude-usage" 2>/dev/null"#;

/// (5-hour, weekly) windows as (used %, resets_at unix secs) from a `get_usage` answer.
#[allow(clippy::type_complexity)]
fn parse_usage(out: &str) -> Option<(Option<(f32, i64)>, Option<(f32, i64)>)> {
    let v: serde_json::Value = serde_json::from_str(out.lines().find(|l| l.contains("\"u1\""))?).ok()?;
    let limits = &v["response"]["response"]["rate_limits"];
    let window = |w: &serde_json::Value| {
        let used = w["utilization_precise"].as_f64().or(w["utilization"].as_f64())? as f32;
        let resets = w["resets_at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(0, |t| t.timestamp());
        Some((used, resets))
    };
    let (five, week) = (window(&limits["five_hour"]), window(&limits["seven_day"]));
    (five.is_some() || week.is_some()).then_some((five, week))
}

/// Usage of a server's Claude login is kept under this name (next to the local accounts').
pub(crate) fn remote_account_key(server: &workspace_state::SshServer) -> String {
    format!("ssh:{}:{}", server.destination(), server.port_or_default())
}

/// `live`: written in the last two minutes, so a Claude is working on it right now (blue dot).
fn history_row(id: impl Into<gpui::ElementId>, title: String, ago: String, live: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(26.))
        .px(px(6.))
        .mx(px(-6.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::rgb(theme::HOVER)))
        .when(live, |d| d.child(div().flex_none().size(px(6.)).rounded_full().bg(theme::rgb(theme::INFO))))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(title))
        .child(div().flex_none().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(ago))
}

fn section_title(text: &'static str) -> gpui::Div {
    div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT_FAINT)).child(text)
}

fn menu_row(id: SharedString, label: String, hint: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(26.))
        .px(px(8.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::rgb(theme::HOVER)))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(label))
        .child(div().flex_none().text_size(px(10.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(hint))
}

/// "Sesión (5h)  21%", a bar, and when it resets. No data yet: an empty bar and "—".
fn usage_row(label: &'static str, w: Option<workspace_state::UsageWindow>) -> gpui::Div {
    let pct = w.map(|w| w.used.clamp(0., 100.)).unwrap_or(0.);
    let color = if pct >= 90. { 0xe06c75 } else if pct >= 70. { 0xe5c07b } else { theme::INFO };
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .flex()
                .text_size(px(12.))
                .child(div().flex_1().text_color(theme::rgb(theme::TEXT_MUTED)).child(label))
                .child(div().font_family(theme::MONO_FONT).text_color(theme::rgb(theme::TEXT)).child(match w {
                    Some(_) => format!("{pct:.0}%"),
                    None => "—".into(),
                })),
        )
        .child(div().w_full().h(px(4.)).rounded_full().bg(theme::rgb(0x2e3138)).child(div().h_full().rounded_full().w(gpui::relative(pct / 100.)).bg(theme::rgb(color))))
        .when_some(w.map(|w| w.resets_at).filter(|t| *t > 0), |d, t| d.child(div().text_size(px(10.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("Se reinicia en {}", crate::terminal_view::resets_in(t)))))
}

impl Workspace {

    fn render_session_card(&self, i: usize, r: Row, now: Instant, cx: &mut Context<Self>) -> gpui::AnyElement {
        let a = &r.activity;
        let since = a.since.map(|s| now.saturating_duration_since(s)).unwrap_or_default();
        let (dot, label, right) = match a.state {
            Some(ClaudeState::NeedsInput) => (0xe5c07b, "Te necesita".to_string(), short_duration(since)),
            Some(ClaudeState::Working) => (theme::INFO, "Trabajando".to_string(), short_duration(a.turn_start.map(|t| now.saturating_duration_since(t)).unwrap_or(since))),
            Some(ClaudeState::Done) => (
                0x98c379,
                match a.last_turn {
                    Some(d) => format!("Terminó en {}", short_duration(d)),
                    None => "Terminó".into(),
                },
                format!("hace {}", short_duration(since)),
            ),
            None => (0x5c6370, "Inactiva".to_string(), String::new()),
        };
        let border = if a.state == Some(ClaudeState::NeedsInput) { 0x7a6232 } else { theme::BORDER };
        let detail = match a.state {
            Some(ClaudeState::NeedsInput) => a.message.clone(),
            Some(ClaudeState::Working) => a.tool.clone().map(|t| format!("▸ {t}")),
            _ => None,
        };
        let status = r.status.clone();
        let (target, mine, id) = (r.window, r.mine, r.terminal_id.clone());
        div()
            .id(("claude-session", i))
            .flex()
            .flex_col()
            .gap(px(5.))
            .p(px(10.))
            .rounded(px(8.))
            .bg(theme::rgb(theme::EDITOR_BG))
            .border_1()
            .border_color(theme::rgb(border))
            .cursor_pointer()
            .hover(|s| s.bg(theme::rgb(theme::HOVER)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.jump_to_session(target, mine, id.clone(), window, cx)))
            // Project: icon + name, so each card says at a glance where it runs.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(match r.icon.clone() {
                        Some(path) => gpui::img(path).size(px(16.)).flex_none().rounded(px(4.)).object_fit(gpui::ObjectFit::Contain).into_any_element(),
                        None => gpui::svg().path("icons/repo.svg").size(px(14.)).flex_none().text_color(theme::rgb(theme::ACCENT)).into_any_element(),
                    })
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.5)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT_MUTED)).child(r.project.clone()))
                    .child(div().flex_none().text_size(px(11.)).font_family(theme::MONO_FONT).text_color(theme::rgb(theme::TEXT_MUTED)).child(right)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(div().size(px(8.)).flex_none().rounded_full().bg(theme::rgb(dot)))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(r.title.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .text_size(px(11.))
                    .child(div().text_color(theme::rgb(dot)).child(label))
                    .when(a.tools > 0, |d| d.child(div().text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("· {} tools", a.tools)))),
            )
            .when_some(a.prompt.clone(), |d, p| {
                let one: String = p.split_whitespace().collect::<Vec<_>>().join(" ");
                let one = if one.chars().count() > 160 { format!("{}…", one.chars().take(160).collect::<String>()) } else { one };
                d.child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme::rgb(theme::TEXT_MUTED)).line_clamp(2).child(one))
            })
            .when_some(detail, |d, t| d.child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.5)).font_family(theme::MONO_FONT).text_color(theme::rgb(theme::TEXT_FAINT)).child(t)))
            .when_some(status, |d, st| {
                let pct = st.ctx_pct.clamp(0., 100.);
                let bar = if pct >= 85. { 0xe06c75 } else if pct >= 65. { 0xe5c07b } else { theme::INFO };
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .pt(px(2.))
                        .text_size(px(10.5))
                        .text_color(theme::rgb(theme::TEXT_FAINT))
                        .when(!st.model.is_empty(), |d| d.child(st.model.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child("ctx")
                                .child(div().w(px(40.)).h(px(4.)).rounded_full().bg(theme::rgb(0x2e3138)).child(div().h_full().rounded_full().w(px(40. * pct / 100.)).bg(theme::rgb(bar))))
                                .child(format!("{pct:.0}%")),
                        )
                        .when(st.cost_usd > 0., |d| d.child(format!("${:.2}", st.cost_usd))),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_follows_hooks() {
        let mut a = ClaudeActivity::default();
        assert!(a.apply("UserPromptSubmit", Some("fix the bug".into()), None, None));
        assert_eq!(a.state, Some(ClaudeState::Working));
        assert!(!a.apply("PreToolUse", None, Some("Edit · lib.rs".into()), None));
        a.apply("PreToolUse", None, Some("Bash · cargo test".into()), None);
        assert_eq!((a.tools, a.tool.as_deref()), (2, Some("Bash · cargo test")));
        assert!(a.apply("Notification", None, None, Some("needs permission".into())));
        assert_eq!(a.state, Some(ClaudeState::NeedsInput));
        // Approving the permission resumes tools: back to working, message cleared.
        assert!(a.apply("PreToolUse", None, Some("Bash · ls".into()), None));
        assert_eq!((a.state, a.message.clone()), (Some(ClaudeState::Working), None));
        assert!(a.apply("Stop", None, None, None));
        assert!(a.last_turn.is_some());
        assert_eq!(a.prompt.as_deref(), Some("fix the bug"));
        a.apply("SessionEnd", None, None, None);
        assert_eq!(a.state, None);
    }

    #[test]
    fn durations() {
        assert_eq!(short_duration(Duration::from_secs(45)), "45s");
        assert_eq!(short_duration(Duration::from_secs(252)), "4m 12s");
        assert_eq!(short_duration(Duration::from_secs(3900)), "1h 05m");
    }
}

#[cfg(test)]
mod usage_tests {
    #[test]
    fn reads_a_get_usage_answer() {
        let out = r#"{"type":"control_response","response":{"subtype":"success","request_id":"u1","response":{"rate_limits":{"five_hour":{"utilization":62,"utilization_precise":61.6,"resets_at":"2026-12-02T18:39:59.926496+00:00"},"seven_day":{"utilization":63,"resets_at":"2026-12-08T06:59:59+00:00"}}}}}"#;
        let (five, week) = super::parse_usage(out).unwrap();
        assert_eq!(five, Some((61.6, 1796236799)));
        assert_eq!(week, Some((63., 1796713199)));
        assert_eq!(super::parse_usage(""), None);
    }
}
