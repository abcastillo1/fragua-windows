//! The Claude Code account Fragua's terminals start `claude` with: one for the whole app (like
//! the theme), saved in `state.toml`. Slots and what they share: `claude_accounts` (DECISIONS D16).

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use claude_accounts::{Account, Accounts, DEFAULT};
use workspace_state::{ClaudeUsage, UsageWindow};

static ACTIVE: Mutex<String> = Mutex::new(String::new());
/// Accounts as last read from disk. Re-read only when something changes them (add, a login
/// seen in a terminal), never on a timer: the board repaints every second (D8).
static LIST: Mutex<Option<Vec<Account>>> = Mutex::new(None);
/// Last usage seen per account, from the statusLine of its terminals (kept in `state.toml`).
static USAGE: Mutex<BTreeMap<String, ClaudeUsage>> = Mutex::new(BTreeMap::new());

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
    let Ok(mut l) = LIST.lock() else { return accounts().list() };
    l.get_or_insert_with(|| accounts().list()).clone()
}

/// Read the accounts from disk again (after a login or a new slot).
pub fn refresh() {
    let fresh = accounts().list();
    if let Ok(mut l) = LIST.lock() {
        *l = Some(fresh);
    }
}

/// Whether `name` is known to have logged in (from the cached list).
pub fn is_logged_in(name: &str) -> bool {
    list().iter().any(|a| a.name == name && a.logged_in)
}

/// A new slot named `account-N`. It logs in on the first `claude` started in it.
pub fn add() -> std::io::Result<String> {
    let taken: Vec<String> = accounts().list().into_iter().map(|a| a.name).collect();
    let name = (2..).map(|n| format!("account-{n}")).find(|n| !taken.contains(n)).unwrap_or_default();
    accounts().create(&name)?;
    refresh();
    Ok(name)
}

/// From `state.toml` at startup.
pub fn load_usage(saved: BTreeMap<String, ClaudeUsage>) {
    if let Ok(mut u) = USAGE.lock() {
        *u = saved;
    }
}

/// Everything seen so far, for `state.toml`.
pub fn saved_usage() -> BTreeMap<String, ClaudeUsage> {
    USAGE.lock().map(|u| u.clone()).unwrap_or_default()
}

/// Windows as (used %, resets_at unix secs), straight from a statusLine.
pub fn note_usage(account: &str, five_hour: Option<(f32, i64)>, seven_day: Option<(f32, i64)>) {
    let w = |x: Option<(f32, i64)>| x.map(|(used, resets_at)| UsageWindow { used, resets_at });
    if let Ok(mut u) = USAGE.lock() {
        u.insert(account.to_string(), ClaudeUsage { five_hour: w(five_hour), seven_day: w(seven_day) });
    }
}

/// Last usage seen for `account`; a window whose reset time has passed counts as 0 %.
pub fn usage(account: &str) -> Option<ClaudeUsage> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let fresh = |w: Option<UsageWindow>| w.map(|w| if w.resets_at > 0 && w.resets_at <= now { UsageWindow { used: 0., resets_at: 0 } } else { w });
    let u = USAGE.lock().ok()?.get(account).copied()?;
    Some(ClaudeUsage { five_hour: fresh(u.five_hour), seven_day: fresh(u.seven_day) })
}

/// "5h 40% · week 12%" for the account menus; empty until one of its sessions reported.
pub fn usage_hint(account: &str) -> String {
    let Some(u) = usage(account) else { return String::new() };
    let part = |label: &str, w: Option<UsageWindow>| w.map(|w| format!("{label} {:.0}%", w.used));
    [part("5h", u.five_hour), part("week", u.seven_day)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}
