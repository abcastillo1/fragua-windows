//! The native security-findings page (D-sec): a Fragua tab that reads the audit's output in
//! `hallazgos-seguridad/` for the active project (local or over SSH) and shows it as live UI, not
//! chat — the phase progress, a map of attack types (families) with counts, and the findings
//! sorted by severity. It polls while open, so it fills in as the audit writes files. Clicking a
//! finding opens its file at the line. Buttons launch the audit (full / external / changes).

use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    Context, FocusHandle, Focusable, ScrollHandle, Task, WeakEntity, Window, div, prelude::*, px,
};

use crate::security_audit::{self, Finding, PhaseState, Scope};
use crate::theme;
use crate::workspace::Workspace;

/// Which project the page is reading from, resolved once from the active project.
#[derive(Clone)]
enum Source {
    Local { cwd: PathBuf },
    /// `server`/`dir` read the remote; opening a file uses `active_remote()` for the mirror root.
    Remote { server: workspace_state::SshServer, dir: String },
    None,
}

/// What a load produced.
#[derive(Default)]
struct Loaded {
    findings: Vec<Finding>,
    present: Vec<String>,
    error: Option<String>,
}

pub struct SecurityFindingsView {
    ws: WeakEntity<Workspace>,
    pub focus: FocusHandle,
    scroll: ScrollHandle,
    source: Source,
    findings: Vec<Finding>,
    present: Vec<String>,
    error: Option<String>,
    loaded_once: bool,
    /// Family selected in the attack-type map, or None for all.
    filter: Option<String>,
    vpn: Option<crate::vpn::Status>,
    vpn_checking: bool,
    arsenal: Vec<(&'static str, Vec<(&'static str, bool)>)>,
    show_arsenal: bool,
    _poll: Task<()>,
    _vpn_task: Option<Task<()>>,
}

impl SecurityFindingsView {
    pub fn new(ws: WeakEntity<Workspace>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = resolve_source(&ws, cx);
        // Poll the output folder while the tab is open so it fills in as the audit runs.
        let poll = cx.spawn(async move |this, cx| {
            let mut tick: u32 = 0;
            loop {
                let src = match this.update(cx, |this, _| this.source.clone()) {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let loaded = cx.background_executor().spawn(async move { load(&src) }).await;
                if this
                    .update(cx, |this, cx| {
                        this.apply(loaded);
                        // Re-check the VPN every ~12s (3 ticks) so the kill-switch warning stays live.
                        if tick % 3 == 0 {
                            this.check_vpn(cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                tick = tick.wrapping_add(1);
                gpui::Timer::after(Duration::from_secs(4)).await;
            }
        });
        let mut this = Self {
            ws,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            source,
            findings: Vec::new(),
            present: Vec::new(),
            error: None,
            loaded_once: false,
            filter: None,
            vpn: None,
            vpn_checking: false,
            arsenal: security_audit::arsenal_status(),
            show_arsenal: false,
            _poll: poll,
            _vpn_task: None,
        };
        this.check_vpn(cx);
        this
    }

    /// (installed, total) tools across the arsenal.
    fn arsenal_count(&self) -> (usize, usize) {
        let mut have = 0;
        let mut total = 0;
        for (_, tools) in &self.arsenal {
            for (_, ok) in tools {
                total += 1;
                if *ok {
                    have += 1;
                }
            }
        }
        (have, total)
    }

    /// Read the VPN status off the UI thread and show it.
    fn check_vpn(&mut self, cx: &mut Context<Self>) {
        if self.vpn_checking {
            return;
        }
        self.vpn_checking = true;
        self._vpn_task = Some(cx.spawn(async move |this, cx| {
            let status = cx.background_executor().spawn(async { crate::vpn::check() }).await;
            let _ = this.update(cx, |this, cx| {
                this.vpn = Some(status);
                this.vpn_checking = false;
                cx.notify();
            });
        }));
    }

    /// Record the current public IP as the real (no-VPN) baseline.
    fn mark_real_ip(&mut self, cx: &mut Context<Self>) {
        self.vpn_checking = true;
        cx.notify();
        self._vpn_task = Some(cx.spawn(async move |this, cx| {
            let ip = cx.background_executor().spawn(async { crate::vpn::public_ip() }).await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(ip) = ip {
                    crate::vpn::set_real_ip(Some(&ip));
                }
                this.vpn_checking = false;
                this.check_vpn(cx);
            });
        }));
    }

    fn apply(&mut self, loaded: Loaded) {
        self.findings = loaded.findings;
        self.present = loaded.present;
        self.error = loaded.error;
        self.loaded_once = true;
        if let Some(f) = &self.filter {
            if !self.findings.iter().any(|x| &x.familia == f) {
                self.filter = None;
            }
        }
    }

    fn run(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ws) = self.ws.upgrade() {
            ws.update(cx, |ws, cx| ws.security_audit(scope, window, cx));
        }
    }

    /// Open the finding's own report (`hallazgos-seguridad/<ID>.md`): the explanation, PoC and fix.
    fn open_report(&mut self, f: &Finding, window: &mut Window, cx: &mut Context<Self>) {
        let id = f.id.trim();
        if id.is_empty() {
            self.open_code(f, window, cx);
            return;
        }
        let rel = format!("{}/{}.md", crate::security_audit::OUT_DIR, id);
        if let Some(ws) = self.ws.upgrade() {
            ws.update(cx, |ws, cx| ws.open_project_file(&rel, None, window, cx));
        }
    }

    /// Jump to the finding's location in the source.
    fn open_code(&mut self, f: &Finding, window: &mut Window, cx: &mut Context<Self>) {
        let (archivo, linea) = (f.archivo.trim().to_string(), f.linea);
        if archivo.is_empty() {
            return;
        }
        if let Some(ws) = self.ws.upgrade() {
            ws.update(cx, |ws, cx| ws.open_project_file(&archivo, linea, window, cx));
        }
    }

    /// (family, count) pairs for the attack-type map, most findings first.
    fn families(&self) -> Vec<(String, usize)> {
        let mut map: Vec<(String, usize)> = Vec::new();
        for f in &self.findings {
            let fam = if f.familia.trim().is_empty() { "Sin clasificar" } else { f.familia.trim() };
            match map.iter_mut().find(|(n, _)| n == fam) {
                Some((_, c)) => *c += 1,
                None => map.push((fam.to_string(), 1)),
            }
        }
        map.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        map
    }

    /// The VPN status strip: protection, IP, and the controls that work with the hide.me app.
    fn vpn_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        use crate::vpn::Protection;
        let (label, color, detail) = match &self.vpn {
            _ if self.vpn_checking => ("Comprobando VPN…", theme::TEXT_MUTED, String::new()),
            None => ("VPN: sin comprobar", theme::TEXT_MUTED, String::new()),
            Some(s) => {
                let ip = s.ip.clone().unwrap_or_else(|| "IP desconocida".into());
                match s.protection {
                    Protection::Protected => ("Protegido por VPN", theme::ADDED, format!("IP {ip}")),
                    Protection::Exposed => ("DESPROTEGIDO · tu IP real", 0xff3b30, format!("IP {ip} — conéctate a hide.me")),
                    Protection::Unknown => (
                        "VPN sin confirmar",
                        0xe0a33b,
                        match (&s.error, &s.real_ip) {
                            (Some(e), _) => format!("No pude leer la IP: {e}"),
                            (None, None) => "Marca tu IP real (una vez, sin VPN) para poder comparar".into(),
                            (None, Some(_)) => format!("IP {ip}"),
                        },
                    ),
                }
            }
        };
        let app = self.vpn.as_ref().map(|s| s.app_running).unwrap_or(false);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .mt(px(4.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(tint(color, 0.12))
            .child(gpui::svg().path("icons/shield.svg").size(px(13.)).flex_none().text_color(theme::rgb(color)))
            .child(div().text_size(px(12.)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme::rgb(color)).child(label))
            .when(!detail.is_empty(), |d| d.child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(detail)))
            .when(app, |d| d.child(badge("app activa", theme::ADDED)))
            .child(div().flex_1())
            .child(tool_button("vpn-check", "Comprobar", false).on_click(cx.listener(|this, _, _, cx| this.check_vpn(cx))))
            .child(tool_button("vpn-mark", "Marcar IP real", false).on_click(cx.listener(|this, _, _, cx| this.mark_real_ip(cx))))
            .child(tool_button("vpn-open", "Abrir hide.me", false).on_click(cx.listener(|_this, _, _, _cx| crate::vpn::open_app())))
    }
}

impl Focusable for SecurityFindingsView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Resolve the active project into a source to read from.
fn resolve_source(ws: &WeakEntity<Workspace>, cx: &mut Context<SecurityFindingsView>) -> Source {
    let Some(ws) = ws.upgrade() else { return Source::None };
    ws.update(cx, |ws, _| {
        if let Some((_, root)) = ws.active_remote() {
            Source::Remote { server: root.server, dir: root.path }
        } else if let Some(cwd) = ws.active_project().and_then(|p| p.default_cwd()) {
            Source::Local { cwd }
        } else {
            Source::None
        }
    })
}

/// Blocking read of the findings JSON and the list of files present in the output folder.
fn load(source: &Source) -> Loaded {
    match source {
        Source::None => Loaded { error: Some("No hay proyecto activo.".into()), ..Default::default() },
        Source::Local { cwd } => {
            let dir = cwd.join(security_audit::OUT_DIR);
            let present = std::fs::read_dir(&dir)
                .map(|rd| rd.filter_map(|e| e.ok()).filter_map(|e| e.file_name().into_string().ok()).collect::<Vec<_>>())
                .unwrap_or_default();
            let json = std::fs::read_to_string(dir.join("hallazgos.json")).unwrap_or_default();
            Loaded { findings: security_audit::parse_findings(&json), present, error: None }
        }
        Source::Remote { server, dir } => {
            let base = format!("{}/{}", dir.trim_end_matches('/'), security_audit::OUT_DIR);
            let conn = match crate::remote_project::conn(server) {
                Ok(c) => c,
                Err(e) => return Loaded { error: Some(e), ..Default::default() },
            };
            // One round trip: list the folder, then the JSON (empty if missing).
            let present = conn
                .run(&format!("ls -1 '{base}' 2>/dev/null"))
                .ok()
                .filter(|r| r.code == 0)
                .map(|r| r.stdout.lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
                .unwrap_or_default();
            let json = conn
                .run(&format!("cat '{base}/hallazgos.json' 2>/dev/null"))
                .ok()
                .filter(|r| r.code == 0)
                .map(|r| r.stdout)
                .unwrap_or_default();
            Loaded { findings: security_audit::parse_findings(&json), present, error: None }
        }
    }
}

/// A theme color at reduced opacity (there is no `theme::rgba`).
fn tint(hex: u32, a: f32) -> gpui::Hsla {
    let mut c = theme::rgb(hex);
    c.a = a;
    c
}

/// Color for a severity badge.
fn severity_color(f: &Finding) -> u32 {
    match f.severity_rank() {
        0 => 0xff3b30, // Crítica
        1 => theme::ACCENT,
        2 => 0xe0a33b, // Media
        3 => theme::INFO,
        _ => theme::TEXT_MUTED,
    }
}

fn severity_label(f: &Finding) -> &str {
    if f.severidad.trim().is_empty() { "—" } else { f.severidad.trim() }
}

fn badge(text: impl Into<gpui::SharedString>, color: u32) -> gpui::Div {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(4.))
        .text_size(px(10.))
        .bg(tint(color, 0.16))
        .text_color(theme::rgb(color))
        .child(text.into())
}

fn tool_button(id: &'static str, label: &str, strong: bool) -> gpui::Stateful<gpui::Div> {
    let (bg, fg) = if strong { (theme::BRAND_DEEP, theme::TEXT) } else { (theme::SELECTED, theme::TEXT_MUTED) };
    div()
        .id(id)
        .px(px(10.))
        .py(px(4.))
        .rounded(px(5.))
        .text_size(px(12.))
        .bg(theme::rgb(bg))
        .text_color(theme::rgb(fg))
        .cursor_pointer()
        .hover(|s| s.bg(theme::rgb(if strong { theme::BRAND_DEEP_HOVER } else { theme::HOVER })))
        .child(label.to_string())
}

impl Render for SecurityFindingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let phases = security_audit::phase_states(&self.present);
        let families = self.families();
        let total = self.findings.len();
        let filter = self.filter.clone();
        let shown: Vec<Finding> = match &filter {
            Some(fam) => self.findings.iter().filter(|f| &f.familia == fam).cloned().collect(),
            None => self.findings.clone(),
        };

        let header = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(14.))
            .border_b_1()
            .border_color(theme::rgb(theme::BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(gpui::svg().path("icons/shield.svg").size(px(16.)).text_color(theme::rgb(theme::ACCENT)))
                    .child(div().text_size(px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child("Auditoría de seguridad"))
                    .child(div().flex_1())
                    .child(tool_button("sec-run", "Auditar todo", true).on_click(cx.listener(|this, _, w, cx| this.run(Scope::Full, w, cx))))
                    .child(tool_button("sec-run-changes", "Cambios", false).on_click(cx.listener(|this, _, w, cx| this.run(Scope::Changes, w, cx))))
                    .child(tool_button("sec-run-ext", "Externo", false).on_click(cx.listener(|this, _, w, cx| this.run(Scope::External, w, cx)))),
            )
            // Phase progress.
            .child(
                div().flex().flex_wrap().gap(px(6.)).children(phases.into_iter().map(|(name, state)| {
                    let done = state == PhaseState::Done;
                    let color = if done { theme::ADDED } else { theme::TEXT_FAINT };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(10.))
                        .bg(tint(color, 0.12))
                        .text_size(px(11.))
                        .text_color(theme::rgb(color))
                        .child(if done { "✓" } else { "○" })
                        .child(name)
                })),
            )
            .child(self.vpn_row(cx));

        // Attack-type map: families with counts, clickable to filter.
        let map = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .p(px(14.))
            .border_b_1()
            .border_color(theme::rgb(theme::BORDER))
            .child(
                div()
                    .id("fam-all")
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .bg(theme::rgb(if filter.is_none() { theme::BRAND_DEEP } else { theme::SELECTED }))
                    .text_color(theme::rgb(theme::TEXT))
                    .child(format!("Todos · {total}"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filter = None;
                        cx.notify();
                    })),
            )
            .children(families.into_iter().map(|(fam, count)| {
                let selected = filter.as_deref() == Some(fam.as_str());
                let f2 = fam.clone();
                div()
                    .id(gpui::SharedString::from(format!("fam-{fam}")))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .bg(theme::rgb(if selected { theme::BRAND_DEEP } else { theme::SELECTED }))
                    .text_color(theme::rgb(if selected { theme::TEXT } else { theme::TEXT_MUTED }))
                    .hover(|s| s.bg(theme::rgb(theme::HOVER)))
                    .child(format!("{fam} · {count}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = Some(f2.clone());
                        cx.notify();
                    }))
            }));

        let list = if shown.is_empty() {
            div().flex_1().p(px(24.)).text_color(theme::rgb(theme::TEXT_MUTED)).text_size(px(13.)).child(
                if !self.loaded_once {
                    "Leyendo hallazgos…".to_string()
                } else if let Some(e) = &self.error {
                    format!("No se pudieron leer los hallazgos: {e}")
                } else if total == 0 {
                    "Aún no hay hallazgos. Pulsa «Auditar todo» para iniciar la auditoría; esta página se irá llenando mientras corre.".to_string()
                } else {
                    "Ningún hallazgo en esta familia.".to_string()
                },
            )
            .into_any_element()
        } else {
            div()
                .id("sec-list")
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(shown.into_iter().enumerate().map(|(i, f)| self.row(i, f, cx)))
                .into_any_element()
        };

        div()
            .key_context("SecurityFindings")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::rgb(theme::APP_BG))
            .text_color(theme::rgb(theme::TEXT))
            .child(header)
            .child(map)
            .child(self.arsenal_section(cx))
            .child(list)
    }
}

impl SecurityFindingsView {
    /// The arsenal: pentest tools detected on this machine (green = installed), collapsible.
    fn arsenal_section(&self, cx: &mut Context<Self>) -> gpui::Div {
        let (have, total) = self.arsenal_count();
        let header = div()
            .id("arsenal-toggle")
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(14.))
            .py(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(theme::rgb(theme::HOVER)))
            .child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(if self.show_arsenal { "▾" } else { "▸" }))
            .child(div().text_size(px(12.)).font_weight(gpui::FontWeight::MEDIUM).text_color(theme::rgb(theme::TEXT_MUTED)).child("Arsenal (en esta máquina)"))
            .child(badge(format!("{have}/{total}"), if have > 0 { theme::ADDED } else { theme::TEXT_FAINT }))
            .child(div().flex_1())
            .on_click(cx.listener(|this, _, _, cx| {
                this.show_arsenal = !this.show_arsenal;
                cx.notify();
            }));
        let mut section = div().flex().flex_col().border_b_1().border_color(theme::rgb(theme::BORDER)).child(header);
        if self.show_arsenal {
            let body = div().flex().flex_col().gap(px(8.)).px(px(14.)).pb(px(12.)).children(self.arsenal.iter().map(|(cat, tools)| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(*cat))
                    .child(div().flex().flex_wrap().gap(px(5.)).children(tools.iter().map(|(name, ok)| {
                        let color = if *ok { theme::ADDED } else { theme::TEXT_FAINT };
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .bg(tint(color, 0.12))
                            .text_size(px(11.))
                            .text_color(theme::rgb(color))
                            .child(if *ok { "●" } else { "○" })
                            .child(*name)
                    })))
            }));
            section = section.child(body);
        }
        section
    }
}

impl SecurityFindingsView {
    fn row(&self, i: usize, f: Finding, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let loc = f.location();
        let status = f.estado.trim().to_string();
        let status_color = {
            let r = f.status_rank();
            if r == 0 { theme::ADDED } else if r == 1 { theme::INFO } else if r == 4 { theme::TEXT_FAINT } else { 0xe0a33b }
        };
        let f_report = f.clone();
        let f_code = f.clone();
        let has_loc = !loc.is_empty();
        div()
            .id(gpui::SharedString::from(format!("sec-row-{i}")))
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(14.))
            .py(px(10.))
            .border_b_1()
            .border_color(theme::rgb(theme::BORDER))
            .hover(|s| s.bg(theme::rgb(theme::HOVER)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, w, cx| this.open_report(&f_report, w, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(badge(severity_label(&f).to_string(), severity_color(&f)))
                    .when(!status.is_empty(), |d| d.child(badge(status.clone(), status_color)))
                    .when(!f.demostracion.trim().is_empty(), |d| d.child(badge("PoC", theme::ADDED)))
                    .when(!f.id.trim().is_empty(), |d| d.child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(f.id.trim().to_string())))
                    .child(div().flex_1().text_size(px(13.)).font_weight(gpui::FontWeight::MEDIUM).child(if f.titulo.trim().is_empty() { "(sin título)".to_string() } else { f.titulo.trim().to_string() })),
            )
            .when(!f.resumen.trim().is_empty(), |d| d.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(f.resumen.trim().to_string())))
            .when(has_loc || !f.proyecto.trim().is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(11.))
                        .when(!f.proyecto.trim().is_empty(), |d| d.child(div().text_color(theme::rgb(theme::TEXT_FAINT)).child(f.proyecto.trim().to_string())))
                        .when(has_loc, |d| {
                            d.child(
                                div()
                                    .id(gpui::SharedString::from(format!("sec-loc-{i}")))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_color(theme::rgb(theme::INFO))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(theme::rgb(theme::TEXT)))
                                    .child(gpui::svg().path("icons/file.svg").size(px(11.)).flex_none().text_color(theme::rgb(theme::INFO)))
                                    .child(loc.clone())
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        this.open_code(&f_code, w, cx);
                                    })),
                            )
                        }),
                )
            })
    }
}
