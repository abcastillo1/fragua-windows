use whatsapp::MsgKind;
use whatsapp::convert::{Parsed, parse};
use whatsapp_rust::prelude::*;

#[test]
fn text_reply_reaction_revoke() {
    let m = wa::Message::text("hola");
    match parse(&m, true) {
        Parsed::Message(c) => {
            assert_eq!(c.kind, Some(MsgKind::Text));
            assert_eq!(c.text, "hola");
            assert!(c.proto.is_none(), "no proto kept for text");
        }
        _ => panic!(),
    }
    let reply = proto!(wa::Message {
        extended_text_message: MessageField::some(proto!(wa::message::ExtendedTextMessage {
            text: Some("sí".to_string()),
            context_info: MessageField::some(proto!(wa::ContextInfo { stanza_id: Some("Q1".to_string()), participant: Some("1@s.whatsapp.net".to_string()), quoted_message: MessageField::some(wa::Message::text("¿vienes?")) })) })) });
    match parse(&reply, false) {
        Parsed::Message(c) => {
            assert_eq!(c.quoted_id.as_deref(), Some("Q1"));
            assert_eq!(c.quoted_text.as_deref(), Some("¿vienes?"));
        }
        _ => panic!(),
    }
    let react = proto!(wa::Message {
        reaction_message: MessageField::some(proto!(wa::message::ReactionMessage { key: MessageField::some(proto!(wa::MessageKey { id: Some("T".to_string()) })), text: Some("❤️".to_string()) })) });
    assert!(matches!(parse(&react, false), Parsed::Reaction { ref target, ref emoji } if target == "T" && emoji == "❤️"));
    let revoke = proto!(wa::Message {
        protocol_message: MessageField::some(proto!(wa::message::ProtocolMessage { key: MessageField::some(proto!(wa::MessageKey { id: Some("X".to_string()) })), r#type: Some(wa::message::protocol_message::Type::REVOKE) })) });
    assert!(matches!(parse(&revoke, false), Parsed::Revoke { ref target } if target == "X"));
}

#[test]
fn media_keeps_proto() {
    let m = proto!(wa::Message {
        audio_message: MessageField::some(proto!(wa::message::AudioMessage { ptt: Some(true), seconds: Some(7), mimetype: Some("audio/ogg; codecs=opus".to_string()) })) });
    match parse(&m, true) {
        Parsed::Message(c) => {
            assert_eq!(c.kind, Some(MsgKind::Voice));
            assert_eq!(c.duration, Some(7));
            let back = whatsapp::convert::decode(c.proto.as_ref().unwrap()).unwrap();
            assert_eq!(back.audio_message.as_option().unwrap().seconds, Some(7));
        }
        _ => panic!(),
    }
}
