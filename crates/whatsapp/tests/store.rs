use whatsapp::store::{ChatMeta, NewMessage, Store};
use whatsapp::{MsgKind, MsgStatus};

fn tmp() -> std::path::PathBuf {
    // Tests run in parallel and the clock can repeat: a counter keeps each DB its own.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!("wa-test-{}-{n}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&d).unwrap();
    d.join("cache.db")
}

fn msg(chat: &str, id: &str, ts: i64, text: &str, from_me: bool, unseen: bool) -> NewMessage {
    NewMessage { chat: chat.into(), id: id.into(), sender: if from_me { "me".into() } else { chat.into() }, from_me, ts, kind: Some(MsgKind::Text), text: text.into(), unseen, ..Default::default() }
}

#[test]
fn chats_unread_and_order() {
    let st = Store::open(&tmp()).unwrap();
    st.upsert_chat("111@s.whatsapp.net", &ChatMeta { name: Some("Ana".into()), ..Default::default() });
    assert!(st.insert_message(&msg("111@s.whatsapp.net", "a1", 100, "hola", false, true)));
    assert!(!st.insert_message(&msg("111@s.whatsapp.net", "a1", 100, "hola", false, true)), "duplicate ignored");
    st.insert_message(&msg("222@s.whatsapp.net", "b1", 200, "qué tal", false, true));
    st.insert_message(&msg("222@s.whatsapp.net", "b2", 210, "ok", true, false));
    let chats = st.chats();
    assert_eq!(chats.len(), 2);
    assert_eq!(chats[0].jid, "222@s.whatsapp.net", "newest first");
    assert_eq!(chats[0].last_text, "ok");
    assert!(chats[0].last_from_me);
    assert_eq!(chats[1].name, "Ana");
    assert_eq!(chats[1].unread, 1);
    assert_eq!(chats[0].name, "+222", "phone label when nameless");
    let pending = st.mark_read("111@s.whatsapp.net");
    assert_eq!(pending, vec![("a1".to_string(), "111@s.whatsapp.net".to_string())]);
    assert_eq!(st.chat("111@s.whatsapp.net").unwrap().unread, 0);
    assert!(st.mark_read("111@s.whatsapp.net").is_empty());
}

#[test]
fn receipts_clear_failed_and_history_failed_keeps_status() {
    let st = Store::open(&tmp()).unwrap();
    let chat = "444@s.whatsapp.net";
    st.insert_message(&NewMessage { status: MsgStatus::Pending, ..msg(chat, "m1", 10, "hola", true, false) });
    // Send error (ack timeout) but the server had it: the delivery receipt wins.
    st.replace_status(chat, "m1", MsgStatus::Failed);
    st.set_status(chat, &["m1".into()], MsgStatus::Delivered);
    assert_eq!(st.message(chat, "m1").unwrap().status, MsgStatus::Delivered);
    // Statuses still only move forward.
    st.set_status(chat, &["m1".into()], MsgStatus::Sent);
    assert_eq!(st.message(chat, "m1").unwrap().status, MsgStatus::Delivered);
    // History re-delivers it as an error: ignored.
    st.insert_message(&NewMessage { status: MsgStatus::Failed, ..msg(chat, "m1", 10, "hola", true, false) });
    assert_eq!(st.message(chat, "m1").unwrap().status, MsgStatus::Delivered);
}

#[test]
fn lid_alias_keeps_archived_and_muted() {
    let st = Store::open(&tmp()).unwrap();
    st.insert_message(&msg("777@lid", "x1", 50, "hola", false, false));
    st.upsert_chat("777@lid", &ChatMeta { archived: Some(true), muted_until: Some(-1), ..Default::default() });
    st.set_alias("777@lid", "57311@s.whatsapp.net");
    assert!(st.is_archived("57311@s.whatsapp.net"), "archived kept");
    assert!(st.is_muted("57311@s.whatsapp.net"), "muted kept");
}

#[test]
fn search_folds_case_of_accented_letters() {
    let st = Store::open(&tmp()).unwrap();
    st.insert_message(&msg("555@s.whatsapp.net", "s1", 10, "Hola JOSÉ, ya llegó el Ñandú", false, false));
    assert_eq!(st.search("josé", None, 10).len(), 1);
    assert_eq!(st.search("ñandú", None, 10).len(), 1);
    assert_eq!(st.search("LLEGÓ", None, 10).len(), 1);
    assert_eq!(st.search("100%", None, 10).len(), 0, "% is literal");
}

#[test]
fn archived_and_hidden_are_excluded() {
    let st = Store::open(&tmp()).unwrap();
    st.insert_message(&msg("333@s.whatsapp.net", "c1", 10, "x", false, false));
    st.insert_message(&msg("status@broadcast", "s1", 20, "story", false, false));
    st.insert_message(&msg("123@newsletter", "n1", 30, "canal", false, false));
    st.upsert_chat("333@s.whatsapp.net", &ChatMeta { archived: Some(true), ..Default::default() });
    assert!(st.chats().is_empty());
    assert!(st.search("x", None, 10).is_empty(), "archived chats not searched");
}

#[test]
fn lid_alias_merges_chat() {
    let st = Store::open(&tmp()).unwrap();
    st.insert_message(&msg("999@lid", "l1", 50, "desde lid", false, true));
    st.insert_message(&msg("57300@s.whatsapp.net", "p1", 40, "desde pn", false, true));
    st.set_alias("999@lid", "57300@s.whatsapp.net");
    let chats = st.chats();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0].jid, "57300@s.whatsapp.net");
    assert_eq!(chats[0].unread, 2);
    assert_eq!(chats[0].last_text, "desde lid");
    assert_eq!(st.canonical("999@lid"), "57300@s.whatsapp.net");
    assert_eq!(st.messages("57300@s.whatsapp.net", None, 10).len(), 2);
}

#[test]
fn search_status_reactions_resolve() {
    let st = Store::open(&tmp()).unwrap();
    st.upsert_chat("444@s.whatsapp.net", &ChatMeta { name: Some("Pedro Pérez".into()), ..Default::default() });
    st.insert_message(&msg("444@s.whatsapp.net", "m1", 1, "Reunión mañana 100% confirmada", true, false));
    st.insert_message(&msg("444@s.whatsapp.net", "m2", 2, "perfecto", false, false));
    assert_eq!(st.search("100%", None, 10).len(), 1, "% is literal");
    assert_eq!(st.search("REUNIÓN", Some("444@s.whatsapp.net"), 10).len(), 1, "accented letters fold case too (wa_lower)");
    assert_eq!(st.search("reunión", Some("444@s.whatsapp.net"), 10).len(), 1);
    st.set_status("444@s.whatsapp.net", &["m1".into()], MsgStatus::Read);
    st.set_status("444@s.whatsapp.net", &["m1".into()], MsgStatus::Delivered);
    assert_eq!(st.message("444@s.whatsapp.net", "m1").unwrap().status, MsgStatus::Read, "status never goes back");
    st.set_reaction("444@s.whatsapp.net", "m1", "444@s.whatsapp.net", "👍", false);
    assert_eq!(st.message("444@s.whatsapp.net", "m1").unwrap().reactions.len(), 1);
    st.set_reaction("444@s.whatsapp.net", "m1", "444@s.whatsapp.net", "", false);
    assert!(st.message("444@s.whatsapp.net", "m1").unwrap().reactions.is_empty());
    assert_eq!(st.resolve_chat("pedro").as_deref(), Some("444@s.whatsapp.net"));
    assert_eq!(st.resolve_chat("+57 300 123 4567").as_deref(), Some("573001234567@s.whatsapp.net"));
    st.edit_text("444@s.whatsapp.net", "m2", "perfecto!!");
    let m = st.message("444@s.whatsapp.net", "m2").unwrap();
    assert!(m.edited && m.text == "perfecto!!");
    st.revoke("444@s.whatsapp.net", "m2");
    assert_eq!(st.message("444@s.whatsapp.net", "m2").unwrap().kind, MsgKind::Revoked);
    // Paging.
    let older = st.messages("444@s.whatsapp.net", Some(2), 10);
    assert_eq!(older.len(), 1);
    assert_eq!(older[0].id, "m1");
}

#[test]
fn read_only_handle_reads() {
    let p = tmp();
    let st = Store::open(&p).unwrap();
    st.insert_message(&msg("555@s.whatsapp.net", "r1", 5, "hola", false, false));
    let ro = Store::open_read_only(&p).unwrap();
    assert_eq!(ro.chats().len(), 1);
}

#[test]
fn labels_set_filter_and_follow_lid_merge() {
    let st = Store::open(&tmp()).unwrap();
    st.insert_message(&msg("111@s.whatsapp.net", "a1", 100, "hola", false, false));
    st.insert_message(&msg("9@lid", "l1", 150, "yo", false, false));
    let work = st.create_label("Trabajo").unwrap();
    assert_eq!(st.create_label(" trabajo ").unwrap(), work, "same name reuses the label");
    let fam = st.create_label("Familia").unwrap();
    assert!(st.create_label("  ").is_none());
    assert_eq!(st.labels().len(), 2);
    assert_ne!(st.labels()[0].color, st.labels()[1].color);
    st.set_chat_label("111@s.whatsapp.net", work, true);
    st.set_chat_label("111@s.whatsapp.net", fam, true);
    st.set_chat_label("111@s.whatsapp.net", work, true);
    st.set_chat_label("9@lid", work, true);
    assert_eq!(st.chat("111@s.whatsapp.net").unwrap().labels, vec![work, fam]);
    st.set_chat_label("111@s.whatsapp.net", fam, false);
    assert_eq!(st.chat("111@s.whatsapp.net").unwrap().labels, vec![work]);
    st.set_alias("9@lid", "999@s.whatsapp.net");
    assert_eq!(st.chat("999@s.whatsapp.net").unwrap().labels, vec![work], "label moves with the LID merge");
    st.delete_label(work);
    assert!(st.chat("111@s.whatsapp.net").unwrap().labels.is_empty());
    assert_eq!(st.labels().len(), 1);
}

#[test]
fn own_reply_clears_unread() {
    let st = Store::open(&tmp()).unwrap();
    let c = "444@s.whatsapp.net";
    st.insert_message(&msg(c, "i1", 100, "hola", false, true));
    st.insert_message(&msg(c, "i2", 110, "¿cómo vas?", false, true));
    // An old own message (history) doesn't clear newer incoming ones.
    st.insert_message(&msg(c, "o0", 90, "antes", true, false));
    assert_eq!(st.chat(c).unwrap().unread, 2);
    // Replying from the phone does.
    st.insert_message(&msg(c, "o1", 120, "bien", true, false));
    assert_eq!(st.chat(c).unwrap().unread, 0);
    assert!(st.mark_read(c).is_empty(), "incoming marked seen too");
}

#[test]
fn saved_contact_name_beats_masked_chat_name() {
    let st = Store::open(&tmp()).unwrap();
    let jid = "573000000003@s.whatsapp.net";
    // History sync sends a masked phone as the chat name for some 1:1 chats.
    st.upsert_chat(jid, &ChatMeta { name: Some("+57∙∙∙∙∙∙∙∙03".into()), ..Default::default() });
    st.insert_message(&msg(jid, "m1", 10, "hola", false, false));
    assert_eq!(st.chats()[0].name, "+573000000003", "masked name ignored");
    st.set_push_name(jid, "Maria");
    assert_eq!(st.chats()[0].name, "~Maria");
    st.set_contact_name(jid, "Mi Amor");
    assert_eq!(st.chats()[0].name, "Mi Amor");
    // A real chat name from history doesn't hide the saved contact name either.
    st.upsert_chat(jid, &ChatMeta { name: Some("Maria José".into()), ..Default::default() });
    assert_eq!(st.chats()[0].name, "Mi Amor");
    assert!(whatsapp::store::phone_like("+57 300 000 0000"));
    assert!(!whatsapp::store::phone_like("Mi Amor 😍"));
}

#[test]
fn mentions_show_names() {
    let st = Store::open(&tmp()).unwrap();
    let g = "120363000000000000@g.us";
    st.set_meta("me_lid", "11111111111111");
    st.set_meta("me_name", "Jose");
    st.set_alias("22222222222222@lid", "573000000001@s.whatsapp.net");
    st.set_contact_name("573000000001@s.whatsapp.net", "Ana");
    st.set_push_name("33333333333333@lid", "Beto");
    let text = "@11111111111111 y @22222222222222, mira @33333333333333 @44444444444444 a@55555555 @2pm";
    st.insert_message(&NewMessage { chat: g.into(), id: "m1".into(), sender: "573000000001@s.whatsapp.net".into(), ts: 10, kind: Some(MsgKind::Text), text: text.into(), ..Default::default() });
    let m = st.message(g, "m1").unwrap();
    assert_eq!(m.text, "@Jose y @Ana, mira @Beto @44444444444444 a@55555555 @2pm");
    let shown: Vec<(&str, bool)> = m.mentions.iter().map(|x| (&m.text[x.range.clone()], x.me)).collect();
    assert_eq!(shown, vec![("@Jose", true), ("@Ana", false), ("@Beto", false), ("@44444444444444", false)]);
    assert_eq!(st.chats()[0].last_text, m.text, "chat list shows names too");
    st.insert_message(&NewMessage { chat: g.into(), id: "m2".into(), sender: "573000000001@s.whatsapp.net".into(), ts: 11, kind: Some(MsgKind::Text), text: "precio @15000 c/u".into(), ..Default::default() });
    assert!(st.message(g, "m2").unwrap().mentions.is_empty(), "a price is not a mention");
}
