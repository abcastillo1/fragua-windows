//! Plugin "Navegador" (off by default): web pages as editor tabs, next to code and WhatsApp
//! chats. Each tab is a native `WKWebView` laid over the GPUI window (same trick as the video
//! player: the slot paints nothing and moves the view there every frame).
//!
//! * One persistent profile for every tab (cookies, local storage, logins), kept in its own
//!   `WKWebsiteDataStore` (Fragua's, not Safari's).
//! * Closing a tab releases its web view: WebKit ends that page's process and its memory is
//!   given back. Tabs restored at launch are only loaded when first shown.
//! * Ads / trackers (a hosts list compiled to a `WKContentRuleList`) and third-party cookies
//!   are blocked per the plugin's settings, applied live to every open tab.
//! * With the plugin on, links opened anywhere in Fragua (terminal, editor, Markdown, chats,
//!   Ports) open here instead of the system browser.
//!
//! `webview.rs` is the native side, `page.rs` the tab (toolbar, address bar, find bar),
//! `history.rs` the address-bar suggestions, `favicon.rs` the tab icons.

#[cfg(unix)]
pub mod control;
pub mod favicon;
pub mod history;
pub mod import;
pub mod inspect;
pub mod mcp;
pub mod page;
pub mod rules;
#[cfg_attr(not(target_os = "macos"), path = "webview_stub.rs")]
pub mod webview;

use gpui::App;

use super::{Manifest, builtin, choice, spec, spec_off};

pub const ABOUT: &str = r#"## Qué hace
Un **navegador dentro de Fragua**: cada página es un tab más, junto a tus archivos y chats de WhatsApp.

- **Links**: con el plugin activo, los links que abres en Fragua (terminal, Claude Code, editor, Markdown, WhatsApp, Puertos) se abren aquí.
- **Tabs**: botón **+** con el globo en la barra de tabs, **⌘⇧B** desde cualquier lugar o **⌘T** dentro del navegador. **⌘W** cierra el tab y libera su memoria.
- **Barra de dirección** (**⌘L**): URL o búsqueda, con sugerencias de tu historial. Atrás / adelante (**⌘[** / **⌘]**), recargar (**⌘R**), buscar en la página (**⌘F**), zoom (**⌘+** / **⌘−** / **⌘0**).
- **Tamaño completo** (**⌘⇧↵**): oculta la barra lateral y el panel de Claude; los tabs siguen visibles.
- **Sesiones persistentes**: cookies y logins se guardan entre reinicios (perfil propio de Fragua). Los tabs de cada proyecto se restauran y cargan al abrirlos.
- **Bloqueo** de anuncios / rastreadores y de cookies de terceros (configurable abajo).
- ⌘ + clic o clic central en un link: nuevo tab. Descargas a `~/Downloads`. Clic derecho → *Inspeccionar elemento* abre el inspector web.
- **Importar de Brave** (paleta de comandos: “Navegador: Importar sesiones…”): trae las cookies (sesiones abiertas) y el historial del perfil de Brave que usaste por última vez. macOS pide permiso para leer “Brave Safe Storage” del Llavero.
- **Claude Code** usa este navegador en vez de Brave: `browser_tabs`, `browser_open`, `browser_close`, `browser_screenshot`, `browser_eval_js` y `browser_pick_element` sobre los tabs del proyecto (en sesiones nuevas).

## Motor
WebKit (`WKWebView`, el motor de Safari) embebido de forma nativa: sin Electron ni procesos extra cuando no hay tabs abiertos."#;

pub fn manifest() -> Manifest {
    builtin(
        super::BROWSER,
        "Navegador",
        "icons/globe.svg",
        "Páginas web como tabs de Fragua: los links se abren aquí, sesiones persistentes y bloqueo de anuncios y cookies de terceros.",
        vec![
            spec("open_links", "Abrir links en Fragua", "Los links de la terminal, el editor, Markdown y WhatsApp se abren en un tab del navegador."),
            spec("block_ads", "Bloquear anuncios y rastreadores", "Lista de dominios de publicidad y rastreo (no carga sus pedidos)."),
            spec("block_third_party_cookies", "Bloquear cookies de terceros", "Las páginas no reciben cookies de otros dominios (si algún login falla, apágalo)."),
            spec("restore_tabs", "Restaurar tabs", "Al reabrir un proyecto vuelven sus tabs (se cargan cuando los abres)."),
            spec_off("dev_extras", "Inspector web", "Clic derecho → Inspeccionar elemento en las páginas."),
            choice(
                "search",
                "Buscador",
                "Lo que escribes en la barra y no es una dirección.",
                &[("google", "Google"), ("duckduckgo", "DuckDuckGo"), ("brave", "Brave"), ("bing", "Bing")],
                "google",
            ),
        ],
    )
}

pub fn enabled() -> bool {
    super::enabled(super::BROWSER)
}

/// Starts what the plugin runs in the background (the socket for Claude's browser tools).
pub fn init(cx: &mut App) {
    #[cfg(unix)]
    control::init(cx);
    #[cfg(not(unix))]
    let _ = cx;
}

/// A link Fragua opens in its own browser (plugin and "open links" on, http(s)).
pub fn handles(url: &str) -> bool {
    enabled() && super::setting(super::BROWSER, "open_links") && is_web(url)
}

fn is_web(url: &str) -> bool {
    let l = url.trim_start().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// Opens `url` in a browser tab of the front window. False when Fragua doesn't handle it (the
/// caller opens it in the system browser then).
pub fn open_link(url: &str, cx: &mut App) -> bool {
    use crate::workspace::{Workspace, workspace_windows};
    if !handles(url) {
        return false;
    }
    let target = cx.active_window().and_then(|w| w.downcast::<Workspace>()).or_else(|| workspace_windows(cx).first().copied());
    let Some(target) = target else { return false };
    let url = url.to_string();
    // Deferred: the click that asks is often handled inside that same window, which can't be
    // updated again until it finishes (the update would fail and the link go to Brave).
    cx.defer(move |cx| {
        let ok = target
            .update(cx, |ws, window, cx| {
                ws.open_browser(Some(url.clone()), window, cx);
                window.activate_window();
            })
            .is_ok();
        if ok {
            cx.activate(true);
        } else {
            cx.open_url(&url);
        }
    });
    true
}

/// Search URL of the chosen engine for `query`.
pub fn search_url(query: &str) -> String {
    let q = encode(query);
    match super::choice_value(super::BROWSER, "search").as_str() {
        "duckduckgo" => format!("https://duckduckgo.com/?q={q}"),
        "brave" => format!("https://search.brave.com/search?q={q}"),
        "bing" => format!("https://www.bing.com/search?q={q}"),
        _ => format!("https://www.google.com/search?q={q}"),
    }
}

/// Percent-encoding for a query parameter.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// What the address bar does with `text`: a URL to load (scheme added when missing), or a
/// search. None when it's empty.
pub fn resolve_input(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    const SCHEMES: &[&str] = &["http://", "https://", "file://", "about:", "data:", "view-source:"];
    if SCHEMES.iter().any(|s| lower.starts_with(s)) {
        return Some(t.to_string());
    }
    if t.contains(char::is_whitespace) {
        return Some(search_url(t));
    }
    let host_port = t.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(host_port, |(h, _)| h);
    let local = host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host.ends_with(".test") || is_ipv4(host);
    if local {
        return Some(format!("http://{t}"));
    }
    let tld = host.rsplit('.').next().unwrap_or("");
    let looks_host = host.contains('.')
        && tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && host.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.')
        && !host.starts_with('.')
        && !host.contains("..");
    if looks_host { Some(format!("https://{t}")) } else { Some(search_url(t)) }
}

fn is_ipv4(h: &str) -> bool {
    let parts: Vec<&str> = h.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok())
}

/// "github.com/judare/fragua" for the tab tooltip and the address bar while it isn't edited.
pub fn display_url(url: &str) -> String {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.strip_suffix('/').unwrap_or(rest).to_string()
}

/// Host of an http(s) URL ("" otherwise).
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or("", |(_, r)| r);
    let hp = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hp = hp.rsplit_once('@').map_or(hp, |(_, h)| h);
    hp.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(hp, |(h, _)| h)
}

pub fn data_dir() -> std::path::PathBuf {
    workspace_state::state_dir().join("browser")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_address_bar_input() {
        assert_eq!(resolve_input("github.com").as_deref(), Some("https://github.com"));
        assert_eq!(resolve_input("  https://x.dev/a?b=1 ").as_deref(), Some("https://x.dev/a?b=1"));
        assert_eq!(resolve_input("localhost:3000/app").as_deref(), Some("http://localhost:3000/app"));
        assert_eq!(resolve_input("127.0.0.1:8080").as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(resolve_input("docs.rs/gpui").as_deref(), Some("https://docs.rs/gpui"));
        assert!(resolve_input("rust borrow checker").unwrap().contains("q=rust+borrow+checker"));
        assert!(resolve_input("hola").unwrap().contains("q=hola"));
        assert!(resolve_input("v1.2").unwrap().contains("q=v1.2"));
        assert_eq!(resolve_input(""), None);
    }

    #[test]
    fn hosts_and_display() {
        assert_eq!(host("https://user@www.example.com:8443/x"), "www.example.com");
        assert_eq!(host("http://localhost:3000"), "localhost");
        assert_eq!(display_url("https://www.github.com/"), "github.com");
        assert!(handles("https://x.com") == (enabled() && crate::plugins::setting(crate::plugins::BROWSER, "open_links")));
    }
}
