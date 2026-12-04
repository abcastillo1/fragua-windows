//! MCP servers under the Claude sessions board: what Claude Code loads here, a switch per
//! server (off = denied in sessions started in Fragua), delete (`claude mcp remove`) and
//! install (`claude mcp add`, from a URL, a command or a pasted `claude mcp add …`).

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui::{ClickEvent, Context, Entity, Focusable, FontWeight, PromptLevel, Render, SharedString, Window, div, prelude::*, px};

use crate::claude_tools::{self, McpScope, McpServer};
use crate::git_panel::icon_action;
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;

struct AddForm {
    name: Entity<TextInput>,
    target: Entity<TextInput>,
    /// Global (user) or only this project (local: project root, else first repo).
    global: bool,
}

pub struct McpPanel {
    /// Project root (if any) then its repositories: where local / `.mcp.json` servers live.
    repos: Vec<PathBuf>,
    loaded: bool,
    servers: Vec<McpServer>,
    /// Last `claude mcp list` (claude.ai connectors, plugins, health).
    cli: Vec<McpServer>,
    checking: bool,
    off: BTreeSet<String>,
    open: Option<usize>,
    form: Option<AddForm>,
    busy: Option<String>,
    message: Option<(String, bool)>,
}

impl McpPanel {
    pub fn new() -> Self {
        Self { repos: Vec::new(), loaded: false, servers: Vec::new(), cli: Vec::new(), checking: false, off: BTreeSet::new(), open: None, form: None, busy: None, message: None }
    }

    /// Cheap when the repos didn't change (the board repaints every second).
    pub fn set_repos(&mut self, repos: Vec<PathBuf>, cx: &mut Context<Self>) {
        if repos != self.repos || !self.loaded {
            self.repos = repos;
            self.loaded = true;
            self.refresh();
            self.check(cx);
        }
    }

    /// Re-run `claude mcp list` in the background.
    fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        self.checking = true;
        let cwd = self.repos.first().cloned();
        cx.spawn(async move |this, cx| {
            let cli = cx.background_executor().spawn(async move { claude_tools::cli_servers(cwd.as_deref()) }).await;
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                this.cli = cli;
                this.refresh();
                cx.notify();
            });
        })
        .detach();
    }

    /// Config files (instant) plus what the last `claude mcp list` added.
    fn refresh(&mut self) {
        let mut servers = claude_tools::mcp_servers(&self.repos);
        for s in &mut servers {
            s.status = self.cli.iter().find(|c| c.name == s.name).and_then(|c| c.status.clone());
        }
        let extra: Vec<McpServer> = self.cli.iter().filter(|c| !servers.iter().any(|s| s.name == c.name)).cloned().collect();
        servers.extend(extra);
        self.servers = servers;
        self.off = claude_tools::disabled();
        if self.open.is_some_and(|i| i >= self.servers.len()) {
            self.open = None;
        }
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(s) = self.servers.get(ix).cloned() else { return };
        let on = !self.off.contains(&s.id());
        self.message = Some(match claude_tools::set_mcp_enabled(&s.name, !on) {
            Ok(()) => (format!("{} {}. Aplica a las sesiones de Claude que abras desde ahora.", s.name, if on { "apagado" } else { "encendido" }), false),
            Err(e) => (format!("{}: {e}", s.name), true),
        });
        self.refresh();
        cx.notify();
    }

    fn confirm_remove(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.servers.get(ix).cloned() else { return };
        let detail = format!(
            "Ejecuta: claude mcp remove -s {} {}{}",
            s.scope.flag(),
            s.name,
            match (&s.scope, &s.repo) {
                (McpScope::Project, Some(r)) => format!("\n\nLo borra de {}", r.join(".mcp.json").display()),
                _ => String::new(),
            }
        );
        let answer = window.prompt(PromptLevel::Warning, &format!("¿Eliminar el MCP «{}»?", s.name), Some(&detail), &["Eliminar", "Cancelar"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let name = s.name.clone();
                this.run(format!("Eliminando {name}…"), cx, move || claude_tools::remove_mcp(&s).map(|()| format!("{name} eliminado.")));
            });
        })
        .detach();
    }

    /// Run a `claude mcp …` job off the UI thread, then re-read the config.
    fn run(&mut self, label: String, cx: &mut Context<Self>, job: impl FnOnce() -> anyhow::Result<String> + Send + 'static) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label);
        self.message = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { job() }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                let ok = result.is_ok();
                this.message = Some(match result {
                    Ok(m) => (m, false),
                    Err(e) => (e.to_string(), true),
                });
                if ok {
                    this.form = None;
                }
                this.refresh();
                this.check(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() {
            self.form = None;
            cx.notify();
            return;
        }
        let name = cx.new(|cx| TextInput::new("nombre (ej. context7)", cx));
        let target = cx.new(|cx| TextInput::new("URL, comando o «claude mcp add …»", cx));
        for input in [&name, &target] {
            cx.subscribe(input, |this, _, e: &TextInputEvent, cx| match e {
                TextInputEvent::Submit { .. } => this.install(cx),
                TextInputEvent::Cancel => {
                    this.form = None;
                    cx.notify();
                }
                TextInputEvent::Changed => {}
            })
            .detach();
        }
        window.focus(&name.focus_handle(cx));
        self.form = Some(AddForm { name, target, global: true });
        self.message = None;
        cx.notify();
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let (name, target) = (f.name.read(cx).content.clone(), f.target.read(cx).content.clone());
        let repo = (!f.global).then(|| self.repos.first().cloned()).flatten();
        if !f.global && repo.is_none() {
            self.message = Some(("Este proyecto no tiene repositorio: instálalo global.".into(), true));
            cx.notify();
            return;
        }
        let scope = if f.global { McpScope::User } else { McpScope::Local };
        let args = match claude_tools::add_args(&name, &target, scope) {
            Ok(a) => a,
            Err(e) => {
                self.message = Some((e, true));
                cx.notify();
                return;
            }
        };
        let shown = if name.trim().is_empty() { "MCP".to_string() } else { name.trim().to_string() };
        self.run(format!("Instalando {shown}…"), cx, move || {
            claude_tools::add_mcp(&args, repo.as_deref()).map(|_| format!("{shown} instalado. Aplica a las sesiones de Claude que abras desde ahora."))
        });
    }

    fn render_form(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let f = self.form.as_ref()?;
        let field = |input: Entity<TextInput>| {
            div().px(px(8.)).py(px(4.)).rounded(px(5.)).border_1().border_color(theme::rgb(theme::BORDER)).bg(theme::rgb(theme::EDITOR_BG)).text_size(px(12.)).child(input)
        };
        let scope_btn = |id: &'static str, label: &'static str, active: bool, global: bool| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(2.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(11.))
                .when(active, |d| d.bg(theme::rgb(theme::SELECTED)).text_color(theme::rgb(theme::TEXT)))
                .when(!active, |d| d.text_color(theme::rgb(theme::TEXT_FAINT)).hover(|s| s.text_color(theme::rgb(theme::TEXT))))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(f) = &mut this.form {
                        f.global = global;
                    }
                    cx.notify();
                }))
                .child(label)
        };
        let busy = self.busy.is_some();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .mx(px(10.))
                .mb(px(6.))
                .p(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::rgb(theme::BORDER))
                .child(field(f.name.clone()))
                .child(field(f.target.clone()))
                .child(div().text_size(px(10.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child("https://… (HTTP), npx -y paquete (stdio), o pega un «claude mcp add …» completo."))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(scope_btn("mcp-scope-global", "Global", f.global, true))
                        .child(scope_btn("mcp-scope-local", "Este proyecto", !f.global, false))
                        .child(div().flex_1())
                        .child(
                            div()
                                .id("mcp-install")
                                .px(px(10.))
                                .py(px(3.))
                                .rounded(px(5.))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .bg(theme::rgb(if busy { 0x3a3d44 } else { 0x2f7d4f }))
                                .text_color(theme::rgb(0xffffff))
                                .when(!busy, |d| d.cursor_pointer())
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.install(cx)))
                                .child("Instalar"),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Default for McpPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for McpPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_count = self.servers.iter().filter(|s| !self.off.contains(&s.id())).count();
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(14.))
            .pt(px(10.))
            .pb(px(6.))
            .border_t_1()
            .border_color(theme::rgb(theme::BORDER))
            .child(div().flex_1().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT_FAINT)).child("MCP SERVERS"))
            .child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(format!("{on_count}/{}", self.servers.len())))
            .when(self.checking, |d| d.child(div().text_size(px(10.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child("revisando…")))
            .child(icon_action("mcp-refresh", "icons/fetch.svg", "Volver a leer").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.refresh();
                this.check(cx);
                cx.notify();
            })))
            .child(icon_action("mcp-add", "icons/plus.svg", "Instalar un MCP").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.open_form(window, cx))));

        let mut list = div().flex().flex_col().pb(px(10.));
        if let Some(form) = self.render_form(cx) {
            list = list.child(form);
        }
        if self.servers.is_empty() {
            list = list.child(div().px(px(16.)).py(px(4.)).text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child("No hay MCPs instalados. Usa + para agregar uno."));
        }
        for (ix, s) in self.servers.iter().enumerate() {
            let on = !self.off.contains(&s.id());
            let open = self.open == Some(ix);
            let needs_auth = s.status.as_deref().is_some_and(|st| st.contains("auth"));
            let failed = s.status.as_deref().is_some_and(|st| st.contains("Failed") || st.starts_with('✗'));
            let dot = if !on { 0x5c6370 } else if failed { 0xe06c75 } else if needs_auth { 0xe5c07b } else { 0x98c379 };
            let removable = s.scope.removable();
            let shown = s.name.strip_prefix("claude.ai ").unwrap_or(&s.name).to_string();
            list = list.child(
                div()
                    .id(("mcp-row", ix))
                    .group("mcp-row")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(14.))
                    .pr(px(12.))
                    .h(px(28.))
                    .cursor_pointer()
                    .hover(|st| st.bg(theme::rgb(theme::HOVER)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open = if this.open == Some(ix) { None } else { Some(ix) };
                        cx.notify();
                    }))
                    .child(div().size(px(7.)).flex_none().rounded_full().bg(theme::rgb(dot)))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.5)).text_color(theme::rgb(if on { theme::TEXT } else { theme::TEXT_FAINT })).child(shown))
                    .child(div().flex_none().text_size(px(10.5)).text_color(theme::rgb(if needs_auth && on { 0xe5c07b } else { theme::TEXT_FAINT })).child(if needs_auth { "requiere login" } else { s.scope.label() }))
                    .when(removable, |d| d.child(
                        div()
                            .id(("mcp-del", ix))
                            .flex_none()
                            .invisible()
                            .group_hover("mcp-row", |st| st.visible())
                            .p(px(2.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|st| st.bg(theme::rgb(theme::SELECTED)))
                            .tooltip(|_, cx| cx.new(|_| crate::git_panel::Tooltip("Eliminar")).into())
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.confirm_remove(ix, window, cx);
                            }))
                            .child(gpui::svg().path("icons/trash.svg").size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED))),
                    ))
                    .child(
                        div()
                            .id(("mcp-sw", ix))
                            .cursor_pointer()
                            .child(crate::tools_panel::switch(on))
                            .tooltip(move |_, cx| cx.new(|_| crate::git_panel::Tooltip(if on { "Apagar para nuevas sesiones" } else { "Encender" })).into())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.toggle(ix, cx);
                            })),
                    ),
            );
            if open {
                let mut body = div().flex().flex_col().gap(px(2.)).pl(px(29.)).pr(px(12.)).pb(px(6.));
                body = body.child(div().text_size(px(11.)).font_family(theme::MONO_FONT).text_color(theme::rgb(theme::TEXT_MUTED)).child(s.target.clone()));
                if let Some(st) = &s.status {
                    body = body.child(div().text_size(px(10.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(st.clone()));
                }
                if s.scope == McpScope::Account {
                    body = body.child(div().text_size(px(10.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child("Conector de claude.ai: se conecta o quita en claude.ai → Settings → Connectors."));
                }
                if let Some(r) = &s.repo {
                    body = body.child(div().text_size(px(10.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(r.display().to_string()));
                }
                body = body.child(div().text_size(px(10.5)).font_family(theme::MONO_FONT).text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("{}__*", claude_tools::mcp_prefix(&s.name))));
                list = list.child(body);
            }
        }
        if let Some(b) = &self.busy {
            list = list.child(div().px(px(16.)).py(px(4.)).text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(SharedString::from(b.clone())));
        }
        if let Some((m, err)) = &self.message {
            list = list.child(
                div()
                    .mx(px(12.))
                    .my(px(3.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .bg(theme::rgb(if *err { 0x3a1f22 } else { 0x1d2b22 }))
                    .text_size(px(11.5))
                    .text_color(theme::rgb(if *err { 0xf0b3b8 } else { 0xa8d8a0 }))
                    .child(m.clone()),
            );
        }
        div().flex().flex_col().child(header).child(list)
    }
}
