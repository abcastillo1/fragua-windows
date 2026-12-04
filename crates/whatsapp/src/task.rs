//! "Tarea para Claude": a stretch of a chat (from a first to a last message the user marks)
//! turned into a task folder: every message as text, media files copied next to it and voice
//! notes with their transcription. Pure functions here; gathering (downloads, transcription,
//! copying, uploading to a server) lives in the app.

use crate::model::{ChatMessage, MsgKind};

/// Messages of the chat from `a` to `b`, both included, in chat order. `a` and `b` may come in
/// any order (the user can mark the end first). `None` if either isn't in `msgs`.
pub fn range(msgs: &[ChatMessage], a: &str, b: &str) -> Option<Vec<ChatMessage>> {
    let i = msgs.iter().position(|m| m.id == a)?;
    let j = msgs.iter().position(|m| m.id == b)?;
    let (lo, hi) = if i <= j { (i, j) } else { (j, i) };
    Some(msgs[lo..=hi].to_vec())
}

/// Name of the copied media file of the `n`-th message (1-based) of the task: "03-imagen.jpg",
/// "05-plano.pdf" (documents keep their name), sortable and readable.
pub fn file_name(n: usize, m: &ChatMessage, ext: &str) -> String {
    let what = match m.kind {
        MsgKind::Image => "imagen",
        MsgKind::Video => "video",
        MsgKind::Audio => "audio",
        MsgKind::Voice => "nota-de-voz",
        MsgKind::Sticker => "sticker",
        _ => "documento",
    };
    let base = match (&m.file_name, m.kind) {
        (Some(f), MsgKind::Document) if !f.trim().is_empty() => safe(f),
        _ if ext.is_empty() => what.to_string(),
        _ => format!("{what}.{ext}"),
    };
    format!("{n:02}-{base}")
}

/// A file name without path separators or characters Windows/Unix shells trip on.
fn safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' }).collect();
    let s = s.trim_matches(['-', '.']).to_string();
    if s.is_empty() { "archivo".into() } else { s }
}

/// One message of the task as Markdown. `file`: where its media was copied (relative to the
/// task folder), `None` when it couldn't be downloaded. `when`: the message's local time.
pub fn line(m: &ChatMessage, file: Option<&str>, when: &str) -> String {
    let who = if m.from_me { "Yo".to_string() } else { m.sender_name.trim_start_matches('~').to_string() };
    let who = if who.is_empty() { "Cliente".to_string() } else { who };
    let mut out = format!("- **[{when}] {who}:** ");
    if let Some(q) = &m.quoted {
        let qt: String = q.text.chars().take(80).collect();
        out.push_str(&format!("(respondiendo a \"{}\") ", qt.replace('\n', " ")));
    }
    if m.kind.has_media() {
        let what = match m.kind {
            MsgKind::Image => "imagen",
            MsgKind::Video => "video",
            MsgKind::Audio => "audio",
            MsgKind::Voice => "nota de voz",
            MsgKind::Sticker => "sticker",
            _ => "documento",
        };
        let dur = m.duration.map(|d| format!(", {}:{:02}", d / 60, d % 60)).unwrap_or_default();
        match file {
            Some(f) => out.push_str(&format!("[{what}{dur}: `{f}`]")),
            None => out.push_str(&format!("[{what}{dur}: no se pudo descargar]")),
        }
        let caption = m.text.trim();
        if !caption.is_empty() && m.file_name.as_deref() != Some(caption) {
            out.push(' ');
            out.push_str(&caption.replace('\n', "\n  "));
        }
        if matches!(m.kind, MsgKind::Voice | MsgKind::Audio) {
            match m.transcript.as_deref().map(str::trim) {
                Some(t) if !t.is_empty() => out.push_str(&format!("\n  > Transcripción: \"{}\"", t.replace('\n', " "))),
                Some(_) => out.push_str("\n  > (la transcripción no entendió nada)"),
                None => out.push_str("\n  > (sin transcripción)"),
            }
        }
    } else if m.kind == MsgKind::Text {
        out.push_str(&m.text.trim().replace('\n', "\n  "));
    } else {
        out.push_str(&m.preview());
    }
    if m.edited {
        out.push_str(" _(editado)_");
    }
    out
}

/// Counts shown before sending: (messages, pictures/videos, voice notes/audios, documents).
pub fn counts(msgs: &[ChatMessage]) -> (usize, usize, usize, usize) {
    let n = |f: fn(MsgKind) -> bool| msgs.iter().filter(|m| f(m.kind)).count();
    (
        msgs.len(),
        n(|k| matches!(k, MsgKind::Image | MsgKind::Video | MsgKind::Sticker)),
        n(|k| matches!(k, MsgKind::Voice | MsgKind::Audio)),
        n(|k| k == MsgKind::Document),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MsgStatus;

    fn msg(id: &str, kind: MsgKind, text: &str) -> ChatMessage {
        ChatMessage {
            chat: "1@s.whatsapp.net".into(),
            id: id.into(),
            sender: "1@s.whatsapp.net".into(),
            sender_name: "~Ana".into(),
            from_me: false,
            ts: 0,
            kind,
            text: text.into(),
            status: MsgStatus::None,
            edited: false,
            forwarded: 0,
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
    fn range_is_inclusive_and_order_agnostic() {
        let msgs: Vec<_> = ["a", "b", "c", "d"].iter().map(|i| msg(i, MsgKind::Text, i)).collect();
        let ids = |v: Vec<ChatMessage>| v.into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(ids(range(&msgs, "b", "c").unwrap()), ["b", "c"]);
        assert_eq!(ids(range(&msgs, "d", "b").unwrap()), ["b", "c", "d"]);
        assert_eq!(ids(range(&msgs, "a", "a").unwrap()), ["a"]);
        assert!(range(&msgs, "a", "zz").is_none());
    }

    #[test]
    fn file_names_are_numbered_and_safe() {
        assert_eq!(file_name(3, &msg("x", MsgKind::Image, ""), "jpg"), "03-imagen.jpg");
        let mut d = msg("y", MsgKind::Document, "");
        d.file_name = Some("Plano final/v2.pdf".into());
        assert_eq!(file_name(12, &d, "pdf"), "12-Plano-final-v2.pdf");
        assert_eq!(file_name(1, &msg("z", MsgKind::Voice, ""), "ogg"), "01-nota-de-voz.ogg");
    }

    #[test]
    fn lines_carry_text_files_and_transcripts() {
        assert_eq!(line(&msg("a", MsgKind::Text, "Cambia el logo"), None, "10:05"), "- **[10:05] Ana:** Cambia el logo");
        let img = msg("b", MsgKind::Image, "así debe quedar");
        assert_eq!(line(&img, Some("archivos/02-imagen.jpg"), "10:06"), "- **[10:06] Ana:** [imagen: `archivos/02-imagen.jpg`] así debe quedar");
        let mut v = msg("c", MsgKind::Voice, "");
        v.duration = Some(75);
        v.transcript = Some("el botón va arriba".into());
        let l = line(&v, Some("archivos/03-nota-de-voz.ogg"), "10:07");
        assert!(l.contains("[nota de voz, 1:15: `archivos/03-nota-de-voz.ogg`]"), "{l}");
        assert!(l.contains("Transcripción: \"el botón va arriba\""), "{l}");
        assert!(line(&msg("d", MsgKind::Image, ""), None, "x").contains("no se pudo descargar"));
    }

    #[test]
    fn counts_by_kind() {
        let msgs = vec![msg("a", MsgKind::Text, "x"), msg("b", MsgKind::Image, ""), msg("c", MsgKind::Voice, ""), msg("d", MsgKind::Document, "")];
        assert_eq!(counts(&msgs), (4, 1, 1, 1));
    }
}
