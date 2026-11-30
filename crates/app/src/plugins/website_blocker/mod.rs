//! Plugin "Bloqueo de sitios": adult, gambling, YouTube… sites blocked system-wide through
//! /etc/hosts and blanked in Brave (lists and schedules in settings.toml). Switching it or one
//! of its parts off takes 24 h (no impulse unblocking).

pub mod brave_guard;
pub mod categories;
pub mod config;
pub mod profiles;
pub mod website_block;

pub const ABOUT: &str = r#"## Qué hace
Bloquea sitios que te distraen o que no quieres ver.

- **Sistema**: los sitios de `blocked_websites` no abren en ninguna app (vía `/etc/hosts`).
- **Brave**: sitios bloqueados, horarios por sitio y páginas de video ocultas.
- **Filtro adulto**: bloquea páginas con mucho contenido adulto aunque la URL sea nueva.

## Sin desbloqueos por impulso
Desactivar el plugin o una de sus partes tarda **24 horas**. Si te arrepientes, vuelve a
activarlo y se cancela. Activar es inmediato.

## Categorías y perfiles
En **Configuración** eliges qué categorías bloquear (adultos, apuestas, YouTube, redes
sociales) y creas **perfiles personalizados**: tus propios sitios, dónde se bloquean (todo el
sistema, Brave o Brave sin videos) y, en Brave, horas en que sí se permiten.

Listas avanzadas y horarios por proyecto: settings.toml (⌘,)."#;

use super::{Manifest, builtin, setting, spec, spec_off};
use workspace_state::Settings;

pub fn manifest() -> Manifest {
    let mut m = builtin(
        super::WEBSITE_BLOCKER,
        "Bloqueo de sitios",
        "icons/lock.svg",
        "Bloquea sitios para adultos, apuestas, YouTube, etc. en todo el sistema (/etc/hosts) y en Brave. Las listas y horarios están en Settings (⌘,). Desactivarlo tarda 24 h.",
        categories::CATEGORIES
            .iter()
            .map(|c| if c.default { spec(c.key, c.label, c.help) } else { spec_off(c.key, c.label, c.help) })
            .chain([
            spec("system_hosts", "Bloqueo del sistema (/etc/hosts)", "blocked_websites: todas las apps y navegadores"),
            spec("brave", "Brave: sitios bloqueados, horarios y videos ocultos", "brave_blocked_websites, website_schedules, brave_no_video_websites"),
            spec_off("adult_filter", "Brave: filtro de páginas para adultos", "Bloquea páginas con mucho contenido adulto, sea cual sea la URL"),
            ])
            .collect(),
    );
    m.delayed_off = true;
    m
}

/// settings.toml as the plugin applies it: categories switched on are added, their sites are
/// dropped from the user's lists (the switch rules them), active custom profiles are added and
/// lists of the parts that are off are left out (project schedules and their `websites` are
/// core, they stay).
pub fn effective_settings(base: &Settings) -> Settings {
    let id = super::WEBSITE_BLOCKER;
    let mut s = base.clone();
    s.blocked_websites.retain(|h| !categories::is_category_site(h));
    s.brave_blocked_websites.retain(|h| !categories::is_category_site(h));
    for c in categories::CATEGORIES.iter().filter(|c| setting(id, c.key)) {
        let list = if c.system { &mut s.blocked_websites } else { &mut s.brave_blocked_websites };
        list.extend(c.sites.iter().map(|x| x.to_string()));
    }
    let (system, brave) = (setting(id, "system_hosts"), setting(id, "brave"));
    if !system {
        s.blocked_websites.clear();
    }
    if !brave {
        s.brave_blocked_websites.clear();
        s.brave_no_video_websites.clear();
        s.website_schedules.clear();
    }
    if super::enabled(id) {
        profiles::apply(&mut s, &profiles::load(), profiles::now(), system, brave);
    }
    s
}
