//! The Claude Code account Fragua's terminals start `claude` with: one for the whole app (like
//! the theme), saved in `state.toml`. Slots and what they share: `claude_accounts` (DECISIONS D16).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use claude_accounts::{Account, Accounts, DEFAULT};

static ACTIVE: Mutex<String> = Mutex::new(String::new());
/// Last (5 h, 7 d) used % seen per account, from the statusLine of its terminals.
static USAGE: Mutex<Option<HashMap<String, (Option<f32>, Option<f32>)>>> = Mutex::new(None);

pub fn accounts() -> &'static Accounts {
    static A: OnceLock<Accounts> = OnceLock::new();
    A.get_or_init(|| Accounts::in_dir(workspace_state::state_dir().join("claude-accounts")))
}

/// Name of the account new Claude terminals use (`default` = the user's own `~/.claude`).
pub fn active() -> String {
    let a = ACTIVE.lock().map(|a| a.clone()).unwrap_or_default();
    if a.is_empty() { DEFAULT.to_string() } else { a }
}

/// From `state.toml` at startup, or the user's pick. Unknown names fall back to `default`.
pub fn set_active(name: &str) {
    let name = if accounts().config_dir(name).is_some_and(|d| d.is_dir()) { name } else { DEFAULT };
    if let Ok(mut a) = ACTIVE.lock() {
        *a = name.to_string();
    }
}

/// `CLAUDE_CONFIG_DIR` for a terminal started now; the slot's links are repaired first.
pub fn env() -> Option<(String, String)> {
    let name = active();
    if name == DEFAULT {
        return None;
    }
    if let Err(e) = accounts().create(&name) {
        eprintln!("claude account {name}: {e}");
    }
    accounts().env(&name)
}

pub fn list() -> Vec<Account> {
    accounts().list()
}

/// A new slot named `account-N`. It logs in on the first `claude` started in it.
pub fn add() -> std::io::Result<String> {
    let taken: Vec<String> = list().into_iter().map(|a| a.name).collect();
    let name = (2..).map(|n| format!("account-{n}")).find(|n| !taken.contains(n)).unwrap_or_default();
    accounts().create(&name)?;
    Ok(name)
}

pub fn note_usage(account: &str, five_hour: Option<f32>, seven_day: Option<f32>) {
    if let Ok(mut u) = USAGE.lock() {
        u.get_or_insert_with(HashMap::new).insert(account.to_string(), (five_hour, seven_day));
    }
}

/// "5h 40% · week 12%" for the account menu; empty until one of its sessions reported.
pub fn usage_hint(account: &str) -> String {
    let Some((five, week)) = USAGE.lock().ok().and_then(|u| u.as_ref()?.get(account).copied()) else { return String::new() };
    let part = |label: &str, p: Option<f32>| p.map(|p| format!("{label} {p:.0}%"));
    [part("5h", five), part("week", week)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}
