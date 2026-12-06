//! Automatic client tasks: deciding, from what a client wrote since the last check, whether
//! there is a development request in it and which messages make it up. Pure functions (the
//! prompt for a small headless Claude and the parsing of its answer); the app watches the
//! chats, runs Claude and does the work (DECISIONS.md D24).

use crate::model::{ChatMessage, MsgKind};
use serde::Deserialize;

/// The client has to stop writing this long before the stretch is looked at: one request often
/// comes as several messages, pictures and voice notes in a row.
pub const QUIET_SECS: u64 = 180;
/// Earlier messages shown as context (already seen, not part of a new task).
pub const CONTEXT: usize = 8;
/// At most this many new messages are looked at in one go.
pub const MAX_NEW: usize = 60;

/// Messages after `cursor` (unix seconds), only if the client wrote at least one of them.
pub fn fresh(msgs: &[ChatMessage], cursor: i64) -> Vec<ChatMessage> {
    let new: Vec<ChatMessage> = msgs.iter().filter(|m| m.ts > cursor && m.kind != MsgKind::Revoked).cloned().collect();
    if new.iter().any(|m| !m.from_me) {
        let skip = new.len().saturating_sub(MAX_NEW);
        new.into_iter().skip(skip).collect()
    } else {
        Vec::new()
    }
}

fn describe(m: &ChatMessage) -> String {
    let who = if m.from_me { "Yo".to_string() } else { m.sender_name.trim_start_matches('~').to_string() };
    let who = if who.is_empty() { "Cliente".into() } else { who };
    let mut body = match m.kind {
        MsgKind::Text => m.text.replace('\n', " "),
        MsgKind::Voice | MsgKind::Audio => match m.transcript.as_deref().map(str::trim) {
            Some(t) if !t.is_empty() => format!("[nota de voz] \"{}\"", t.replace('\n', " ")),
            _ => "[nota de voz sin transcribir]".into(),
        },
        k => {
            let cap = m.text.replace('\n', " ");
            if cap.is_empty() { format!("[{}]", k.label().to_lowercase()) } else { format!("[{}] {cap}", k.label().to_lowercase()) }
        }
    };
    if body.chars().count() > 600 {
        body = body.chars().take(600).collect::<String>() + "…";
    }
    if let Some(q) = &m.quoted {
        let qwho = q.sender_name.trim_start_matches('~');
        let target = if qwho.is_empty() { q.id.clone() } else { format!("{} de {qwho}", q.id) };
        body = format!("(respondiendo a {target}: {}) {body}", crate::task::quoted_preview(q));
    }
    format!("{} | {who}: {body}", m.id)
}

/// The prompt for the headless Claude that decides. `before`: context already seen; `threads`:
/// older conversations the new messages reply to ([`crate::task::quoted_threads`]); `new`:
/// what arrived since the last check (the task, if any, must be inside it).
pub fn prompt(chat_name: &str, project: &str, before: &[ChatMessage], threads: &[ChatMessage], new: &[ChatMessage]) -> String {
    let mut p = format!(
        "Eres el filtro de pedidos de desarrollo de un programador. Lee mensajes de WhatsApp de su cliente \"{chat_name}\" (proyecto \"{project}\") y decide si en los MENSAJES NUEVOS el cliente pide un cambio, arreglo o funcionalidad concreta para el software.\n\
         No es tarea: saludos, agradecimientos, preguntas de estado (\"¿cómo vas?\"), pagos, reuniones, charla, confirmaciones, o algo que ya se está conversando sin pedido nuevo.\n\
         Si es tarea, elige el primer y el último mensaje NUEVO que forman el pedido (incluye fotos y notas de voz que lo explican).\n\
         Responde SOLO con JSON, sin texto alrededor:\n\
         {{\"tarea\": true|false, \"inicio\": \"<id>\", \"fin\": \"<id>\", \"titulo\": \"<máx 60 caracteres, imperativo>\", \"resumen\": \"<2-3 frases con lo que hay que hacer>\"}}\n\
         Formato de cada línea: <id> | <quién>: <mensaje>. \"Yo\" es el programador.\n"
    );
    let threads: Vec<&ChatMessage> = threads.iter().filter(|t| !before.iter().any(|b| b.id == t.id)).collect();
    if !threads.is_empty() {
        p.push_str("\nCONVERSACIONES ANTERIORES A LAS QUE RESPONDEN LOS MENSAJES NUEVOS (contexto; el pedido puede referirse a todo ese intercambio):\n");
        for m in threads {
            p.push_str(&describe(m));
            p.push('\n');
        }
    }
    if !before.is_empty() {
        p.push_str("\nCONTEXTO (ya visto, no forma parte de la tarea):\n");
        for m in before {
            p.push_str(&describe(m));
            p.push('\n');
        }
    }
    p.push_str("\nMENSAJES NUEVOS:\n");
    for m in new {
        p.push_str(&describe(m));
        p.push('\n');
    }
    p
}

/// Claude's decision about a stretch of messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub start: String,
    pub end: String,
    pub title: String,
    pub summary: String,
}

#[derive(Deserialize)]
struct Raw {
    tarea: bool,
    #[serde(default)]
    inicio: String,
    #[serde(default)]
    fin: String,
    #[serde(default)]
    titulo: String,
    #[serde(default)]
    resumen: String,
}

/// `Ok(None)`: not a task. `Err`: the answer couldn't be read. Ids must belong to `new`; if
/// only one does, the task is that message alone.
pub fn parse(answer: &str, new: &[ChatMessage]) -> Result<Option<Verdict>, String> {
    let t = answer.trim();
    let json = match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if b > a => &t[a..=b],
        _ => return Err("respuesta sin JSON".into()),
    };
    let raw: Raw = serde_json::from_str(json).map_err(|e| format!("JSON inválido: {e}"))?;
    if !raw.tarea {
        return Ok(None);
    }
    let has = |id: &str| new.iter().any(|m| m.id == id);
    let (start, end) = match (has(&raw.inicio), has(&raw.fin)) {
        (true, true) => (raw.inicio, raw.fin),
        (true, false) => (raw.inicio.clone(), raw.inicio),
        (false, true) => (raw.fin.clone(), raw.fin),
        (false, false) => match (new.iter().find(|m| !m.from_me), new.iter().rev().find(|m| !m.from_me)) {
            (Some(a), Some(b)) => (a.id.clone(), b.id.clone()),
            _ => return Err("ids fuera del rango".into()),
        },
    };
    let title: String = raw.titulo.trim().chars().take(80).collect();
    let title = if title.is_empty() { "Pedido del cliente".to_string() } else { title };
    Ok(Some(Verdict { start, end, title, summary: raw.resumen.trim().to_string() }))
}

/// Git branch for a task: `fragua/wa-<stamp>-<slug of the title>`.
pub fn branch_name(stamp: &str, title: &str) -> String {
    let mut slug = String::new();
    for c in title.to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ì' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            'ñ' => 'n',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 40 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { format!("fragua/wa-{stamp}") } else { format!("fragua/wa-{stamp}-{slug}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MsgStatus;

    fn msg(id: &str, ts: i64, mine: bool, kind: MsgKind, text: &str) -> ChatMessage {
        ChatMessage {
            chat: "c".into(),
            id: id.into(),
            sender: "s".into(),
            sender_name: "~Ana".into(),
            from_me: mine,
            ts,
            kind,
            text: text.into(),
            status: MsgStatus::None,
            edited: false,
            forwarded: 0,
            mentions: Vec::new(),
            media: None,
            mime: None,
            file_name: None,
            duration: None,
            width: None,
            height: None,
            quoted: None,
            reactions: Vec::new(),
            transcript: None,
        }
    }

    #[test]
    fn fresh_needs_something_from_the_client() {
        let msgs = vec![msg("a", 10, false, MsgKind::Text, "x"), msg("b", 20, true, MsgKind::Text, "y"), msg("c", 30, false, MsgKind::Text, "z")];
        assert_eq!(fresh(&msgs, 10).iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        assert!(fresh(&msgs[..2], 10).is_empty(), "only my own message: nothing to look at");
        assert!(fresh(&msgs, 30).is_empty());
    }

    #[test]
    fn prompt_lists_ids_voice_and_pictures() {
        let mut v = msg("v1", 2, false, MsgKind::Voice, "");
        v.transcript = Some("pon el logo más grande".into());
        let p = prompt("Ana", "Tienda", &[msg("old", 1, true, MsgKind::Text, "hola")], &[], &[v, msg("i1", 3, false, MsgKind::Image, "así")]);
        assert!(p.contains("CONTEXTO"));
        assert!(p.contains("v1 | Ana: [nota de voz] \"pon el logo más grande\""), "{p}");
        assert!(p.contains("i1 | Ana: [foto] así"), "{p}");
        let mut r = msg("r1", 4, false, MsgKind::Text, "no funciona");
        r.quoted = Some(crate::model::Quoted { id: "q9".into(), sender_name: "Yo".into(), text: "listo, ya subí el cambio".into(), kind: MsgKind::Text });
        let p = prompt("Ana", "Tienda", &[], &[msg("q9", 0, true, MsgKind::Text, "listo, ya subí el cambio")], &[r]);
        assert!(p.contains("CONVERSACIONES ANTERIORES"), "{p}");
        assert!(p.contains("r1 | Ana: (respondiendo a q9 de Yo: \"listo, ya subí el cambio\") no funciona"), "{p}");
    }

    #[test]
    fn parses_task_and_no_task() {
        let new = vec![msg("a", 1, false, MsgKind::Text, "x"), msg("b", 2, false, MsgKind::Text, "y")];
        let v = parse("```json\n{\"tarea\": true, \"inicio\": \"a\", \"fin\": \"b\", \"titulo\": \"Mover botón\", \"resumen\": \"Subir el botón\"}\n```", &new).unwrap().unwrap();
        assert_eq!((v.start.as_str(), v.end.as_str(), v.title.as_str()), ("a", "b", "Mover botón"));
        assert_eq!(parse("{\"tarea\": false}", &new).unwrap(), None);
        // An id Claude made up falls back to the other one.
        let v = parse("{\"tarea\": true, \"inicio\": \"zz\", \"fin\": \"b\"}", &new).unwrap().unwrap();
        assert_eq!((v.start.as_str(), v.end.as_str(), v.title.as_str()), ("b", "b", "Pedido del cliente"));
        assert!(parse("no sé", &new).is_err());
    }

    #[test]
    fn branch_names_are_git_safe() {
        assert_eq!(branch_name("20261204-1530", "Mover el botón de pagar ¡ya!"), "fragua/wa-20261204-1530-mover-el-boton-de-pagar-ya");
        assert_eq!(branch_name("1", "???"), "fragua/wa-1");
    }
}
