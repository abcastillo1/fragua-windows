//! Plugin "Portapapeles": history of copied text, searchable from the launcher (`clip …`) and
//! from its page; pinned entries work as snippets. Picking an entry pastes it into the app in
//! front (needs the Accessibility permission; otherwise it's just copied).

pub mod history;
pub mod page;
#[cfg_attr(not(target_os = "macos"), path = "../../stub/clipboard_shelf.rs")]
pub mod shelf;

use gpui::{ClickEvent, Context, Render, Window, div, prelude::*, px};

use super::detail::{button, section_title};
use super::{Manifest, builtin, choice, spec};
use crate::theme;

pub const ABOUT: &str = r#"## Qué hace
Guarda todo lo que copias para que lo vuelvas a pegar cuando quieras.

- **Sube el mouse hasta el notch** (donde está la cámara) o usa **⌃⌘V**: el historial baja
  como una tira de tarjetas con vista previa según lo que copiaste: texto, links, colores,
  imágenes y archivos.
- **Clic** o **Enter** pega en la app donde estabas. **←/→** mueven, **Tab** cambia de
  categoría, **espacio** o **↓** abre la vista previa (el color en HEX/RGB/HSL/CMYK, la imagen
  completa, el texto entero), **⌘1…9** pega directo, **⌘D** favorito, **⌘⌫** borra.
- Las imágenes y archivos se **arrastran** de la tarjeta (o de la vista previa) a cualquier app.
- `clip` en el launcher (⌘Space) busca solo en el texto.
- **Favoritos** (la estrella): textos que usas seguido (firmas, comandos, direcciones…). Nunca
  se borran.
- La pestaña **Portapapeles** (⌘⇧P › "Portapapeles") muestra el historial completo: copiar,
  fijar o borrar entradas.
- Lo que copian los gestores de contraseñas (1Password, Bitwarden…) no se guarda: esas apps
  marcan sus copias como ocultas.
- Todo queda en este Mac (`clipboard.json`), nada sale a internet.

## Pegar directo
Para pegar en la otra app, macOS pide el permiso de **Accesibilidad** para Fragua. Sin él, la
entrada se copia y la pegas tú con ⌘V."#;

pub fn manifest() -> Manifest {
    builtin(
        super::CLIPBOARD,
        "Portapapeles",
        "icons/clipboard.svg",
        "Historial de lo que copias (texto, links, colores, imágenes y archivos) bajo el notch o con ⌃⌘V, con favoritos, vista previa y pegado directo.",
        vec![
            spec("notch_hover", "Abrir desde el notch", "Sube el mouse al borde de arriba, donde está la cámara, para ver el historial"),
            spec("global_hotkey", "Atajo global ⌃⌘V", "Abre el historial bajo el notch desde cualquier app"),
            spec("paste_on_pick", "Pegar al elegir", "Pega en la app de adelante (si no, solo copia)"),
            choice("history_size", "Entradas guardadas", "Los fijados no cuentan", &[("100", "100"), ("500", "500"), ("2000", "2000")], "500"),
            choice("history_days", "Borrar entradas de más de", "Los fijados nunca se borran", &[("1", "1 día"), ("7", "7 días"), ("30", "30 días"), ("never", "Nunca")], "30"),
        ],
    )
}

/// Page section: Accessibility status, entry count, clear history.
pub struct ClipboardConfig;

impl ClipboardConfig {
    pub fn new(cx: &mut Context<Self>) -> Self {
        if let Some(h) = history::global(cx) {
            cx.observe(&h, |_, _, cx| cx.notify()).detach();
        }
        Self
    }
}

impl Render for ClipboardConfig {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let trusted = history::accessibility_trusted();
        let h = history::global(cx);
        let (total, pinned) = h.as_ref().map(|h| {
            let e = &h.read(cx).entries;
            (e.len(), e.iter().filter(|c| c.pinned).count())
        }).unwrap_or((0, 0));
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(section_title("Pegar en otras apps"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(8.)).rounded_full().bg(theme::rgb(if trusted { theme::ADDED } else { theme::MODIFIED })))
                    .child(div().flex_1().text_size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(if trusted {
                        "Permiso de Accesibilidad concedido: Enter pega directo."
                    } else {
                        "Sin permiso de Accesibilidad: al elegir se copia y pegas con ⌘V."
                    }))
                    .when(!trusted, |d| d.child(button("clip-ax", "icons/lock.svg", "Dar permiso").on_click(|_, _, _| history::open_accessibility_settings()))),
            )
            .child(div().pt(px(8.)).child(section_title("Historial")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().text_size(px(13.)).text_color(theme::rgb(theme::TEXT_MUTED)).child(format!("{total} entradas · {pinned} favoritas")))
                    .when_some(h, |d, h| {
                        d.child(button("clip-clear", "icons/trash.svg", "Borrar historial").on_click(cx.listener(move |_, _: &ClickEvent, _, cx| h.update(cx, |h, cx| h.clear(cx)))))
                    }),
            )
    }
}
