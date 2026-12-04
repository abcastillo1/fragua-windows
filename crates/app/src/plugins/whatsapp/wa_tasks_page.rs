//! "Tareas de clientes": the automatic WhatsApp tasks (`wa_auto`, D24) with their state,
//! Claude's report and what to do next: continue the same Claude session in a terminal, look
//! at the changes, open the chat, work it again or discard it.

use std::collections::HashSet;

use gpui::{ClickEvent, Context, FocusHandle, Focusable, FontWeight, Render, WeakEntity, Window, div, prelude::*, px};

use crate::plugins::detail::{button, markdown, primary_button};
use crate::theme;
use crate::wa_auto::{self, AutoTask, Status};
use crate::workspace::Workspace;

pub struct WaTasksPage {
    pub focus: FocusHandle,
    ws: WeakEntity<Workspace>,
    version: u64,
    tasks: Vec<AutoTask>,
    /// Tasks whose report is unfolded.
    open: HashSet<String>,
    /// "Descartar" clicked once on this task: the next click does it.
    confirm: Option<String>,
    error: Option<String>,
}

impl WaTasksPage {
    pub fn new(ws: WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        Self { focus: cx.focus_handle(), ws, version: 0, tasks: Vec::new(), open: HashSet::new(), confirm: None, error: None }
    }

    fn sync(&mut self) {
        let v = wa_auto::version();
        if v != self.version {
            self.version = v;
            self.tasks = wa_auto::tasks();
        }
    }

    fn terminal(&self, t: &AutoTask, line: String, label: &str, cx: &mut Context<Self>) {
        let (Some(dir), project) = (t.cwd.clone(), t.project.clone()) else { return };
        let label = format!("{label} · {}", t.title.chars().take(30).collect::<String>());
        let _ = self.ws.update(cx, |w, cx| w.open_in_task_dir(project, dir, line, label, cx));
    }

    fn discard(&mut self, id: String, cx: &mut Context<Self>) {
        if self.confirm.as_deref() != Some(id.as_str()) {
            self.confirm = Some(id);
            cx.notify();
            return;
        }
        self.confirm = None;
        let task = cx.background_executor().spawn(async move { wa_auto::discard(&id) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.error = r.err();
                cx.notify();
            });
        })
        .detach();
    }

    fn card(&self, ix: usize, t: &AutoTask, cx: &mut Context<Self>) -> impl IntoElement {
        let (chip, color) = match &t.status {
            Status::Detected => ("En cola", theme::INFO),
            Status::Working => ("Claude trabajando…", theme::MODIFIED),
            Status::Ready => ("Lista para revisar", theme::ADDED),
            Status::Failed(_) => ("Falló", theme::DELETED),
        };
        let when = chrono::TimeZone::timestamp_opt(&chrono::Local, t.created, 0).single().map(|d| d.format("%d/%m %H:%M").to_string()).unwrap_or_default();
        let mut meta = format!("{} · {}{} · {when}", t.chat_name, t.project_name, wa_auto::account_suffix(&t.account));
        if let Some(b) = &t.branch {
            meta.push_str(&format!(" · {b}"));
        }
        if t.remote {
            meta.push_str(" · en el servidor");
        }
        let open = self.open.contains(&t.id);
        let confirming = self.confirm.as_deref() == Some(t.id.as_str());
        let mut actions = div().flex().flex_wrap().gap(px(8.));
        if t.status == Status::Ready || (matches!(t.status, Status::Failed(_)) && t.cwd.is_some()) {
            let (t1, t2) = (t.clone(), t.clone());
            let line = match &t.session {
                Some(s) => format!("claude --resume {s}"),
                None => "claude".into(),
            };
            actions = actions
                .child(primary_button(("wa-t-resume", ix), "Continuar con Claude").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.terminal(&t1, line.clone(), "Claude · Tarea", cx))))
                .child(button(("wa-t-diff", ix), "icons/git.svg", "Ver cambios").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.terminal(&t2, "git status --short; git --no-pager diff".into(), "Cambios", cx)
                })));
        }
        if matches!(t.status, Status::Detected | Status::Failed(_)) {
            let id = t.id.clone();
            actions = actions.child(button(("wa-t-retry", ix), "icons/play.svg", "Trabajar de nuevo").on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                wa_auto::retry(&id);
                cx.notify();
            })));
        }
        let (account, jid, name) = (t.account.clone(), t.chat.clone(), t.chat_name.clone());
        actions = actions.child(button(("wa-t-chat", ix), "icons/whatsapp.svg", "Abrir chat").on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            let (account, jid, name) = (account.clone(), jid.clone(), name.clone());
            let _ = this.ws.update(cx, |w, cx| w.open_chat_later(account, jid, name, cx));
            let _ = window;
        })));
        if t.status != Status::Working {
            let id = t.id.clone();
            actions = actions.child(
                button(("wa-t-discard", ix), "icons/trash.svg", if confirming { "¿Seguro? Borra la rama y sus cambios" } else { "Descartar" })
                    .when(confirming, |d| d.text_color(theme::rgb(theme::DELETED)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.discard(id.clone(), cx))),
            );
        }
        let id = t.id.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(14.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme::rgb(theme::BORDER))
            .bg(theme::rgb(theme::SIDEBAR_BG))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().px(px(8.)).py(px(2.)).rounded(px(6.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(color)).border_1().border_color(theme::rgb(color)).child(chip))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(t.title.clone())),
            )
            .child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(meta))
            .when(!t.summary.is_empty(), |d| d.child(div().text_size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(t.summary.clone())))
            .when_some(match &t.status {
                Status::Failed(e) => Some(e.clone()),
                _ => None,
            }, |d, e| d.child(div().text_size(px(12.5)).text_color(theme::rgb(theme::DELETED)).child(e)))
            .when(!t.changed.is_empty(), |d| {
                d.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(format!("{} archivo(s): {}", t.changed.len(), t.changed.iter().take(6).cloned().collect::<Vec<_>>().join(", "))))
            })
            .when_some(Some(wa_auto::sensitive(&t.changed)).filter(|v| !v.is_empty()), |d, risky| {
                d.child(div().text_size(px(12.5)).text_color(theme::rgb(theme::DELETED)).child(format!("⚠ Tocó archivos que ejecutan código ({}): revisa el diff antes de compilar o correr nada.", risky.join(", "))))
            })
            .when_some(t.result.clone(), |d, result| {
                d.child(
                    div()
                        .id(("wa-t-report", ix))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .text_color(theme::rgb(theme::INFO))
                        .child(if open { "Ocultar informe de Claude" } else { "Ver informe de Claude" })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if !this.open.remove(&id) {
                                this.open.insert(id.clone());
                            }
                            cx.notify();
                        })),
                )
                .when(open, |d| d.child(div().flex().flex_col().gap(px(6.)).p(px(12.)).rounded(px(8.)).bg(theme::rgb(theme::APP_BG)).children(markdown(&result))))
            })
            .child(actions)
    }
}

impl Focusable for WaTasksPage {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WaTasksPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync();
        let on = crate::plugins::setting(crate::plugins::WHATSAPP, wa_auto::SETTING);
        let tasks = self.tasks.clone();
        let header = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(24.))
            .py(px(16.))
            .border_b_1()
            .border_color(theme::rgb(theme::BORDER))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child("Tareas de clientes"))
            .child(div().text_size(px(12.5)).text_color(theme::rgb(theme::TEXT_MUTED)).child(if on {
                "Fragua detecta los pedidos de los chats cuya etiqueta está vinculada a un proyecto. Claude los trabaja en una rama aparte, solo leyendo y editando archivos; nada se sube ni se envía sin ti."
            } else {
                "Las tareas automáticas están apagadas (Plugins → WhatsApp → Tareas automáticas de clientes)."
            }))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(12.5)).text_color(theme::rgb(theme::DELETED)).child(e)));
        let body = if tasks.is_empty() {
            div().p(px(24.)).text_size(px(13.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(
                "Todavía no hay tareas. Ponle a tu cliente una etiqueta y vincúlala a su proyecto (clic derecho sobre la etiqueta en la lista de chats → Proyecto). Cuando te pida algo, aparecerá aquí.",
            )
        } else {
            let cards: Vec<_> = tasks.iter().enumerate().map(|(i, t)| self.card(i, t, cx).into_any_element()).collect();
            div().flex().flex_col().gap(px(12.)).p(px(24.)).children(cards)
        };
        div()
            .id("wa-tasks-page")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::rgb(theme::APP_BG))
            .child(header)
            .child(div().id("wa-tasks-body").flex_1().min_h_0().overflow_y_scroll().child(body))
    }
}
