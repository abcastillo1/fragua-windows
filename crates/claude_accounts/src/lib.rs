//! Claude Code account slots.
//!
//! Each slot is a `CLAUDE_CONFIG_DIR` of its own (`<root>/<name>/`), so it keeps its own login
//! (`.credentials.json` or the macOS Keychain entry, and `.claude.json`). Everything that is
//! not the login is linked to the user's `~/.claude`: settings, `CLAUDE.md`, plugins, skills,
//! the IDE lockfiles Fragua writes and, above all, `projects/` (session history), so a
//! conversation started on one account can be resumed (`claude --resume <id>`) on another.
//!
//! The slot named [`DEFAULT`] is the user's own `~/.claude`: no `CLAUDE_CONFIG_DIR` at all.

use std::io;
use std::path::PathBuf;

pub const DEFAULT: &str = "default";

/// Shared with `~/.claude` in every slot. Folders first, then files.
const SHARED_DIRS: &[&str] = &["projects", "ide", "plugins", "skills", "agents", "commands", "file-history"];
const SHARED_FILES: &[&str] = &["settings.json", "CLAUDE.md"];

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    /// `oauthAccount.emailAddress` of the slot's `.claude.json`.
    pub email: Option<String>,
    /// The slot has been through `/login` (it has an `oauthAccount`).
    pub logged_in: bool,
}

/// Where the slots live and what they share.
#[derive(Clone, Debug)]
pub struct Accounts {
    /// Parent of the slot folders.
    root: PathBuf,
    /// The user's own config folder (`~/.claude`), shared into every slot.
    shared: PathBuf,
    /// The default slot's global config (`~/.claude.json`, next to `~/.claude`, not inside).
    default_json: PathBuf,
}

/// Letters, digits, `-` and `_`; not `default`. Also what makes a name safe as a folder.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 40 && name != DEFAULT && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Accounts {
    pub fn new(root: PathBuf, shared: PathBuf, default_json: PathBuf) -> Self {
        Accounts { root, shared, default_json }
    }

    /// Slots in `<data dir>/claude-accounts`, sharing the user's `~/.claude`.
    pub fn in_dir(root: PathBuf) -> Self {
        let home = platform::home_dir();
        Accounts::new(root, home.join(".claude"), home.join(".claude.json"))
    }

    /// `CLAUDE_CONFIG_DIR` for `name`; `None` for the default slot (and unknown names).
    pub fn config_dir(&self, name: &str) -> Option<PathBuf> {
        valid_name(name).then(|| self.root.join(name))
    }

    /// The environment a `claude` started on `name` needs.
    pub fn env(&self, name: &str) -> Option<(String, String)> {
        self.config_dir(name).filter(|d| d.is_dir()).map(|d| ("CLAUDE_CONFIG_DIR".to_string(), d.to_string_lossy().into_owned()))
    }

    /// The default slot first, then the others by name.
    pub fn list(&self) -> Vec<Account> {
        let mut names: Vec<String> = std::fs::read_dir(&self.root)
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| valid_name(n)).collect())
            .unwrap_or_default();
        names.sort();
        std::iter::once(DEFAULT.to_string()).chain(names).map(|name| self.account(&name)).collect()
    }

    fn account(&self, name: &str) -> Account {
        let json = match self.config_dir(name) {
            Some(d) => d.join(".claude.json"),
            None => self.default_json.clone(),
        };
        let email = std::fs::read_to_string(&json).ok().and_then(|t| oauth_email(&t));
        Account { name: name.to_string(), logged_in: email.is_some(), email: email.filter(|e| !e.is_empty()) }
    }

    /// Create the slot (or repair it): its folder plus a link for everything shared that is
    /// missing. Existing entries are left alone. Returns its `CLAUDE_CONFIG_DIR`.
    pub fn create(&self, name: &str) -> io::Result<PathBuf> {
        let dir = self.config_dir(name).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("invalid account name {name:?}")))?;
        std::fs::create_dir_all(&dir)?;
        for d in SHARED_DIRS {
            let (src, dst) = (self.shared.join(d), dir.join(d));
            std::fs::create_dir_all(&src)?;
            if std::fs::symlink_metadata(&dst).is_err() {
                platform::link_dir(&src, &dst)?;
            }
        }
        for f in SHARED_FILES {
            let (src, dst) = (self.shared.join(f), dir.join(f));
            if src.is_file() && std::fs::symlink_metadata(&dst).is_err() {
                platform::link_file(&src, &dst)?;
            }
        }
        Ok(dir)
    }
}

/// `oauthAccount.emailAddress` from a `.claude.json`; `Some("")` when logged in without one.
fn oauth_email(text: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let acc = v.get("oauthAccount").filter(|a| a.is_object())?;
    Some(acc.get("emailAddress").and_then(|e| e.as_str()).unwrap_or_default().to_string())
}

/// The account to offer when `current` hits its limit: the next logged-in one after it (in
/// list order, wrapping around).
pub fn next_account<'a>(accounts: &'a [Account], current: &str) -> Option<&'a Account> {
    let at = accounts.iter().position(|a| a.name == current).unwrap_or(0);
    accounts.iter().cycle().skip(at + 1).take(accounts.len().saturating_sub(1)).find(|a| a.logged_in && a.name != current)
}

/// Used percentage at which a rate-limit window counts as spent.
pub const LIMIT_PCT: f32 = 100.0;

/// Whether either subscription window (5 h, 7 d) is spent.
pub fn limit_reached(windows: &[Option<f32>]) -> bool {
    windows.iter().flatten().any(|p| *p >= LIMIT_PCT)
}

#[cfg(test)]
mod tests;
