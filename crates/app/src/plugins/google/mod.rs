//! Plugin "Google Calendar y Gmail": today's agenda with one-click Meet / Zoom links, meeting
//! reminders, unread mail, a "next meeting" card in the sidebar and launcher results.
//! Read-only, through the account connected with OAuth (`auth.rs`); data in `sync.rs`.

pub mod auth;
pub mod config;
pub mod page;
pub mod sync;

use gpui::{App, FontWeight, div, prelude::*, px};

use super::{GOOGLE, Manifest, builtin, choice, spec, spec_off};
use crate::theme;

pub const ABOUT: &str = r#"## Qué hace
Tu día de Google sin abrir el navegador.

- **Agenda** de hoy y mañana con todos los calendarios que ves en Google Calendar.
- **Unirse** abre el link de Meet, Zoom o Teams de la reunión en un clic.
- **Aviso** de macOS unos minutos antes de cada reunión.
- **Próxima reunión** al pie de la barra lateral cuando falta menos de una hora.
- **Correos sin leer** de la bandeja de entrada; un clic abre el hilo en Gmail.
- En el launcher (⌘Space): `meet` para unirte a la reunión actual o la siguiente, `agenda`
  para ver el día y `mail` para los correos sin leer.

## Privacidad
Solo lectura: Fragua no envía correos ni cambia eventos. El token queda en el Llavero de
macOS y los datos se consultan directo a Google cada 2 minutos.

## Conectar
Necesita un **OAuth Client ID** de tipo *App de escritorio* de Google Cloud (se crea una vez).
Los pasos están en **Configuración**."#;

pub fn manifest() -> Manifest {
    builtin(
        GOOGLE,
        "Google Calendar y Gmail",
        "icons/calendar.svg",
        "Agenda del día con link de Meet en un clic, avisos antes de cada reunión y correos sin leer, en la app y en el launcher.",
        vec![
            choice("notify_minutes", "Aviso antes de las reuniones", "Notificación de macOS", &[("off", "No avisar"), ("1", "1 min"), ("5", "5 min"), ("10", "10 min"), ("15", "15 min")], "5"),
            spec("sidebar_card", "Próxima reunión en la barra lateral", "Cuando falta menos de una hora, con botón para unirse"),
            spec("launcher_results", "Agenda y correo en el launcher", "meet, agenda, mail en ⌘Space"),
            spec_off("mail_notifications", "Notificar correos nuevos", "Solo correos importantes de la bandeja Principal (sin Promociones, Social, Notificaciones ni Foros)"),
        ],
    )
}

/// Start syncing when the plugin is on (called at launch and when it's switched on).
pub fn init_if_enabled(cx: &mut App) {
    if super::enabled(GOOGLE) {
        sync::init(cx);
    }
}

/// Occurrences hidden from the sidebar card with its ✕: `(event id, end)`. With
/// `singleEvents=true` each occurrence of a recurring event has its own id, so only that one is
/// hidden. Saved in `<state dir>/google-dismissed.json`; entries drop once the event ends.
static DISMISSED: std::sync::Mutex<Option<Vec<(String, i64)>>> = std::sync::Mutex::new(None);

fn dismissed_path() -> std::path::PathBuf {
    workspace_state::state_dir().join("google-dismissed.json")
}

fn with_dismissed<R>(f: impl FnOnce(&mut Vec<(String, i64)>) -> R) -> R {
    let mut guard = DISMISSED.lock().unwrap_or_else(|e| e.into_inner());
    let list = guard.get_or_insert_with(|| std::fs::read(dismissed_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default());
    f(list)
}

fn is_dismissed(id: &str) -> bool {
    with_dismissed(|l| l.iter().any(|(d, _)| d == id))
}

fn dismiss(e: &sync::Event) {
    with_dismissed(|l| {
        let t = sync::now();
        l.retain(|(_, end)| *end > t);
        l.push((e.id.clone(), e.end));
        if let Ok(json) = serde_json::to_vec(l) {
            let _ = std::fs::write(dismissed_path(), json);
        }
    });
}

/// Sidebar card for the meeting happening now or starting within the hour.
pub fn sidebar_card(cx: &App) -> Option<gpui::AnyElement> {
    if !super::setting(GOOGLE, "sidebar_card") {
        return None;
    }
    let g = sync::global(cx)?;
    let e = g.read(cx).next_meeting(is_dismissed)?.clone();
    let t = sync::now();
    if e.start - t > 3600 {
        return None;
    }
    let meeting = e.meeting.clone();
    let link = e.link.clone();
    let closed = e.clone();
    Some(
        div()
            .id("next-meeting")
            .flex()
            .items_center()
            .gap(px(10.))
            .mx(px(8.))
            .mb(px(8.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(12.))
            .bg(theme::rgb(theme::HOVER))
            .border_1()
            .border_color(theme::rgb(theme::BORDER))
            .cursor_pointer()
            .child(div().w(px(3.)).h(px(30.)).flex_none().rounded(px(2.)).bg(theme::rgb(e.color)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(theme::rgb(theme::TEXT)).child(e.title.clone()))
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.)).text_color(theme::rgb(if e.is_now(t) || e.start - t < 600 { theme::ACCENT } else { theme::TEXT_FAINT })).child(format!("{} · {}", sync::fmt_time(e.start), sync::fmt_until(e.start, e.end)))),
            )
            .when_some(meeting, |d, url| {
                d.child(crate::plugins::detail::primary_button("next-meeting-join", "Unirse").h(px(24.)).px(px(10.)).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    sync::open(&url);
                }))
            })
            .child(
                div()
                    .id("next-meeting-close")
                    .flex_none()
                    .p(px(4.))
                    .rounded(px(5.))
                    .text_color(theme::rgb(theme::TEXT_FAINT))
                    .hover(|s| s.bg(theme::rgb(theme::BORDER)).text_color(theme::rgb(theme::TEXT)))
                    .tooltip(|_, cx| cx.new(|_| crate::git_panel::Tooltip("Omitir este evento")).into())
                    .child(gpui::svg().path("icons/close.svg").size(px(10.)).text_color(theme::rgb(theme::TEXT_FAINT)))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        dismiss(&closed);
                        window.refresh();
                    }),
            )
            .on_click(move |_, _, _| {
                if !link.is_empty() {
                    sync::open(&link);
                }
            })
            .into_any_element(),
    )
}
