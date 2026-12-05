//! WhatsApp links open the chat in Fragua instead of WhatsApp Web / the desktop app:
//! `wa.me/<phone>`, `api.whatsapp.com/send?phone=`, `web.whatsapp.com/send?phone=` and
//! `whatsapp://send?phone=` (with an optional `text=` that lands in the composer, unsent).
//! They come from Fragua's own links, from tabs in Brave (the tab is closed, like YouTube
//! links) and, for `whatsapp://`, from any app (Fragua is registered as its handler).

use std::sync::atomic::{AtomicBool, Ordering};

use futures::StreamExt;
use gpui::App;

#[derive(Debug, PartialEq, Eq)]
pub struct Link {
    /// Digits only, with country code.
    pub phone: String,
    pub text: String,
}

/// The chat a WhatsApp link points at, if `url` is one with a phone number (invite and
/// business-message links carry none).
pub fn parse(url: &str) -> Option<Link> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let rest = rest.split_once('#').map_or(rest, |(a, _)| a);
    let (head, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = head.split_once('/').unwrap_or((head, ""));
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let param = |key: &str| query.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| decode(v)));
    let raw = match (scheme.as_str(), host) {
        ("http" | "https", "wa.me") => decode(path.split('/').next().unwrap_or("")),
        ("http" | "https", "api.whatsapp.com" | "web.whatsapp.com") if path.trim_end_matches('/') == "send" => param("phone")?,
        ("whatsapp", "send") => param("phone")?,
        _ => return None,
    };
    let phone: String = raw.chars().filter(char::is_ascii_digit).collect();
    (7..=15).contains(&phone.len()).then(|| Link { phone, text: param("text").unwrap_or_default() })
}

/// Percent-decoding, `+` as a space.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(b'?'));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Is the feature on (plugin and its "open_links" setting)?
pub fn enabled() -> bool {
    crate::plugins::enabled(crate::plugins::WHATSAPP) && crate::plugins::setting(crate::plugins::WHATSAPP, "open_links")
}

/// Open the chat of a WhatsApp link in the front window. False when it isn't one (or the
/// feature is off): the caller opens it the usual way then.
pub fn open_link(url: &str, cx: &mut App) -> bool {
    use crate::workspace::{Workspace, workspace_windows};
    if !enabled() {
        return false;
    }
    let Some(link) = parse(url) else { return false };
    let jid = format!("{}@s.whatsapp.net", link.phone);
    let name = whatsapp::WhatsApp::global().store().display_name(&jid);
    let target = cx.active_window().and_then(|w| w.downcast::<Workspace>()).or_else(|| workspace_windows(cx).first().copied());
    let Some(target) = target else { return false };
    if !link.text.is_empty() {
        super::chat_view::queue_draft(&whatsapp::accounts::selected(), whatsapp::ipc::SendRequest { id: 0, chat: jid.clone(), chat_name: name.clone(), text: link.text, files: Vec::new(), quote: None });
    }
    let _ = target.update(cx, |ws, window, cx| {
        ws.open_chat(&jid, &name, window, cx);
        window.activate_window();
    });
    cx.activate(true);
    true
}

/// Idempotent: Brave tabs on WhatsApp links are handed to `open_link`.
pub fn init(cx: &mut App) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
    crate::brave_guard::set_whatsapp_handoff(tx);
    cx.spawn(async move |cx| {
        while let Some(url) = rx.next().await {
            if cx.update(|cx| open_link(&url, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(phone: &str, text: &str) -> Option<Link> {
        Some(Link { phone: phone.into(), text: text.into() })
    }

    #[test]
    fn parses_whatsapp_links() {
        assert_eq!(parse("https://wa.me/593992814671"), link("593992814671", ""));
        assert_eq!(parse("https://wa.me/+593 99 281-4671?text=Hola%20mundo+hoy"), link("593992814671", "Hola mundo hoy"));
        assert_eq!(parse("https://api.whatsapp.com/send/?phone=593992814671&text=Hi&type=phone_number"), link("593992814671", "Hi"));
        assert_eq!(parse("https://web.whatsapp.com/send?phone=593992814671"), link("593992814671", ""));
        assert_eq!(parse("whatsapp://send?phone=593992814671&text=Hola%C3%A9"), link("593992814671", "Holaé"));
    }

    #[test]
    fn ignores_other_links() {
        assert_eq!(parse("https://wa.me/message/ABCDEF"), None);
        assert_eq!(parse("https://chat.whatsapp.com/Invite123"), None);
        assert_eq!(parse("https://web.whatsapp.com/"), None);
        assert_eq!(parse("https://example.com/send?phone=593992814671"), None);
        assert_eq!(parse("https://wa.me/123"), None);
    }
}
