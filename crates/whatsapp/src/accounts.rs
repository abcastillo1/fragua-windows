//! Several WhatsApp accounts (personal, business…), each linked as its own device and running
//! its own service with its own folder (DECISIONS.md D25). The first account keeps the original
//! folder (`<data>/whatsapp`), so nothing moves for existing users; others live in
//! `<data>/whatsapp/accounts/<id>`. The list and the account shown in the UI are kept in
//! `<data>/whatsapp/accounts.json`.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Id of the first account (the original folder).
pub const MAIN: &str = "";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub name: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    accounts: Vec<Account>,
    #[serde(default)]
    selected: String,
}

static LOCK: Mutex<()> = Mutex::new(());

fn file() -> PathBuf {
    crate::data_dir().join("accounts.json")
}

fn load() -> Saved {
    let mut s: Saved = std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    normalize(&mut s);
    s
}

/// The main account is always there, first; the selection points at an existing account.
fn normalize(s: &mut Saved) {
    if !s.accounts.iter().any(|a| a.id == MAIN) {
        s.accounts.insert(0, Account { id: MAIN.into(), name: "Personal".into() });
    }
    if !s.accounts.iter().any(|a| a.id == s.selected) {
        s.selected = MAIN.into();
    }
}

fn save(s: &Saved) {
    let _ = std::fs::create_dir_all(crate::data_dir());
    if let Ok(json) = serde_json::to_vec_pretty(s) {
        let tmp = file().with_extension("tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(tmp, file());
        }
    }
}

/// All accounts, the main one first.
pub fn list() -> Vec<Account> {
    let _g = LOCK.lock();
    load().accounts
}

/// In-memory copy of the selection: [`selected`] is called on every render.
static SELECTED: Mutex<Option<String>> = Mutex::new(None);

/// The account the WhatsApp tab shows.
pub fn selected() -> String {
    if let Some(id) = SELECTED.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return id;
    }
    // Same lock order as the writers (LOCK, then SELECTED): no deadlock with `select`.
    let _l = LOCK.lock();
    let mut g = SELECTED.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| load().selected).clone()
}

pub fn select(id: &str) {
    let _g = LOCK.lock();
    let mut s = load();
    s.selected = id.into();
    normalize(&mut s);
    save(&s);
    *SELECTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.selected);
}

pub fn name(id: &str) -> String {
    list().into_iter().find(|a| a.id == id).map(|a| a.name).unwrap_or_default()
}

/// A new account (not linked yet), selected.
pub fn add(name: &str) -> Account {
    let _g = LOCK.lock();
    let mut s = load();
    let id = new_id(&s.accounts);
    let name = if name.trim().is_empty() { format!("Cuenta {}", s.accounts.len() + 1) } else { name.trim().to_string() };
    let a = Account { id: id.clone(), name };
    s.accounts.push(a.clone());
    s.selected = id.clone();
    save(&s);
    *SELECTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(id);
    a
}

pub fn rename(id: &str, name: &str) {
    let _g = LOCK.lock();
    let mut s = load();
    if let Some(a) = s.accounts.iter_mut().find(|a| a.id == id)
        && !name.trim().is_empty()
    {
        a.name = name.trim().into();
        save(&s);
    }
}

/// Take an extra account off the list (the main one stays). Its folder is left on disk; the
/// caller logs it out first.
pub fn remove(id: &str) {
    if id == MAIN {
        return;
    }
    let _g = LOCK.lock();
    let mut s = load();
    s.accounts.retain(|a| a.id != id);
    normalize(&mut s);
    save(&s);
    *SELECTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(s.selected);
}

/// Folder of account `id`.
pub fn dir(id: &str) -> PathBuf {
    if id == MAIN { crate::data_dir() } else { crate::data_dir().join("accounts").join(id) }
}

/// Lowest free `cuentaN`. An id whose folder is still on disk is not free: a removed account
/// keeps its folder (and its service stays alive in this process), so reusing the id would hand
/// the new account the old one's session, stickers and state.
fn new_id(existing: &[Account]) -> String {
    (2..).map(|n| format!("cuenta{n}")).find(|id| !existing.iter().any(|a| a.id == *id) && !dir(id).exists()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_account_always_exists_and_selection_is_valid() {
        let mut s = Saved { accounts: vec![Account { id: "cuenta2".into(), name: "Empresa".into() }], selected: "nope".into() };
        normalize(&mut s);
        assert_eq!(s.accounts[0], Account { id: MAIN.into(), name: "Personal".into() });
        assert_eq!(s.selected, MAIN);
    }

    #[test]
    fn ids_are_unique_and_folders_separate() {
        let a = vec![Account { id: MAIN.into(), name: "P".into() }, Account { id: "cuenta2".into(), name: "E".into() }];
        assert_eq!(new_id(&a), "cuenta3");
        assert_eq!(dir(MAIN), crate::data_dir());
        assert_eq!(dir("cuenta2"), crate::data_dir().join("accounts").join("cuenta2"));
    }
}
