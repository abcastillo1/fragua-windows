use super::*;

/// A fresh fake home: `<tmp>/home/.claude`, `<tmp>/home/.claude.json`, slots in `<tmp>/slots`.
fn sandbox(tag: &str) -> (PathBuf, Accounts) {
    let base = std::env::temp_dir().join(format!("jt-accounts-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let home = base.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let acc = Accounts::new(base.join("slots"), home.join(".claude"), home.join(".claude.json"));
    (base, acc)
}

#[test]
fn names() {
    assert!(valid_name("work"));
    assert!(valid_name("cuenta_2-b"));
    assert!(!valid_name(DEFAULT));
    assert!(!valid_name(""));
    assert!(!valid_name("../x"));
    assert!(!valid_name("a b"));
    assert!(!valid_name(&"x".repeat(41)));
}

#[test]
fn default_slot_has_no_config_dir() {
    let (base, acc) = sandbox("default");
    assert_eq!(acc.config_dir(DEFAULT), None);
    assert_eq!(acc.env(DEFAULT), None);
    // Not created yet: no env either, so a stale name never points claude at nothing.
    assert_eq!(acc.env("work"), None);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn create_links_shared_config_and_lists_logins() {
    let (base, acc) = sandbox("create");
    let shared = base.join("home/.claude");
    std::fs::write(shared.join("settings.json"), "{\"a\":1}").unwrap();
    std::fs::create_dir_all(shared.join("projects/p1")).unwrap();
    std::fs::write(shared.join("projects/p1/s.jsonl"), "x").unwrap();
    std::fs::write(base.join("home/.claude.json"), r#"{"oauthAccount":{"emailAddress":"me@home.test"}}"#).unwrap();

    let dir = acc.create("work").unwrap();
    // History and settings are the same files seen through the slot.
    assert_eq!(std::fs::read_to_string(dir.join("projects/p1/s.jsonl")).unwrap(), "x");
    assert_eq!(std::fs::read_to_string(dir.join("settings.json")).unwrap(), "{\"a\":1}");
    // Shared folders that didn't exist yet are created on both sides (ide lockfiles land in ~/.claude/ide).
    assert!(shared.join("ide").is_dir());
    std::fs::write(dir.join("ide/1.lock"), "l").unwrap();
    assert!(shared.join("ide/1.lock").is_file());
    // A missing shared file is not invented.
    assert!(!dir.join("CLAUDE.md").exists());
    // Idempotent.
    acc.create("work").unwrap();
    assert_eq!(acc.env("work"), Some(("CLAUDE_CONFIG_DIR".into(), dir.to_string_lossy().into_owned())));

    std::fs::write(dir.join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"w@work.test"}}"#).unwrap();
    acc.create("b-empty").unwrap();
    let list = acc.list();
    let names: Vec<&str> = list.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, vec![DEFAULT, "b-empty", "work"]);
    assert_eq!(list[0].email.as_deref(), Some("me@home.test"));
    assert!(!list[1].logged_in);
    assert_eq!(list[2].email.as_deref(), Some("w@work.test"));

    assert!(acc.create("../evil").is_err());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn oauth_email_parsing() {
    assert_eq!(oauth_email(r#"{"oauthAccount":{"emailAddress":"a@b.c"}}"#).as_deref(), Some("a@b.c"));
    assert_eq!(oauth_email(r#"{"oauthAccount":{}}"#).as_deref(), Some(""));
    assert_eq!(oauth_email(r#"{"oauthAccount":null}"#), None);
    assert_eq!(oauth_email(r#"{}"#), None);
    assert_eq!(oauth_email("not json"), None);
}

#[test]
fn next_account_skips_logged_out_and_wraps() {
    let a = |name: &str, logged_in: bool| Account { name: name.into(), email: None, logged_in };
    let list = vec![a(DEFAULT, true), a("b", false), a("c", true)];
    assert_eq!(next_account(&list, DEFAULT).map(|a| a.name.as_str()), Some("c"));
    assert_eq!(next_account(&list, "c").map(|a| a.name.as_str()), Some(DEFAULT));
    assert_eq!(next_account(&list[..1], DEFAULT), None);
    assert_eq!(next_account(&[a(DEFAULT, true), a("b", false)], DEFAULT), None);
}

#[test]
fn limits() {
    assert!(!limit_reached(&[Some(99.9), None]));
    assert!(limit_reached(&[Some(40.), Some(100.)]));
    assert!(!limit_reached(&[None, None]));
}
