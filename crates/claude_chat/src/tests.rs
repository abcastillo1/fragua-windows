use serde_json::json;

use super::protocol::*;
use super::transcript::*;

// Lines in the shape Claude Code 2.1.334 printed for "create hola.txt" (paths and ids changed).
const INIT: &str = r#"{"type":"system","subtype":"init","cwd":"/w/app","session_id":"s-1","tools":["Write"],"model":"claude-haiku-5-5","permissionMode":"default","slash_commands":["compact","review"]}"#;
const RATE: &str = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","unifiedWindows":{"five_hour":{"utilization":0.38,"resetsAt":1796188800,"status":"allowed"},"seven_day":{"utilization":0.06,"resetsAt":1796713200,"status":"allowed"}}},"session_id":"s-1"}"#;
const THINK: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"x"}},"session_id":"s-1","parent_tool_use_id":null}"#;
const TOOL_USE: &str = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""},{"type":"tool_use","id":"toolu_1","name":"Write","input":{"file_path":"/w/app/hola.txt","content":"hola"}}]},"parent_tool_use_id":null,"session_id":"s-1"}"#;
const PERM: &str = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write","input":{"file_path":"/w/app/hola.txt","content":"hola"},"description":"hola.txt","tool_use_id":"toolu_1"}}"#;
const TOOL_RESULT: &str = r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_1","type":"tool_result","content":"File created successfully at: /w/app/hola.txt"}]},"parent_tool_use_id":null,"session_id":"s-1"}"#;
const DELTA_1: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"List"}},"session_id":"s-1","parent_tool_use_id":null}"#;
const DELTA_2: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"o."}},"session_id":"s-1","parent_tool_use_id":null}"#;
const TEXT: &str = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Listo."}]},"parent_tool_use_id":null,"session_id":"s-1"}"#;
const RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"Listo.","session_id":"s-1","total_cost_usd":0.0128}"#;

#[test]
fn parses_each_event() {
    assert_eq!(
        parse_line(INIT),
        Event::Init { session_id: "s-1".into(), model: "claude-haiku-5-5".into(), cwd: "/w/app".into(), permission_mode: "default".into(), slash_commands: vec!["compact".into(), "review".into()] }
    );
    let v: serde_json::Value = serde_json::from_str(&set_permission_mode("x", "acceptEdits")).unwrap();
    assert_eq!((v["request"]["subtype"].as_str(), v["request"]["mode"].as_str()), (Some("set_permission_mode"), Some("acceptEdits")));
    assert_eq!(parse_line(RATE), Event::RateLimit { five_hour: Some((38., 1796188800)), seven_day: Some((6., 1796713200)) });
    assert_eq!(parse_line(THINK), Event::Other);
    assert_eq!(parse_line(DELTA_1), Event::TextDelta("List".into()));
    assert_eq!(
        parse_line(TOOL_USE),
        Event::Assistant { blocks: vec![Block::ToolUse { id: "toolu_1".into(), name: "Write".into(), input: json!({"file_path": "/w/app/hola.txt", "content": "hola"}) }], subagent: false }
    );
    match parse_line(PERM) {
        Event::Permission { request_id, tool, description, tool_use_id, .. } => assert_eq!((request_id.as_str(), tool.as_str(), description.as_str(), tool_use_id.as_str()), ("req-1", "Write", "hola.txt", "toolu_1")),
        e => panic!("{e:?}"),
    }
    assert_eq!(parse_line(TOOL_RESULT), Event::ToolResult { tool_use_id: "toolu_1".into(), content: "File created successfully at: /w/app/hola.txt".into(), is_error: false });
    assert_eq!(parse_line(RESULT), Event::Result { session_id: "s-1".into(), is_error: false, cost_usd: 0.0128, text: "Listo.".into() });
    assert_eq!(parse_line("not json"), Event::Other);
    assert_eq!(parse_line(r#"{"type":"something_new"}"#), Event::Other);
}

#[test]
fn transcript_of_a_turn() {
    let mut t = Transcript::default();
    t.push_user("crea hola.txt", 0);
    for l in [INIT, RATE, THINK, TOOL_USE, PERM] {
        t.apply(parse_line(l));
    }
    assert!(t.busy);
    assert_eq!(t.pending_permission().map(|p| p.0), Some("req-1"));
    t.answer_permission("req-1", true);
    assert_eq!(t.pending_permission(), None);
    for l in [TOOL_RESULT, DELTA_1, DELTA_2] {
        t.apply(parse_line(l));
    }
    // Streamed text so far, then the final message replaces it (no duplicate).
    assert_eq!(t.items.last(), Some(&Item::Assistant { text: "Listo.".into() }));
    t.apply(parse_line(TEXT));
    t.apply(parse_line(RESULT));
    assert!(!t.busy);
    assert_eq!(t.session_id, "s-1");
    assert_eq!(t.model, "claude-haiku-5-5");
    assert_eq!(t.items.len(), 4, "{:#?}", t.items);
    assert!(matches!(&t.items[1], Item::Tool { name, summary, result: Some(r), .. } if name == "Write" && summary == "hola.txt" && r.starts_with("File created")));
    assert!(matches!(&t.items[2], Item::Permission { answer: Some(true), .. }));
    assert_eq!(t.items[3], Item::Assistant { text: "Listo.".into() });
}

#[test]
fn closed_mid_turn_is_an_error() {
    let mut t = Transcript::default();
    t.push_user("hola", 0);
    t.apply(Event::Closed(None));
    assert!(!t.busy);
    assert!(matches!(t.items.last(), Some(Item::Error(_))));
    // Closing while idle (page closed) says nothing.
    let mut idle = Transcript::default();
    idle.apply(Event::Closed(Some(0)));
    assert!(idle.items.is_empty());
}

#[test]
fn closed_mid_turn_shows_why() {
    let mut t = Transcript::default();
    t.push_user("hola", 0);
    t.apply(Event::Stderr("dev@host: Permission denied (publickey,password).".into()));
    t.apply(Event::Closed(None));
    let Some(Item::Error(e)) = t.items.last() else { panic!() };
    assert!(e.starts_with("Claude se cerró.") && e.contains("Permission denied"));
}

#[test]
fn saved_session_shows_prompts_answers_and_tools() {
    let saved = [
        r#"{"type":"user","sessionId":"s-9","message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#,
        r#"{"type":"user","sessionId":"s-9","message":{"role":"user","content":"crea hola.txt"}}"#,
        TOOL_USE,
        TOOL_RESULT,
        TEXT,
        r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":"subagent prompt"}}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"type":"image","source":{}},{"type":"text","text":"mira esto"}]}}"#,
    ]
    .join("\n");
    let t = Transcript::from_saved(&saved);
    assert_eq!(t.session_id, "s-9");
    assert_eq!(t.items.len(), 4, "{:#?}", t.items);
    assert_eq!(t.items[0], Item::User { text: "crea hola.txt".into(), images: 0 });
    assert!(matches!(&t.items[1], Item::Tool { result: Some(_), .. }));
    assert_eq!(t.items[2], Item::Assistant { text: "Listo.".into() });
    assert_eq!(t.items[3], Item::User { text: "mira esto".into(), images: 1 });
}

#[test]
fn outgoing_lines() {
    let v: serde_json::Value = serde_json::from_str(&user_message("hola", &[Image { media_type: "image/png".into(), base64: "AAA".into() }])).unwrap();
    assert_eq!(v["type"], "user");
    assert_eq!(v["message"]["content"][0]["source"]["data"], "AAA");
    assert_eq!(v["message"]["content"][1]["text"], "hola");
    let v: serde_json::Value = serde_json::from_str(&permission_reply("req-1", true, &json!({"a": 1}))).unwrap();
    assert_eq!(v["response"]["request_id"], "req-1");
    assert_eq!(v["response"]["response"]["behavior"], "allow");
    assert_eq!(v["response"]["response"]["updatedInput"]["a"], 1);
    let v: serde_json::Value = serde_json::from_str(&permission_reply("req-2", false, &json!({}))).unwrap();
    assert_eq!(v["response"]["response"]["behavior"], "deny");
    let v: serde_json::Value = serde_json::from_str(&interrupt("x")).unwrap();
    assert_eq!(v["request"]["subtype"], "interrupt");
    let a = claude_args(Some("abc-123"), Some("opus"));
    assert!(a.windows(2).any(|w| w == ["--resume", "abc-123"]));
    assert!(a.contains(&"--permission-prompt-tool=stdio".to_string()));
    // Never passes something a remote shell could interpret.
    assert!(!claude_args(Some("x; rm -rf ~"), Some("$(id)")).iter().any(|a| a.contains(';') || a.contains('$')));
}

/// Runs the real `claude` (logged in, on PATH); spends a few tokens. `cargo test -- --ignored`.
#[test]
#[ignore]
fn real_claude_round_trip() {
    let dir = std::env::temp_dir().join(format!("jt-chat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cmd = platform::command("claude");
    cmd.args(claude_args(None, Some("haiku"))).current_dir(&dir);
    let (s, mut rx) = crate::Session::start(cmd).unwrap();
    s.send("Responde solo la palabra: hola", &[]).unwrap();
    let mut t = Transcript::default();
    t.push_user("hola", 0);
    futures::executor::block_on(async {
        use futures::StreamExt;
        while let Some(ev) = rx.next().await {
            let done = matches!(ev, Event::Result { .. });
            t.apply(ev);
            if done {
                break;
            }
        }
    });
    assert!(!t.session_id.is_empty());
    assert!(t.items.iter().any(|i| matches!(i, Item::Assistant { text } if text.to_lowercase().contains("hola"))), "{:#?}", t.items);
}

// The `initialize` answer as Claude Code 2.1.334 printed it (trimmed): commands and models
// arrive before the first message.
const READY: &str = r#"{"type":"control_response","response":{"subtype":"success","request_id":"fragua-1","response":{"commands":[{"name":"compact","description":"Clear history but keep a summary","argumentHint":"<instructions>"},{"name":"caveman","description":"Compressed output (user)","argumentHint":""}],"models":[{"value":"default","resolvedModel":"claude-opus-5-5","displayName":"Default (recommended)","description":"Opus 5.5 · Best for everyday tasks"}],"current_permission_mode":"default","account":{}}}}"#;

#[test]
fn parses_initialize_answer() {
    match parse_line(READY) {
        Event::Ready { commands, models, permission_mode } => {
            assert_eq!(commands.len(), 2);
            assert_eq!((commands[0].name.as_str(), commands[0].argument_hint.as_str()), ("compact", "<instructions>"));
            assert_eq!((models[0].value.as_str(), models[0].resolved.as_str(), models[0].display_name.as_str()), ("default", "claude-opus-5-5", "Default (recommended)"));
            assert_eq!(permission_mode, "default");
        }
        e => panic!("{e:?}"),
    }
    // Answers to interrupt / set_model carry no commands.
    assert_eq!(parse_line(r#"{"type":"control_response","response":{"subtype":"success","request_id":"fragua-2","response":{}}}"#), Event::Other);
}
