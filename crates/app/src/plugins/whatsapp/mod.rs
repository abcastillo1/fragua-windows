//! Plugin "WhatsApp": chats in the sidebar and as tabs, voice notes, replies drafted with
//! Claude, macOS notifications, the unread count on the Dock and the WhatsApp MCP tools.
//! The protocol client itself is the `whatsapp` crate.

pub mod chat_view;
pub mod voice;
pub mod wa_bridge;
pub mod wa_gate;
pub mod wa_link;
pub mod wa_mcp;
pub mod wa_reply;
pub mod wa_task;
pub mod wa_auto;
pub mod wa_tasks_page;
pub mod wa_ui;
pub mod whatsapp_panel;

pub const ABOUT: &str = r#"## Qué hace
Tus chats de WhatsApp dentro de Fragua, sin abrir otra app.

- Pestaña **WhatsApp** en la barra lateral con los chats y el número de no leídos.
- Cada chat se abre como una pestaña: fotos, audios, videos, documentos y notas de voz.
- **Pedir a Claude…** en un chat: Claude lee la conversación y te deja un borrador.
- Claude también puede leer, buscar y preparar mensajes con las herramientas MCP
  (`whatsapp_list_chats`, `whatsapp_read_chat`, `whatsapp_search`, `whatsapp_send`).
  Los mensajes de Claude quedan en el compositor para que tú los envíes.

## Conexión
La primera vez escaneas un código QR desde WhatsApp › Dispositivos vinculados."#;

use super::{Manifest, builtin, choice, spec};

pub fn manifest() -> Manifest {
    builtin(
        super::WHATSAPP,
        "WhatsApp",
        "icons/whatsapp.svg",
        "Chats de WhatsApp en la barra lateral, respuestas con Claude y herramientas de WhatsApp para Claude (MCP).",
        vec![
            spec("notifications", if cfg!(windows) { "Notificaciones de Windows" } else { "Notificaciones de macOS" }, "Aviso por cada mensaje nuevo"),
            choice("notify_chats", "Notificar mensajes de", "Marca un chat como favorito con clic derecho en la lista", &[("all", "Todos los chats"), ("important", "Solo favoritos")], "all"),
            spec("dock_badge", if cfg!(windows) { "Sin leer en el Dock (solo macOS)" } else { "Sin leer en el Dock" }, "Suma los chats sin leer al badge del ícono"),
            spec("auto_tasks", "Tareas automáticas de clientes", "En los chats con etiqueta vinculada a un proyecto, Claude detecta los pedidos y los trabaja en una rama aparte (solo lee y edita; nada se sube ni se envía sin ti)"),
            spec("open_links", "Abrir links de WhatsApp aquí", "Los links wa.me y whatsapp:// (de Brave, de Fragua u otras apps) abren el chat en Fragua; en Brave la pestaña se cierra"),
        ],
    )
}
