//! Plugin "Editor de video" (off by default): Fragua switches to a video-editor mode over the
//! project's video folders (any folder with a `video-studio.json`). Videos are HTML pages driven by
//! `window.__seek(t)`; the editor previews them in a native WKWebView, lets you mark moments and
//! sends them to a real Claude Code terminal, and renders frame by frame (Chromium over CDP +
//! ffmpeg). Everything of the editor is Rust; the videos keep their own HTML/JS contract and the
//! engine they import (`/engine/…`) ships inside the app (`engine.rs`).

mod actions;
mod cdp;
pub mod cli;
pub mod editor;
pub mod panel;
mod library_ui;
mod studio_ui;
pub mod engine;
pub mod jobs;
pub mod model;
mod render;
mod server;
mod tools;
pub mod webview;

pub const ABOUT: &str = r#"## Qué hace
Convierte Fragua en un **editor de video** para las carpetas de video de tus proyectos (cualquiera con un `video-studio.json`).

- **Modo editor**: cambia entre el IDE y el editor con el botón de la barra lateral, ⌥⌘V o ⌘⇧P → "Editor de video". El editor muestra solo los videos del proyecto abierto.
- **Vista previa en vivo** de cada parte (con su música), zona segura, zoom, velocidad y repetición de un tramo.
- **Marcas**: pausa y haz clic en un elemento del video, o arrastra en la línea de tiempo. Cada marca lleva su nota.
- **Claude de verdad**: "Enviar" escribe el pedido en una terminal con Claude Code (la del proyecto, o una nueva); no hay chat aparte. Antes de enviar se guardan los archivos y los cuadros de cada marca para comparar y deshacer.
- **Revisión con IA** de una parte (hoja de contacto → sugerencias): también es un pedido a la terminal de Claude, que deja sus sugerencias en un archivo. **Regrabar una línea de voz** corre `voices.mjs` directamente.
- **Render** cuadro a cuadro con Chromium + ffmpeg, solo de las partes que cambiaron, y unión del final.
- Al abrir un proyecto con carpetas de video desde el IDE, Fragua te sugiere abrirlo en el editor.

## Requisitos
`node` (música y línea de tiempo de cada video), `ffmpeg`/`ffprobe` y un Chromium (el de Playwright o `CHROME_PATH`).
El motor que importan las páginas (`/engine/engine.js`, motor de música) viene dentro de Fragua; fuentes, sfx y demás assets van en la carpeta `shared/` del repo."#;

use super::{Manifest, builtin, choice, spec};

pub fn manifest() -> Manifest {
    builtin(
        super::VIDEO_EDITOR,
        "Editor de video",
        "icons/video-camera.svg",
        "Modo editor de video para las carpetas con video-studio.json: vista previa, marcas, pedidos a Claude en una terminal real, render y unión del final.",
        vec![
            spec("suggest", "Sugerir el editor", "Al abrir un proyecto con carpetas de video, ofrece abrirlo en el editor."),
            choice("model", "Modelo de Claude", "El que se usa en los pedidos del editor.", &[("opus", "Opus"), ("sonnet", "Sonnet")], "opus"),
        ],
    )
}

fn declined_file() -> std::path::PathBuf {
    workspace_state::state_dir().join("video-editor-declined.json")
}

/// Projects the user asked not to be offered the editor for.
pub fn declined() -> std::collections::HashSet<String> {
    std::fs::read_to_string(declined_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_declined(set: &std::collections::HashSet<String>) {
    let _ = std::fs::write(declined_file(), serde_json::to_string(set).unwrap_or_default());
}
