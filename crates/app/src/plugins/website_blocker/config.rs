//! Website blocker section of its page: custom profiles (list, on/off, create, edit, delete).
//! The categories (adult, gambling, YouTube, social) are the plugin's switches above it.

use gpui::{ClickEvent, Context, Entity, Focusable, FontWeight, Render, SharedString, WeakEntity, Window, div, prelude::*, px};

use super::profiles::{self, Mode, Profile};
use crate::plugins::detail::{primary_button, section_title};
use crate::plugins::panel::{switch, when};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;
use crate::workspace::Workspace;

struct Editor {
    /// `None`: a new profile.
    id: Option<u64>,
    name: Entity<TextInput>,
    sites: Entity<TextInput>,
    schedule: Entity<TextInput>,
    mode: Mode,
    error: Option<String>,
}

pub struct BlockerConfig {
    ws: WeakEntity<Workspace>,
    list: Vec<Profile>,
    editor: Option<Editor>,
    message: Option<(SharedString, bool)>,
}

impl BlockerConfig {
    pub fn new(ws: WeakEntity<Workspace>, _: &mut Window, _: &mut Context<Self>) -> Self {
        Self { ws, list: profiles::load(), editor: None, message: None }
    }

    /// Save and apply everywhere (/etc/hosts, Brave, other windows).
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = profiles::save(&self.list) {
            self.message = Some((format!("No se pudo guardar block-profiles.json: {e}").into(), true));
        }
        if let Some(ws) = self.ws.upgrade() {
            ws.update(cx, |w, cx| w.plugins_changed_everywhere(window, cx));
        }
        cx.notify();
    }

    fn toggle(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let now = profiles::now();
        let Some(p) = self.list.iter_mut().find(|p| p.id == id) else { return };
        p.enabled = !p.enabled;
        if p.enabled {
            p.off_since = None;
            self.message = None;
        } else {
            p.off_since = Some(now);
            self.message = Some(("Se desactiva en 24 h (sin desbloqueos por impulso). Vuelve a activarlo para cancelar.".into(), false));
        }
        self.commit(window, cx);
    }

    fn delete(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let now = profiles::now();
        if self.list.iter().any(|p| p.id == id && p.active(now)) {
            return;
        }
        self.list.retain(|p| p.id != id);
        self.message = None;
        self.commit(window, cx);
    }

    fn edit(&mut self, id: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let p = id.and_then(|id| self.list.iter().find(|p| p.id == id).cloned()).unwrap_or_default();
        let input = |placeholder: &'static str, text: String, cx: &mut Context<Self>| {
            let i = cx.new(|cx| {
                let mut i = TextInput::new(placeholder, cx);
                if !text.is_empty() {
                    i.set_text(&text, cx);
                    i.move_end(cx);
                }
                i
            });
            cx.subscribe_in(&i, window, |this, _, e: &TextInputEvent, window, cx| match e {
                TextInputEvent::Submit { .. } => this.save(window, cx),
                TextInputEvent::Cancel => {
                    this.editor = None;
                    cx.notify();
                }
                TextInputEvent::Changed => {}
            })
            .detach();
            i
        };
        let name = input("Nombre, p. ej. Streaming", p.name.clone(), cx);
        let sites = input("netflix.com, primevideo.com, disneyplus.com", p.websites.join(", "), cx);
        let schedule = input("Siempre bloqueado. P. ej.: dom  ·  lun-vie 18:00-20:00; sáb,dom", profiles::describe_schedule(&p.allowed), cx);
        window.focus(&name.read(cx).focus_handle(cx));
        self.editor = Some(Editor { id, name, sites, schedule, mode: p.mode, error: None });
        self.message = None;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_mut() else { return };
        let name = ed.name.read(cx).content.trim().to_string();
        let sites = profiles::parse_sites(&ed.sites.read(cx).content);
        let allowed = if ed.mode == Mode::Brave { profiles::parse_schedule(&ed.schedule.read(cx).content) } else { Ok(Vec::new()) };
        let err = match (&name, &sites, &allowed) {
            (n, _, _) if n.is_empty() => Some("Ponle un nombre.".to_string()),
            (_, s, _) if s.is_empty() => Some("Agrega al menos un sitio (dominio, p. ej. netflix.com).".to_string()),
            (_, _, Err(e)) => Some(e.clone()),
            _ => None,
        };
        if let Some(e) = err {
            ed.error = Some(e);
            cx.notify();
            return;
        }
        let allowed = allowed.unwrap_or_default();
        let mode = ed.mode;
        match ed.id.and_then(|id| self.list.iter_mut().find(|p| p.id == id)) {
            Some(p) => {
                p.name = name;
                p.websites = sites;
                p.mode = mode;
                p.allowed = allowed;
            }
            None => {
                let id = self.list.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                self.list.push(Profile { id, name, websites: sites, mode, allowed, enabled: true, off_since: None });
            }
        }
        self.editor = None;
        self.message = Some(("Perfil guardado".into(), false));
        self.commit(window, cx);
    }

    fn render_editor(&self, ed: &Editor, cx: &mut Context<Self>) -> gpui::AnyElement {
        let field = |input: Entity<TextInput>| {
            div().h(px(30.)).px(px(10.)).flex().items_center().rounded(px(6.)).border_1().border_color(theme::rgb(theme::BORDER)).bg(theme::rgb(theme::EDITOR_BG)).text_size(px(12.5)).child(input)
        };
        let label = |t: &'static str| div().pt(px(4.)).text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(t);
        let hint = |t: &'static str| div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(t);
        let mut pills = div().flex().flex_none().items_center().p(px(2.)).gap(px(2.)).rounded(px(7.)).bg(theme::rgb(theme::HOVER)).border_1().border_color(theme::rgb(theme::BORDER));
        for m in Mode::ALL {
            let on = m == ed.mode;
            pills = pills.child(
                div()
                    .id(SharedString::from(format!("bp-mode-{m:?}")))
                    .px(px(9.))
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .rounded(px(5.))
                    .text_size(px(11.5))
                    .when(on, |d| d.bg(theme::rgb(theme::BRAND_DEEP)).text_color(theme::rgb(0xffffff)))
                    .when(!on, |d| d.text_color(theme::rgb(theme::TEXT_MUTED)).cursor_pointer().hover(|s| s.bg(theme::rgb(theme::SELECTED))))
                    .child(m.label())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(ed) = this.editor.as_mut() {
                            ed.mode = m;
                            cx.notify();
                        }
                    })),
            );
        }
        let mode_hint = match ed.mode {
            Mode::System => "Bloqueados en todas las apps vía /etc/hosts (macOS pide tu contraseña). Sin horarios.",
            Mode::Brave => "La pestaña de Brave queda en blanco; otras apps siguen funcionando.",
            Mode::NoVideo => "El sitio abre en Brave, pero sin videos (las imágenes se ven).",
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(14.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::rgb(theme::BRAND_EDGE))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(if ed.id.is_some() { "Editar perfil" } else { "Nuevo perfil" }))
            .child(label("Nombre"))
            .child(field(ed.name.clone()))
            .child(label("Sitios"))
            .child(field(ed.sites.clone()))
            .child(hint("Dominios separados por coma o espacio. www. y subdominios se incluyen solos en Brave."))
            .child(label("Dónde"))
            .child(div().flex().child(pills))
            .child(hint(mode_hint))
            .when(ed.mode == Mode::Brave, |d| {
                d.child(label("Horas permitidas (opcional)"))
                    .child(field(ed.schedule.clone()))
                    .child(hint("Vacío = siempre bloqueado. Días: lun, mar, mié, jue, vie, sáb, dom, rangos (lun-vie) o todos; sin horas = el día completo. Varias ventanas con ;"))
            })
            .when_some(ed.error.clone(), |d, e| d.child(div().text_size(px(12.)).text_color(theme::rgb(theme::DELETED)).child(e)))
            .child(
                div()
                    .pt(px(6.))
                    .flex()
                    .gap(px(8.))
                    .child(primary_button("bp-save", "Guardar").on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.save(w, cx))))
                    .child(small_button("bp-cancel", "Cancelar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.editor = None;
                        cx.notify();
                    }))),
            )
            .into_any_element()
    }

    fn render_row(&self, i: usize, p: &Profile, now: i64, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = p.id;
        let active = p.active(now);
        let mut detail = format!("{} · {} sitio{}", p.mode.label(), p.websites.len(), if p.websites.len() == 1 { "" } else { "s" });
        if p.mode == Mode::Brave && !p.allowed.is_empty() {
            detail.push_str(&format!(" · permitido: {}", profiles::describe_schedule(&p.allowed)));
        }
        let sites = p.websites.iter().take(4).cloned().collect::<Vec<_>>().join(", ") + if p.websites.len() > 4 { "…" } else { "" };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .py(px(10.))
            .when(i > 0, |d| d.border_t_1().border_color(theme::rgb(theme::BORDER)))
            .child(
                div()
                    .id(SharedString::from(format!("bp-sw-{id}")))
                    .cursor_pointer()
                    .child(switch(p.enabled))
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.toggle(id, w, cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(13.)).text_color(theme::rgb(theme::TEXT)).child(p.name.clone()))
                    .child(div().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(detail))
                    .child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).truncate().child(sites))
                    .when_some(p.off_at(now), |d, t| d.child(div().text_size(px(11.)).text_color(theme::rgb(theme::MODIFIED)).child(format!("Se apaga {}", when(t))))),
            )
            .child(small_button(SharedString::from(format!("bp-edit-{id}")), "Editar").on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.edit(Some(id), w, cx))))
            .when(!active, |d| d.child(small_button(SharedString::from(format!("bp-del-{id}")), "Borrar").on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.delete(id, w, cx)))))
            .into_any_element()
    }
}

fn small_button(id: impl Into<gpui::ElementId>, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .px(px(10.))
        .h(px(26.))
        .rounded(px(6.))
        .cursor_pointer()
        .border_1()
        .border_color(theme::rgb(theme::BORDER))
        .bg(theme::rgb(theme::HOVER))
        .hover(|s| s.bg(theme::rgb(theme::SELECTED)))
        .text_size(px(12.))
        .text_color(theme::rgb(theme::TEXT))
        .child(label)
}

impl Render for BlockerConfig {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = profiles::now();
        let wanted = crate::plugins::wanted(crate::plugins::WEBSITE_BLOCKER);
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().child(section_title("Perfiles personalizados")))
                    .when(self.editor.is_none() && wanted, |d| d.child(small_button("bp-new", "+ Nuevo perfil").on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.edit(None, w, cx))))),
            );
        if self.list.is_empty() && self.editor.is_none() {
            col = col.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child("Tus propias listas: p. ej. “Streaming” (Netflix, Prime…) en Brave, o “Noticias” permitidas solo los domingos."));
        }
        if !self.list.is_empty() {
            let mut list = div().flex().flex_col().rounded(px(8.)).border_1().border_color(theme::rgb(theme::BORDER)).overflow_hidden();
            for (i, p) in self.list.iter().enumerate() {
                list = list.child(self.render_row(i, p, now, cx));
            }
            col = col.child(list.when(!wanted, |d| d.opacity(0.5)));
        }
        if let Some(ed) = &self.editor {
            col = col.child(self.render_editor(ed, cx));
        }
        if let Some((m, err)) = &self.message {
            col = col.child(div().text_size(px(12.)).text_color(theme::rgb(if *err { theme::DELETED } else { theme::TEXT_MUTED })).child(m.clone()));
        }
        col
    }
}
