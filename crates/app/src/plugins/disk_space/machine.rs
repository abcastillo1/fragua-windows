//! The other tabs of "Espacio en disco": Memoria (RAM per program), Programas (installed, by
//! size and drive), Arranque (what starts with Windows, switched off like Task Manager does)
//! and Opinión de Claude (one plan from everything the page knows).
//!
//! Each tab reads its data the first time it is shown (and on "Actualizar"), on a plain thread
//! that reports through the view's channel. Nothing refreshes by itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use disk_space::advice::MachineReport;
use disk_space::human_size;
use disk_space::system::{self, Installed, ProgramMemory, StartupItem};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{ClickEvent, Context, FontWeight, Render, WeakEntity, Window, div, prelude::*, px};

use super::page::DiskSpacePage;
use crate::plugins::detail::{button, markdown, primary_button};
use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Disk,
    Memory,
    Programs,
    Startup,
    Opinion,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Disk, Tab::Memory, Tab::Programs, Tab::Startup, Tab::Opinion];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Disk => "Disco",
            Tab::Memory => "Memoria",
            Tab::Programs => "Programas",
            Tab::Startup => "Arranque",
            Tab::Opinion => "Opinión de Claude",
        }
    }
}

type Memory = (Option<(u64, u64)>, Vec<ProgramMemory>);

enum Msg {
    Memory(Memory),
    Programs(Vec<Installed>),
    Startup(Vec<StartupItem>),
    StartupSet(String, bool, Result<(), String>),
    Opinion(Result<String, String>),
}

pub struct MachineView {
    page: WeakEntity<DiskSpacePage>,
    tx: UnboundedSender<Msg>,
    cancel: Arc<AtomicBool>,
    pub tab: Tab,
    memory: Option<Memory>,
    programs: Option<Vec<Installed>>,
    startup: Option<Vec<StartupItem>>,
    opinion: Option<Result<String, String>>,
    loading: Vec<Tab>,
    /// Program whose "Desinstalar" was clicked once (the second click runs the uninstaller).
    armed: Option<String>,
    message: Option<String>,
}

impl Drop for MachineView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl MachineView {
    pub fn new(page: WeakEntity<DiskSpacePage>, cx: &mut Context<Self>) -> Self {
        let (tx, mut rx) = unbounded::<Msg>();
        cx.spawn(async move |this, cx| {
            while let Some(msg) = rx.next().await {
                if this.update(cx, |v, cx| v.handle(msg, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        MachineView { page, tx, cancel: Arc::new(AtomicBool::new(false)), tab: Tab::Memory, memory: None, programs: None, startup: None, opinion: None, loading: Vec::new(), armed: None, message: None }
    }

    /// Show `tab`, reading its data the first time.
    pub fn show(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        let missing = match tab {
            Tab::Memory => self.memory.is_none(),
            Tab::Programs => self.programs.is_none(),
            Tab::Startup => self.startup.is_none(),
            Tab::Disk | Tab::Opinion => false,
        };
        if missing {
            self.load(tab, cx);
        }
        cx.notify();
    }

    fn load(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.loading.contains(&tab) {
            return;
        }
        self.loading.push(tab);
        let (tx, cancel) = (self.tx.clone(), self.cancel.clone());
        std::thread::spawn(move || {
            let msg = match tab {
                Tab::Memory => Msg::Memory(system::memory()),
                Tab::Programs => Msg::Programs(system::installed_programs(&cancel)),
                Tab::Startup => Msg::Startup(system::startup_items()),
                Tab::Disk | Tab::Opinion => return,
            };
            let _ = tx.unbounded_send(msg);
        });
        cx.notify();
    }

    fn handle(&mut self, msg: Msg, cx: &mut Context<Self>) {
        match msg {
            Msg::Memory(m) => {
                self.loading.retain(|t| *t != Tab::Memory);
                self.memory = Some(m);
            }
            Msg::Programs(p) => {
                self.loading.retain(|t| *t != Tab::Programs);
                self.programs = Some(p);
            }
            Msg::Startup(s) => {
                self.loading.retain(|t| *t != Tab::Startup);
                self.startup = Some(s);
            }
            Msg::StartupSet(name, enabled, res) => match res {
                Ok(()) => {
                    if let Some(i) = self.startup.iter_mut().flatten().find(|i| i.name == name) {
                        i.enabled = enabled;
                    }
                    self.message = Some(format!("{name}: {}", if enabled { "se abrirá al iniciar" } else { "ya no se abrirá al iniciar" }));
                }
                Err(e) => self.message = Some(e),
            },
            Msg::Opinion(r) => {
                self.loading.retain(|t| *t != Tab::Opinion);
                self.opinion = Some(r);
            }
        }
        cx.notify();
    }

    fn set_startup(&mut self, item: StartupItem, cx: &mut Context<Self>) {
        let tx = self.tx.clone();
        let enabled = !item.enabled;
        std::thread::spawn(move || {
            let res = system::set_startup(&item, enabled);
            let _ = tx.unbounded_send(Msg::StartupSet(item.name, enabled, res));
        });
        cx.notify();
    }

    fn uninstall(&mut self, p: Installed, cx: &mut Context<Self>) {
        if self.armed.as_deref() != Some(p.name.as_str()) {
            self.armed = Some(p.name.clone());
        } else {
            self.armed = None;
            self.message = Some(match system::uninstall(&p) {
                Ok(()) => format!("Se abrió el desinstalador de {}. Al terminar, pulsa Actualizar.", p.name),
                Err(e) => e,
            });
        }
        cx.notify();
    }

    /// Gather everything (what isn't loaded yet is read now) and ask Claude for a plan.
    fn ask(&mut self, cx: &mut Context<Self>) {
        if self.loading.contains(&Tab::Opinion) {
            return;
        }
        self.loading.push(Tab::Opinion);
        self.opinion = None;
        let (drives, findings) = self.page.upgrade().map(|p| p.read(cx).report_inputs()).unwrap_or_default();
        let (memory, programs, startup) = (self.memory.clone(), self.programs.clone(), self.startup.clone());
        let (tx, cancel) = (self.tx.clone(), self.cancel.clone());
        std::thread::spawn(move || {
            let (memory, programs_memory) = memory.unwrap_or_else(system::memory);
            let report = MachineReport {
                drives,
                memory,
                programs_memory,
                findings,
                installed: programs.unwrap_or_else(|| system::installed_programs(&cancel)),
                startup: startup.unwrap_or_else(system::startup_items),
            };
            let _ = tx.unbounded_send(Msg::Opinion(super::ai::ask_machine(&report)));
        });
        cx.notify();
    }

    fn toolbar(&self, text: String, refresh: Option<Tab>, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(24.))
            .py(px(12.))
            .border_b_1()
            .border_color(theme::rgb(theme::BORDER))
            .child(div().flex_1().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(text))
            .when_some(refresh, |d, tab| {
                let busy = self.loading.contains(&tab);
                d.child(button("m-refresh", "icons/fetch.svg", if busy { "Leyendo…" } else { "Actualizar" }).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.load(tab, cx))))
            })
    }

    fn row(left: String, title: String, subtitle: String) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(8.))
            .hover(|s| s.bg(theme::rgb(theme::HOVER)))
            .child(div().w(px(76.)).flex_none().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(left))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).text_color(theme::rgb(theme::TEXT)).child(title))
                    .when(!subtitle.is_empty(), |d| d.child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(subtitle))),
            )
    }

    fn render_memory(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some((status, programs)) = &self.memory else { return vec![self.toolbar("Leyendo la memoria…".into(), None, cx).into_any_element()] };
        let total = status.map_or(1, |(t, _)| t.max(1));
        let text = match status {
            Some((t, a)) => format!("{} en uso de {} · {} libres", human_size(t - a), human_size(*t), human_size(*a)),
            None => "Memoria por programa".into(),
        };
        let mut out = vec![self.toolbar(text, Some(Tab::Memory), cx).into_any_element()];
        let mut list = div().flex().flex_col().px(px(14.)).py(px(8.));
        for p in programs.iter().take(40) {
            let share = p.bytes as f32 / total as f32;
            list = list.child(
                Self::row(human_size(p.bytes), p.name.clone(), if p.processes > 1 { format!("{} procesos", p.processes) } else { String::new() })
                    .child(div().w(px(160.)).h(px(6.)).flex_none().rounded(px(3.)).bg(theme::rgb(theme::HOVER)).child(div().h_full().w(gpui::relative(share.min(1.))).rounded(px(3.)).bg(theme::rgb(theme::INFO)))),
            );
        }
        out.push(list.into_any_element());
        out
    }

    fn render_programs(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(programs) = &self.programs else { return vec![self.toolbar("Leyendo los programas instalados…".into(), None, cx).into_any_element()] };
        // Total per drive, so the system drive's share is obvious.
        let mut drives: Vec<(String, u64, usize)> = Vec::new();
        for p in programs {
            let d = p.drive().unwrap_or_else(|| "?".into());
            match drives.iter_mut().find(|(x, _, _)| *x == d) {
                Some(e) => {
                    e.1 += p.bytes.unwrap_or(0);
                    e.2 += 1;
                }
                None => drives.push((d, p.bytes.unwrap_or(0), 1)),
            }
        }
        drives.sort_by_key(|d| std::cmp::Reverse(d.1));
        let text = drives.iter().map(|(d, b, n)| if d == "?" { format!("{n} sin carpeta conocida") } else { format!("{d} {} en {n}", human_size(*b)) }).collect::<Vec<_>>().join(" · ");
        let mut out = vec![self.toolbar(format!("{} programas · {text}", programs.len()), Some(Tab::Programs), cx).into_any_element()];
        let mut list = div().flex().flex_col().px(px(14.)).py(px(8.));
        for (ix, p) in programs.iter().enumerate() {
            let sub = [p.drive().unwrap_or_default(), p.publisher.clone(), p.version.clone()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            let armed = self.armed.as_deref() == Some(p.name.as_str());
            let (loc, prog) = (p.location.clone(), p.clone());
            list = list.child(
                Self::row(p.bytes.map(human_size).unwrap_or_else(|| "—".into()), p.name.clone(), sub)
                    .when_some(loc, |d, l| d.child(button(("prog-open", ix), "icons/finder.svg", "Carpeta").on_click(move |_, _, _| platform::reveal(&l))))
                    .when(p.uninstall.is_some(), |d| {
                        let b = if armed { primary_button(("prog-un", ix), "Confirmar desinstalar") } else { button(("prog-un", ix), "icons/trash.svg", "Desinstalar") };
                        d.child(b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.uninstall(prog.clone(), cx))))
                    }),
            );
        }
        out.push(list.into_any_element());
        out
    }

    fn render_startup(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        if !cfg!(windows) {
            return vec![self.toolbar("Ver y quitar programas del arranque solo funciona en Windows por ahora.".into(), None, cx).into_any_element()];
        }
        let Some(items) = &self.startup else { return vec![self.toolbar("Leyendo lo que se abre al iniciar…".into(), None, cx).into_any_element()] };
        let on = items.iter().filter(|i| i.enabled).count();
        let mut out = vec![self.toolbar(format!("{on} de {} se abren al iniciar sesión. Quitarlo del arranque no lo desinstala.", items.len()), Some(Tab::Startup), cx).into_any_element()];
        let mut list = div().flex().flex_col().px(px(14.)).py(px(8.));
        for (ix, item) in items.iter().enumerate() {
            let it = item.clone();
            let state = if item.enabled { "Activo" } else { "Desactivado" };
            let row = Self::row(state.into(), item.name.clone(), item.command.clone()).when(!item.enabled, |d| d.opacity(0.6));
            list = list.child(if item.place.needs_admin() {
                row.child(div().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child("De todo el equipo")).child(button(("st-tm", ix), "icons/external.svg", "Administrador de tareas").on_click(|_, _, _| {
                    let _ = platform::command("taskmgr").args(["/0", "/startup"]).spawn();
                }))
            } else if item.enabled {
                row.child(primary_button(("st-off", ix), "Quitar del arranque").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_startup(it.clone(), cx))))
            } else {
                row.child(button(("st-on", ix), "icons/check.svg", "Volver a activar").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_startup(it.clone(), cx))))
            });
        }
        out.push(list.into_any_element());
        out
    }

    fn render_opinion(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let thinking = self.loading.contains(&Tab::Opinion);
        let bar = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(24.))
            .py(px(12.))
            .border_b_1()
            .border_color(theme::rgb(theme::BORDER))
            .child(div().flex_1().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child("Claude mira tus unidades, la memoria, los programas, el arranque y lo que encontró la búsqueda del Disco, y te arma un plan. Recibe nombres y tamaños, nunca el contenido de tus archivos."))
            .child(primary_button("m-ask", if thinking { "Pensando…" } else if self.opinion.is_some() { "Analizar de nuevo" } else { "Analizar con Claude" }).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.ask(cx))));
        let mut out = vec![bar.into_any_element()];
        let body = div().flex().flex_col().gap(px(8.)).px(px(28.)).py(px(16.)).text_size(px(13.)).text_color(theme::rgb(theme::TEXT));
        out.push(
            match &self.opinion {
                Some(Ok(text)) => body.children(markdown(text)),
                Some(Err(e)) => body.text_color(theme::rgb(theme::DELETED)).child(e.clone()),
                None if thinking => body.text_color(theme::rgb(theme::TEXT_FAINT)).child("Juntando los datos y preguntando a Claude (unos segundos)…"),
                None => body.text_color(theme::rgb(theme::TEXT_FAINT)).child("Tip: corre primero «Buscar qué borrar» en la pestaña Disco para que la opinión incluya las carpetas."),
            }
            .into_any_element(),
        );
        out
    }
}

impl Render for MachineView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let parts = match self.tab {
            Tab::Memory => self.render_memory(cx),
            Tab::Programs => self.render_programs(cx),
            Tab::Startup => self.render_startup(cx),
            Tab::Opinion => self.render_opinion(cx),
            Tab::Disk => Vec::new(),
        };
        // The first part is the tab's toolbar (fixed); the rest scrolls.
        let mut parts = parts.into_iter();
        let head = parts.next();
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(head)
            .when_some(self.message.clone(), |d, m| d.child(div().px(px(24.)).pt(px(8.)).text_size(px(12.)).text_color(theme::rgb(theme::MODIFIED)).child(m)))
            .child(div().id("machine-body").flex_1().min_h_0().overflow_y_scroll().children(parts))
    }
}
