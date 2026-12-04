//! The plugin page's section: saved accounts (search, show, copy, edit, delete — each behind
//! Touch ID), new account, imports, permissions.

use std::time::Duration;

use gpui::{ClickEvent, Context, Entity, Focusable, FontWeight, PathPromptOptions, Render, SharedString, Window, div, prelude::*, px, svg};

use super::import::{self, Browser};
use super::vault::{self, Entry};
use super::{auth, ax};
use crate::plugins::detail::{button, primary_button, section_title};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme;

struct Editor {
    /// Empty: a new account.
    id: String,
    title: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    sites: Entity<TextInput>,
    apps: Entity<TextInput>,
    notes: Entity<TextInput>,
    show_password: bool,
    error: Option<String>,
}

pub struct PasswordsConfig {
    list: Vec<Entry>,
    search: Entity<TextInput>,
    editor: Option<Editor>,
    /// Account id → its password, shown for a few seconds.
    revealed: Option<(String, String)>,
    message: Option<(SharedString, bool)>,
    busy: bool,
    seen_generation: u64,
}

impl PasswordsConfig {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Buscar por nombre, usuario o sitio…", cx));
        cx.subscribe_in(&search, window, |_, _, e: &TextInputEvent, _, cx| {
            if let TextInputEvent::Changed = e {
                cx.notify();
            }
        })
        .detach();
        // Picks up saves from the browser prompt and permission changes.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { list: vault::load(), search, editor: None, revealed: None, message: None, busy: false, seen_generation: u64::MAX }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.list = vault::load();
        cx.notify();
    }

    fn say(&mut self, msg: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        self.message = Some((msg.into(), error));
        cx.notify();
    }

    /// Touch ID, then the account's password, then `then` (on the main thread).
    fn with_password(&mut self, id: String, reason: String, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.message = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if !auth::authenticate(&reason) {
                        return Err(None);
                    }
                    vault::password(&id).map_err(|e| Some(format!("{e:#}")))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(pw) => then(this, pw, window, cx),
                    Err(Some(e)) => this.say(e, true, cx),
                    Err(None) => cx.notify(),
                }
            });
        })
        .detach();
    }

    fn reveal(&mut self, e: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        if self.revealed.as_ref().is_some_and(|(id, _)| *id == e.id) {
            self.revealed = None;
            cx.notify();
            return;
        }
        let id = e.id.clone();
        self.with_password(e.id.clone(), format!("ver la contraseña de {}", e.title), window, cx, move |this, pw, _, cx| {
            this.revealed = Some((id.clone(), pw));
            cx.notify();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(20)).await;
                let _ = this.update(cx, |this, cx| {
                    if this.revealed.as_ref().is_some_and(|(r, _)| *r == id) {
                        this.revealed = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        });
    }

    fn copy(&mut self, e: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let title = e.title.clone();
        self.with_password(e.id.clone(), format!("copiar la contraseña de {}", e.title), window, cx, move |this, pw, _, cx| {
            ax::copy_concealed(&pw, Duration::from_secs(45));
            this.say(format!("Contraseña de {title} copiada; se borra del portapapeles en 45 s."), false, cx);
        });
    }

    fn delete(&mut self, e: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let (id, title) = (e.id.clone(), e.title.clone());
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("¿Borrar “{title}”?"), Some("La contraseña se borra del Llavero."), &["Borrar", "Cancelar"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.with_password(id.clone(), format!("borrar la contraseña de {title}"), window, cx, move |this, _, _, cx| {
                    match vault::delete(&id) {
                        Ok(()) => this.say(format!("“{title}” borrada"), false, cx),
                        Err(e) => this.say(format!("{e:#}"), true, cx),
                    }
                    this.reload(cx);
                });
            });
        })
        .detach();
    }

    fn edit(&mut self, e: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let entry = e.clone();
        self.with_password(e.id.clone(), format!("editar la contraseña de {}", e.title), window, cx, move |this, pw, window, cx| this.open_editor(entry, pw, window, cx));
    }

    fn open_editor(&mut self, e: Entry, password: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = |placeholder: &'static str, text: &str, cx: &mut Context<Self>| {
            let i = cx.new(|cx| {
                let mut i = TextInput::new(placeholder, cx);
                if !text.is_empty() {
                    i.set_text(text, cx);
                    i.move_end(cx);
                }
                i
            });
            cx.subscribe_in(&i, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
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
        let title = input("Nombre, p. ej. GitHub", &e.title, cx);
        let username = input("usuario o correo", &e.username, cx);
        let pw = input("contraseña", &password, cx);
        pw.update(cx, |p, cx| p.set_masked(true, cx));
        let sites = input("github.com, gitlab.com", &e.sites.join(", "), cx);
        let apps = input("com.tinyspeck.slackmacgap", &e.apps.join(", "), cx);
        let notes = input("Notas (opcional)", &e.notes, cx);
        let first = if e.username.is_empty() && !e.title.is_empty() { &username } else { &title };
        window.focus(&first.read(cx).focus_handle(cx));
        self.editor = Some(Editor { id: e.id, title, username, password: pw, sites, apps, notes, show_password: false, error: None });
        self.message = None;
        cx.notify();
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_mut() else { return };
        let text = |i: &Entity<TextInput>, cx: &Context<Self>| i.read(cx).content.trim().to_string();
        let list = |s: String| s.split([',', ' ', '\n']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>();
        let password = ed.password.read(cx).content.clone();
        let sites = list(text(&ed.sites, cx));
        let apps = list(text(&ed.apps, cx));
        let err = if password.is_empty() {
            Some("Falta la contraseña.")
        } else if sites.is_empty() && apps.is_empty() {
            Some("Agrega al menos un sitio (dominio) o una app, para saber dónde rellenarla.")
        } else {
            None
        };
        if let Some(e) = err {
            ed.error = Some(e.into());
            cx.notify();
            return;
        }
        let mut entry = vault::get(&ed.id).unwrap_or_default();
        entry.title = text(&ed.title, cx);
        entry.username = text(&ed.username, cx);
        entry.sites = sites;
        entry.apps = apps;
        entry.notes = text(&ed.notes, cx);
        match vault::upsert(entry, Some(&password)) {
            Ok(_) => {
                self.editor = None;
                self.say("Guardada en el Llavero", false, cx);
                self.reload(cx);
            }
            Err(e) => {
                if let Some(ed) = self.editor.as_mut() {
                    ed.error = Some(format!("{e:#}"));
                }
                cx.notify();
            }
        }
    }

    fn import_browser(&mut self, b: Browser, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.say(format!("Importando de {}… (macOS te pedirá permitir el acceso a “{} Safe Storage”)", b.label(), b.label()), false, cx);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { import::from_browser(b) }).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(rep) => this.say(rep.summary(b.label()), false, cx),
                    Err(e) => this.say(format!("{e:#}"), true, cx),
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn import_csv(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Importar CSV".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            let r = cx.background_executor().spawn(async move { import::from_csv(&p) }).await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(rep) => this.say(format!("{}. Borra el CSV: tiene tus contraseñas en texto plano.", rep.summary("CSV")), false, cx),
                    Err(e) => this.say(format!("{e:#}"), true, cx),
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn render_editor(&self, ed: &Editor, cx: &mut Context<Self>) -> gpui::AnyElement {
        let field = |input: Entity<TextInput>| div().h(px(30.)).px(px(10.)).flex().items_center().rounded(px(6.)).border_1().border_color(theme::rgb(theme::BORDER)).bg(theme::rgb(theme::EDITOR_BG)).text_size(px(12.5)).child(input);
        let label = |t: &'static str| div().pt(px(4.)).text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(t);
        let hint = |t: &'static str| div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(t);
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(14.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::rgb(theme::BRAND_EDGE))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(if ed.id.is_empty() { "Nueva cuenta" } else { "Editar cuenta" }))
            .child(label("Nombre"))
            .child(field(ed.title.clone()))
            .child(label("Usuario"))
            .child(field(ed.username.clone()))
            .child(label("Contraseña"))
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(div().flex_1().child(field(ed.password.clone())))
                    .child(small_button("pw-ed-show", if ed.show_password { "Ocultar" } else { "Mostrar" }).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(ed) = this.editor.as_mut() {
                            ed.show_password = !ed.show_password;
                            let masked = !ed.show_password;
                            ed.password.update(cx, |p, cx| p.set_masked(masked, cx));
                        }
                        cx.notify();
                    })))
                    .child(small_button("pw-ed-gen", "Generar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(ed) = this.editor.as_mut() {
                            let pw = vault::generate();
                            ed.show_password = true;
                            ed.password.update(cx, |p, cx| {
                                p.set_text(&pw, cx);
                                p.set_masked(false, cx);
                            });
                        }
                        cx.notify();
                    }))),
            )
            .child(label("Sitios"))
            .child(field(ed.sites.clone()))
            .child(hint("Dominios separados por coma. Incluye sus subdominios (google.com sirve en accounts.google.com)."))
            .child(label("Apps de escritorio"))
            .child(field(ed.apps.clone()))
            .child(hint("IDs de app. Lo más fácil: en la app, haz clic en el campo, ⌘⇧\\ › “+ Nueva”, y se llena solo."))
            .child(label("Notas"))
            .child(field(ed.notes.clone()))
            .when_some(ed.error.clone(), |d, e| d.child(div().text_size(px(12.)).text_color(theme::rgb(theme::DELETED)).child(e)))
            .child(
                div()
                    .pt(px(6.))
                    .flex()
                    .gap(px(8.))
                    .child(primary_button("pw-ed-save", "Guardar").on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.save(w, cx))))
                    .child(small_button("pw-ed-cancel", "Cancelar").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.editor = None;
                        cx.notify();
                    }))),
            )
            .into_any_element()
    }

    fn render_row(&self, i: usize, e: &Entry, cx: &mut Context<Self>) -> gpui::AnyElement {
        let initial = e.title.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "•".into());
        let mut wher: Vec<String> = e.sites.clone();
        wher.extend(e.apps.iter().map(|a| vault::app_short(a)));
        let shown = self.revealed.as_ref().filter(|(id, _)| *id == e.id).map(|(_, pw)| pw.clone());
        let action = |id: String, icon: &'static str, tip: &'static str| {
            div()
                .id(SharedString::from(id))
                .size(px(26.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(theme::rgb(theme::SELECTED)))
                .tooltip(move |_, cx| cx.new(|_| crate::git_panel::Tooltip(tip)).into())
                .child(svg().path(icon).size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)))
        };
        let (e1, e2, e3, e4) = (e.clone(), e.clone(), e.clone(), e.clone());
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .py(px(9.))
            .when(i > 0, |d| d.border_t_1().border_color(theme::rgb(theme::BORDER)))
            .child(
                div()
                    .size(px(30.))
                    .flex_none()
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::rgb(0x1f5c47))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::rgb(0xffffff))
                    .child(initial),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(13.)).text_color(theme::rgb(theme::TEXT)).truncate().child(e.title.clone()))
                    .child(div().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_MUTED)).truncate().child(if e.username.is_empty() { "(sin usuario)".to_string() } else { e.username.clone() }))
                    .child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).truncate().child(wher.join(", ")))
                    .when_some(shown, |d, pw| d.child(div().pt(px(2.)).font_family(theme::MONO_FONT).text_size(px(12.5)).text_color(theme::rgb(theme::MODIFIED)).child(pw))),
            )
            .child(action(format!("pw-eye-{i}"), "icons/eye.svg", "Ver (Touch ID)").on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.reveal(&e1, w, cx))))
            .child(action(format!("pw-copy-{i}"), "icons/copy.svg", "Copiar contraseña (Touch ID)").on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.copy(&e2, w, cx))))
            .child(action(format!("pw-edit-{i}"), "icons/edit.svg", "Editar (Touch ID)").on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.edit(&e3, w, cx))))
            .child(action(format!("pw-del-{i}"), "icons/trash.svg", "Borrar (Touch ID)").on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.delete(&e4, w, cx))))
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
        .h(px(28.))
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

impl Render for PasswordsConfig {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Saved from the browser prompt, or "+ Nueva" from the picker.
        let generation = super::generation();
        if generation != self.seen_generation {
            self.seen_generation = generation;
            self.list = vault::load();
            if let Some(e) = super::PREFILL.lock().ok().and_then(|mut p| p.take()) {
                self.open_editor(e, String::new(), window, cx);
            }
        }
        let on = crate::plugins::wanted(crate::plugins::PASSWORDS);
        let trusted = ax::trusted();
        let js_blocked = super::browser::JS_BLOCKED.lock().ok().and_then(|b| b.clone());
        let q = self.search.read(cx).content.clone();
        let shown = vault::search(&self.list, &q);
        let never = vault::never_save_list();

        let mut col = div().flex().flex_col().gap(px(10.));
        if on {
            col = col.child(section_title("Permisos")).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(8.)).rounded_full().bg(theme::rgb(if trusted { theme::ADDED } else { theme::MODIFIED })))
                    .child(div().flex_1().text_size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(if trusted {
                        "Accesibilidad concedida: detecta los campos de inicio de sesión en cualquier app."
                    } else {
                        "Falta el permiso de Accesibilidad: sin él no puede ver ni rellenar campos en otras apps."
                    }))
                    .when(!trusted, |d| d.child(button("pw-ax", "icons/lock.svg", "Dar permiso").on_click(|_, _, _| ax::open_settings()))),
            );
            if let Some(app) = js_blocked {
                col = col.child(div().text_size(px(12.)).text_color(theme::rgb(theme::MODIFIED)).child(format!("{app} bloquea JavaScript desde Apple Events: actívalo en su menú Ver › Opciones para desarrolladores › Permitir JavaScript desde Apple Events, para ofrecer guardar al iniciar sesión.")));
            }
        }

        col = col.child(
            div()
                .pt(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().child(section_title("Cuentas")))
                .child(div().text_size(px(11.5)).text_color(theme::rgb(theme::TEXT_FAINT)).child(format!("{} guardadas", self.list.len()))),
        );
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .h(px(30.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::rgb(theme::BORDER))
                        .bg(theme::rgb(theme::EDITOR_BG))
                        .text_size(px(12.5))
                        .child(svg().path("icons/search.svg").size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)))
                        .child(div().flex_1().child(self.search.clone())),
                )
                .when(self.editor.is_none(), |d| d.child(button("pw-new", "icons/plus.svg", "Nueva").on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.open_editor(Entry::default(), String::new(), w, cx))))),
        );
        if let Some(ed) = &self.editor {
            col = col.child(self.render_editor(ed, cx));
        }
        if let Some((m, err)) = &self.message {
            col = col.child(div().text_size(px(12.)).text_color(theme::rgb(if *err { theme::DELETED } else { theme::TEXT_MUTED })).child(m.clone()));
        }
        if self.busy {
            col = col.child(div().text_size(px(12.)).text_color(theme::rgb(theme::MODIFIED)).child("Esperando Touch ID / el Llavero…"));
        }
        if shown.is_empty() {
            col = col.child(div().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_FAINT)).child(if self.list.is_empty() {
                "Aún no hay cuentas. Crea una, impórtalas de Brave/Chrome o inicia sesión en un sitio y acepta “Guardar”."
            } else {
                "Nada coincide con la búsqueda."
            }));
        } else {
            let mut list = div().flex().flex_col().rounded(px(8.)).border_1().border_color(theme::rgb(theme::BORDER)).overflow_hidden();
            for (i, e) in shown.iter().enumerate().take(300) {
                list = list.child(self.render_row(i, e, cx));
            }
            col = col.child(list);
        }

        col = col.child(div().pt(px(8.)).child(section_title("Importar"))).child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .when(import::browser_installed(Browser::Brave), |d| d.child(small_button("pw-imp-brave", "Desde Brave").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.import_browser(Browser::Brave, cx)))))
                .when(import::browser_installed(Browser::Chrome), |d| d.child(small_button("pw-imp-chrome", "Desde Chrome").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.import_browser(Browser::Chrome, cx)))))
                .child(small_button("pw-imp-csv", "Desde un CSV…").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.import_csv(cx)))),
        );
        col = col.child(div().text_size(px(11.)).text_color(theme::rgb(theme::TEXT_FAINT)).child("Las cuentas que ya están (mismo sitio y usuario) no se tocan. Las Contraseñas de Apple / iCloud no se pueden leer desde otra app: expórtalas a CSV desde la app Contraseñas (Archivo › Exportar)."));

        if !never.is_empty() {
            col = col.child(div().pt(px(8.)).child(section_title("Nunca ofrecer guardar en"))).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().text_size(px(12.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(never.join(", ")))
                    .child(small_button("pw-never-clear", "Limpiar").on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        vault::clear_never_save();
                        cx.notify();
                    }))),
            );
        }
        col
    }
}
