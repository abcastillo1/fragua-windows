//! Plugin "Botón en Brave": the floating "Ask Claude" button injected into Brave's active tab
//! (`fab.rs`). Turning it off removes the button from the pages and stops the polling.

pub mod fab;

pub const ABOUT: &str = r#"## Qué hace
Un botón flotante dentro de Brave para mandarle un prompt a Claude sin salir del navegador.

- Aparece en la pestaña activa mientras Brave está al frente (se puede arrastrar).
- Abre un cuadro para escribir el prompt, elegir el proyecto y el modelo.
- Debajo del logo hay un segundo botón (inspeccionar): haces clic en un elemento de la página y después el cuadro te pregunta el proyecto; Claude recibe el elemento (selector, componente, estilos, HTML) y su captura.
- Fragua abre una terminal nueva de Claude Code con el prompt, la URL y el texto seleccionado.
- Reglas por dominio (qué proyecto se preselecciona) en `brave-fab.json` de la carpeta de estado.

Al desactivarlo el botón desaparece de las pestañas al volver a ellas."#;

use super::{Manifest, builtin};

pub fn manifest() -> Manifest {
    builtin(
        super::BRAVE_FAB,
        "Botón en Brave",
        "icons/claude-spark.svg",
        "Botón flotante en Brave para mandar un prompt (con la página y el texto seleccionado) a una terminal de Claude Code.",
        Vec::new(),
    )
}
