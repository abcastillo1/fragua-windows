//! "Tarea para Claude": a stretch of a chat (from a first to a last message the user marks)
//! turned into a task folder: every message as text, media files copied next to it and voice
//! notes with their transcription. Pure functions here; gathering (downloads, transcription,
//! copying, uploading to a server) lives in the app.

use crate::model::{ChatMessage, MsgKind, Quoted};

/// Messages of the chat from `a` to `b`, both included, in chat order. `a` and `b` may come in
/// any order (the user can mark the end first). `None` if either isn't in `msgs`.
pub fn range(msgs: &[ChatMessage], a: &str, b: &str) -> Option<Vec<ChatMessage>> {
    let i = msgs.iter().position(|m| m.id == a)?;
    let j = msgs.iter().position(|m| m.id == b)?;
    let (lo, hi) = if i <= j { (i, j) } else { (j, i) };
    Some(msgs[lo..=hi].to_vec())
}

/// Name of the copied media file of a message of the task, `tag` being its number ("03") or,
/// for a quoted message from before the range, "C1": "03-imagen.jpg", "05-plano.pdf"
/// (documents keep their name), sortable and readable.
pub fn file_name(tag: &str, m: &ChatMessage, ext: &str) -> String {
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
    format!("{tag}-{base}")
}

/// What a quoted message was, in one line: its text, or "[foto] caption" for media.
pub fn quoted_preview(q: &Quoted) -> String {
    let text: String = q.text.trim().replace('\n', " ").chars().take(200).collect();
    let more = if q.text.trim().chars().count() > 200 { "…" } else { "" };
    match (q.kind, text.is_empty()) {
        (MsgKind::Text, _) => format!("\"{text}{more}\""),
        (k, true) => format!("[{}]", k.label().to_lowercase()),
        (k, false) => format!("[{}] \"{text}{more}\"", k.label().to_lowercase()),
    }
}

/// Messages before a quoted one that are shown with it.
pub const THREAD_BEFORE: usize = 2;
/// At most this many messages after a quoted one are shown with it.
pub const THREAD_AFTER: usize = 15;
/// A pause longer than this ends the conversation a quoted message belongs to.
pub const THREAD_GAP: i64 = 15 * 60;

/// The conversations the replies in `msgs` point to, when the quoted message is older than
/// `msgs`: a reply usually refers to a whole exchange, not only to the message it quotes. For
/// each one, from `history` (the chat, in order): [`THREAD_BEFORE`] messages before it and the
/// ones that followed while the conversation went on (no pause over [`THREAD_GAP`], at most
/// [`THREAD_AFTER`]), never reaching into `msgs`. Overlapping stretches are merged; chat order.
pub fn quoted_threads(history: &[ChatMessage], msgs: &[ChatMessage]) -> Vec<ChatMessage> {
    let inside = |id: &str| msgs.iter().any(|m| m.id == id);
    let mut keep = vec![false; history.len()];
    for id in quoted_outside(msgs) {
        let Some(pos) = history.iter().position(|m| m.id == id) else { continue };
        let mut hi = pos;
        while hi + 1 < history.len() && hi - pos < THREAD_AFTER && history[hi + 1].ts - history[hi].ts <= THREAD_GAP && !inside(&history[hi + 1].id) {
            hi += 1;
        }
        for (k, slot) in keep.iter_mut().enumerate().take(hi + 1).skip(pos.saturating_sub(THREAD_BEFORE)) {
            *slot = !inside(&history[k].id) && history[k].kind != MsgKind::Revoked;
        }
    }
    history.iter().zip(keep).filter(|(_, k)| *k).map(|(m, _)| m.clone()).collect()
}

/// Ids of messages quoted by `msgs` that aren't among them (asked about something older), in
/// order of first appearance.
pub fn quoted_outside(msgs: &[ChatMessage]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for q in msgs.iter().filter_map(|m| m.quoted.as_ref()) {
        if !q.id.is_empty() && !msgs.iter().any(|m| m.id == q.id) && !out.contains(&q.id) {
            out.push(q.id.clone());
        }
    }
    out
}

/// A file name without path separators or characters Windows/Unix shells trip on.
fn safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' }).collect();
    let s = s.trim_matches(['-', '.']).to_string();
    if s.is_empty() { "archivo".into() } else { s }
}

/// One message of the task as Markdown. `tag`: its number in the task ("3", or "C1" for a
/// quoted older message). `file`: where its media was copied (relative to the task folder),
/// `None` when it couldn't be downloaded. `when`: the message's local time. `quote_tag`: the
/// tag of the message it replies to, when that one is in the task too.
pub fn line(m: &ChatMessage, tag: &str, file: Option<&str>, when: &str, quote_tag: Option<&str>) -> String {
    let who = if m.from_me { "Yo".to_string() } else { m.sender_name.trim_start_matches('~').to_string() };
    let who = if who.is_empty() { "Cliente".to_string() } else { who };
    let mut out = format!("- **#{tag} [{when}] {who}:** ");
    if let Some(q) = &m.quoted {
        let qwho = q.sender_name.trim_start_matches('~');
        let target = match (quote_tag, qwho.is_empty()) {
            (Some(t), _) => format!("#{t}"),
            (None, false) => qwho.to_string(),
            (None, true) => "un mensaje anterior".to_string(),
        };
        out.push_str(&format!("(respondiendo a {target}: {}) ", quoted_preview(q)));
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
        assert_eq!(file_name("03", &msg("x", MsgKind::Image, ""), "jpg"), "03-imagen.jpg");
        let mut d = msg("y", MsgKind::Document, "");
        d.file_name = Some("Plano final/v2.pdf".into());
        assert_eq!(file_name("12", &d, "pdf"), "12-Plano-final-v2.pdf");
        assert_eq!(file_name("C1", &msg("z", MsgKind::Voice, ""), "ogg"), "C1-nota-de-voz.ogg");
    }

    #[test]
    fn lines_carry_text_files_and_transcripts() {
        assert_eq!(line(&msg("a", MsgKind::Text, "Cambia el logo"), "1", None, "10:05", None), "- **#1 [10:05] Ana:** Cambia el logo");
        let img = msg("b", MsgKind::Image, "así debe quedar");
        assert_eq!(line(&img, "2", Some("archivos/02-imagen.jpg"), "10:06", None), "- **#2 [10:06] Ana:** [imagen: `archivos/02-imagen.jpg`] así debe quedar");
        let mut v = msg("c", MsgKind::Voice, "");
        v.duration = Some(75);
        v.transcript = Some("el botón va arriba".into());
        let l = line(&v, "3", Some("archivos/03-nota-de-voz.ogg"), "10:07", None);
        assert!(l.contains("[nota de voz, 1:15: `archivos/03-nota-de-voz.ogg`]"), "{l}");
        assert!(l.contains("Transcripción: \"el botón va arriba\""), "{l}");
        assert!(line(&msg("d", MsgKind::Image, ""), "4", None, "x", None).contains("no se pudo descargar"));
    }

    #[test]
    fn replies_say_what_they_answer() {
        let mut r = msg("r", MsgKind::Text, "esto sigue fallando");
        r.quoted = Some(Quoted { id: "old".into(), sender_name: "Yo".into(), text: String::new(), kind: MsgKind::Image });
        assert_eq!(line(&r, "5", None, "11:00", Some("C1")), "- **#5 [11:00] Ana:** (respondiendo a #C1: [foto]) esto sigue fallando");
        r.quoted = Some(Quoted { id: "x".into(), sender_name: "~Ana".into(), text: "el botón azul".into(), kind: MsgKind::Text });
        assert!(line(&r, "5", None, "11:00", None).contains("(respondiendo a Ana: \"el botón azul\")"));
        let msgs = vec![msg("a", MsgKind::Text, "x"), r.clone(), { let mut s = msg("b", MsgKind::Text, "y"); s.quoted = Some(Quoted { id: "a".into(), sender_name: String::new(), text: "x".into(), kind: MsgKind::Text }); s }];
        assert_eq!(quoted_outside(&msgs), ["x"], "quoted inside the range isn't fetched again");
    }

    #[test]
    fn a_reply_brings_the_conversation_it_points_to() {
        let at = |id: &str, ts: i64| {
            let mut m = msg(id, MsgKind::Text, id);
            m.ts = ts;
            m
        };
        // Old exchange: p1 p2 [q] f1 f2 ... long pause ... z, then the task range.
        let history = vec![at("p0", 0), at("p1", 100), at("p2", 200), at("q", 300), at("f1", 400), at("f2", 500), at("z", 9000), at("t1", 20000)];
        let mut t1 = at("t1", 20000);
        t1.quoted = Some(Quoted { id: "q".into(), sender_name: String::new(), text: "q".into(), kind: MsgKind::Text });
        let ids = |v: Vec<ChatMessage>| v.into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(ids(quoted_threads(&history, std::slice::from_ref(&t1))), ["p1", "p2", "q", "f1", "f2"]);
        // Nothing quoted from before: nothing extra.
        assert!(quoted_threads(&history, &[at("t1", 20000)]).is_empty());
    }

    #[test]
    fn counts_by_kind() {
        let msgs = vec![msg("a", MsgKind::Text, "x"), msg("b", MsgKind::Image, ""), msg("c", MsgKind::Voice, ""), msg("d", MsgKind::Document, "")];
        assert_eq!(counts(&msgs), (4, 1, 1, 1));
    }
}
